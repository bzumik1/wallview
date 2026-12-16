use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;

use super::{mdns, Device, KeySession, KeyStore};
use crate::storage;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pairing {
    Paired,
    Unprovisioned,
    Locked,
}

impl Pairing {
    pub fn name(self) -> &'static str {
        match self {
            Self::Paired => "paired",
            Self::Unprovisioned => "unprovisioned",
            Self::Locked => "locked",
        }
    }
}

const SETUP_WINDOW: Duration = Duration::from_secs(120);
const RETRY: Duration = Duration::from_secs(5);

enum Startup {
    SetupUntil(Instant, File),
    Published(Publication),
    WaitingForStorage,
    Ready,
    Locked,
}

pub(super) struct Access {
    startup: Mutex<Startup>,
    changed: Condvar,
}

fn settings_directory(path: &Path) -> io::Result<&Path> {
    let directory = path.parent().ok_or_else(|| io::Error::other("missing settings directory"))?;
    let metadata = fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || metadata.dev() != fs::metadata(directory.join(".."))?.dev() {
        return Err(io::Error::other("settings directory is outside the settings volume"));
    }
    Ok(directory)
}

fn pin_directory(path: &Path) -> io::Result<File> {
    let parent = settings_directory(path)?;
    let directory = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(parent)?;
    let volume = File::open(parent.parent().ok_or_else(|| io::Error::other("missing settings volume"))?)?;
    if mount_id(&directory)? != mount_id(&volume)? {
        return Err(io::Error::other("settings directory is on a different mount"));
    }
    Ok(directory)
}

fn mount_id(directory: &File) -> io::Result<u64> {
    fs::read_to_string(format!("/proc/self/fdinfo/{}", directory.as_raw_fd()))?
        .lines()
        .find_map(|line| line.strip_prefix("mnt_id:")?.trim().parse().ok())
        .ok_or_else(|| io::Error::other("missing mount identity"))
}

fn temporary_key(directory: &File) -> io::Result<File> {
    OpenOptions::new().write(true).mode(0o600).custom_flags(libc::O_TMPFILE).open(format!("/proc/self/fd/{}", directory.as_raw_fd()))
}

struct Publication {
    directory: File,
    file: File,
    key: [u8; 32],
}

fn verify_directory(path: &Path, directory: &File, ready: bool) -> io::Result<()> {
    let visible = pin_directory(path)?;
    let expected = directory.metadata()?;
    let actual = visible.metadata()?;
    if !ready || expected.dev() != actual.dev() || expected.ino() != actual.ino() || mount_id(directory)? != mount_id(&visible)? {
        return Err(io::Error::other("settings volume changed during setup"));
    }
    Ok(())
}

fn publish(path: &Path, directory: &File, until: Instant, key: [u8; 32], ready: impl Fn() -> bool) -> io::Result<File> {
    verify_directory(path, directory, ready())?;
    let mut temporary = temporary_key(directory)?;
    writeln!(temporary, "{}", base64::engine::general_purpose::STANDARD.encode(key))?;
    temporary.sync_all()?;
    let source = CString::new(format!("/proc/self/fd/{}", temporary.as_raw_fd()))?;
    let name = CString::new(path.file_name().ok_or_else(|| io::Error::other("missing key name"))?.as_encoded_bytes())?;
    verify_directory(path, directory, ready())?;
    if Instant::now() >= until {
        return Err(io::Error::other("setup expired"));
    }
    if unsafe { libc::linkat(libc::AT_FDCWD, source.as_ptr(), directory.as_raw_fd(), name.as_ptr(), libc::AT_SYMLINK_FOLLOW) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(temporary)
}

impl Publication {
    fn verify(&self, path: &Path, ready: impl Fn() -> bool, sync: impl Fn(&File) -> io::Result<()>, opened: impl FnOnce()) -> io::Result<()> {
        sync(&self.directory).or_else(|_| sync(&self.directory))?;
        verify_directory(path, &self.directory, ready())?;
        verify_enrollment(path, &self.file, self.key, opened)?;
        verify_directory(path, &self.directory, ready())
    }
}

fn verify_enrollment(path: &Path, published: &File, key: [u8; 32], opened: impl FnOnce()) -> io::Result<()> {
    let read = read_key_with(path, opened)?;
    let expected = published.metadata()?;
    let actual = fs::symlink_metadata(path)?;
    if read != Some(key) || expected.dev() != actual.dev() || expected.ino() != actual.ino() {
        return Err(io::Error::other("enrollment key changed"));
    }
    Ok(())
}

fn read_key(path: &Path) -> io::Result<Option<[u8; 32]>> {
    read_key_with(path, || {})
}

fn read_key_with(path: &Path, opened: impl FnOnce()) -> io::Result<Option<[u8; 32]>> {
    settings_directory(path)?;
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Ok(metadata) if !metadata.is_file() || metadata.mode() & 0o444 == 0 => {
            return Err(io::Error::other("expected a readable regular key file"));
        }
        Err(error) => return Err(error),
        Ok(_) => {}
    }
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    if file.metadata()?.mode() & 0o777 != 0o600 {
        storage::make_private(path)?;
    }
    opened();
    let mut text = String::new();
    file.take(65).read_to_string(&mut text)?;
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid API key");
    if text.len() > 64 {
        return Err(invalid());
    }
    let decoded = base64::engine::general_purpose::STANDARD.decode(text.trim()).map_err(|_| invalid())?;
    let key: [u8; 32] = decoded.try_into().map_err(|_| invalid())?;
    if key == [0; 32] {
        return Err(invalid());
    }
    Ok(Some(key))
}

impl KeyStore {
    pub fn open() -> Self {
        if storage::ready() {
            Self::load(crate::API_KEY)
        } else {
            crate::log_warning!("ESPHome pairing locked: settings storage is not ready");
            Self::waiting(crate::API_KEY)
        }
    }

    pub(super) fn load(path: &str) -> Self {
        let keys = Self::waiting(path);
        keys.read_from_volume();
        keys
    }

    fn waiting(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            key: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
            access: Arc::new(Access { startup: Mutex::new(Startup::WaitingForStorage), changed: Condvar::new() }),
            advertisement: Arc::new(Mutex::new(None)),
        }
    }

    fn read_from_volume(&self) {
        self.reload_with(storage::ready, File::sync_all);
    }

    fn reload_with(&self, ready: impl Fn() -> bool, sync: impl Fn(&File) -> io::Result<()>) {
        let mut startup = self.access.startup.lock().unwrap();
        if let Startup::Published(pending) = &*startup {
            if pending.verify(Path::new(&self.path), ready, sync, || {}).is_ok() {
                *self.key.lock().unwrap() = Some(pending.key);
                *startup = Startup::Ready;
            }
            return;
        }
        if matches!(*startup, Startup::Ready | Startup::SetupUntil(..)) {
            return;
        }
        let first = matches!(*startup, Startup::WaitingForStorage);
        *startup = Startup::Locked;
        match read_key(Path::new(&self.path)) {
            Ok(Some(key)) => {
                *self.key.lock().unwrap() = Some(key);
                *startup = Startup::Ready;
            }
            Ok(None) if first => crate::log_notice!("ESPHome pairing locked: local confirmation required"),
            Err(error) if first => crate::log_err!("ESPHome pairing locked: cannot load {}: {error}", self.path),
            _ => {}
        }
    }

    pub fn pairing(&self) -> Pairing {
        match *self.access.startup.lock().unwrap() {
            Startup::Ready => Pairing::Paired,
            Startup::SetupUntil(until, _) if Instant::now() < until => Pairing::Unprovisioned,
            _ => Pairing::Locked,
        }
    }

    pub(super) fn wait_for_access(&self) {
        loop {
            storage::wait_until_ready("ESPHome");
            self.read_from_volume();
            let startup = self.access.startup.lock().unwrap();
            if matches!(*startup, Startup::Ready | Startup::SetupUntil(..)) {
                return;
            }
            drop(self.access.changed.wait_timeout(startup, RETRY).unwrap());
        }
    }

    pub(super) fn advertise(&self, device: &Device) {
        let mut advertisement = self.advertisement.lock().unwrap();
        *advertisement = None;
        let pairing = self.pairing();
        if pairing != Pairing::Locked {
            *advertisement = mdns::Advertisement::start(device, pairing == Pairing::Paired);
        }
    }

    pub(super) fn expire_setup(&self, now: Instant) {
        let mut startup = self.access.startup.lock().unwrap();
        if matches!(*startup, Startup::SetupUntil(until, _) if now >= until) {
            *startup = Startup::Locked;
            self.generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub(super) fn install(&self, session: KeySession, key: [u8; 32]) -> io::Result<()> {
        self.install_when(session, key, storage::ready)
    }

    fn install_when(&self, session: KeySession, key: [u8; 32], ready: impl Fn() -> bool) -> io::Result<()> {
        self.install_observed(session, key, ready, File::sync_all, || {})
    }

    fn install_observed(&self, session: KeySession, key: [u8; 32], ready: impl Fn() -> bool, sync: impl Fn(&File) -> io::Result<()>, opened: impl FnOnce()) -> io::Result<()> {
        let mut startup = self.access.startup.lock().unwrap();
        match (&*startup, session.key) {
            (Startup::Ready, Some(_)) => self.store(session, key),
            (Startup::SetupUntil(..), None) => {
                let mut current = self.key.lock().unwrap();
                self.check(session)?;
                let Startup::SetupUntil(until, directory) = std::mem::replace(&mut *startup, Startup::Locked) else {
                    unreachable!()
                };
                self.generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let path = Path::new(&self.path);
                let file = publish(path, &directory, until, key, &ready)?;
                let pending = Publication { directory, file, key };
                if let Err(error) = pending.verify(path, ready, sync, opened) {
                    crate::log_warning!("ESPHome pairing locked: cannot confirm published key: {error}");
                    *startup = Startup::Published(pending);
                    return Err(error);
                }
                *current = Some(key);
                *startup = Startup::Ready;
                Ok(())
            }
            _ => Err(io::Error::other("pairing is closed")),
        }
    }

    pub(super) fn remove_pairing(&self, device: &Device, session: KeySession) -> io::Result<()> {
        let mut startup = self.access.startup.lock().unwrap();
        self.check(session)?;
        device.invalidate_sign_in()?;
        self.clear(session)?;
        *startup = Startup::Locked;
        crate::radio::forget_rest_client();
        device.tokens.sign_out();
        Ok(())
    }

    pub fn confirm_setup(&self, device: &Device) -> io::Result<()> {
        self.open_setup(storage::ready(), || {
            device.invalidate_sign_in()?;
            crate::radio::forget_rest_client();
            device.tokens.sign_out();
            device.restart_kiosk_signed_out();
            Ok(())
        })
    }

    fn open_setup(&self, ready: bool, reset: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let mut startup = self.access.startup.lock().unwrap();
        if !ready || !matches!(*startup, Startup::Locked) {
            return Err(io::Error::other("setup requires ready storage and an absent key"));
        }
        let path = Path::new(&self.path);
        let directory = pin_directory(path)?;
        if read_key(path)?.is_some() {
            return Err(io::Error::other("setup requires an absent key"));
        }
        temporary_key(&directory)?;
        reset()?;
        self.generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *startup = Startup::SetupUntil(Instant::now() + SETUP_WINDOW, directory);
        self.access.changed.notify_all();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-pairing-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn missing_or_damaged_keys_stay_locked() {
        let directory = scratch("missing");
        let path = directory.join("api.key");
        let load = || KeyStore::load(path.to_str().unwrap());
        assert_eq!(load().pairing(), Pairing::Locked);
        for data in [b"".as_slice(), b"broken", &[0xff], &[b'x'; 65]] {
            fs::write(&path, data).unwrap();
            assert_eq!(load().pairing(), Pairing::Locked);
        }
        fs::write(&path, base64::engine::general_purpose::STANDARD.encode([9; 32])).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0)).unwrap();
        assert_eq!(load().pairing(), Pairing::Locked);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(load().pairing(), Pairing::Locked);
        fs::remove_dir_all(&directory).unwrap();
        assert_eq!(load().pairing(), Pairing::Locked);
    }

    #[test]
    fn a_lost_key_and_a_recreated_volume_both_need_confirmation() {
        let directory = scratch("loss");
        let path = directory.join("api.key");
        let load = || KeyStore::load(path.to_str().unwrap());
        fs::write(&path, base64::engine::general_purpose::STANDARD.encode([9; 32])).unwrap();
        assert_eq!(load().pairing(), Pairing::Paired);
        fs::remove_file(&path).unwrap();
        assert_eq!(load().pairing(), Pairing::Locked);
        fs::remove_dir_all(&directory).unwrap();
        fs::create_dir(&directory).unwrap();
        assert_eq!(load().pairing(), Pairing::Locked);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_read_failure_recovers_only_to_a_verified_key_in_the_same_process() {
        let directory = scratch("retry");
        let path = directory.join("api.key");
        fs::write(&path, base64::engine::general_purpose::STANDARD.encode([9; 32])).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0)).unwrap();
        let keys = KeyStore::load(path.to_str().unwrap());
        assert_eq!(keys.pairing(), Pairing::Locked);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        keys.read_from_volume();
        assert_eq!(keys.current(), Some([9; 32]));
        assert_eq!(keys.pairing(), Pairing::Paired);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn late_storage_loads_the_existing_pairing_before_serving() {
        let directory = scratch("delayed");
        let path = directory.join("api.key");
        let keys = KeyStore::waiting(path.to_str().unwrap());
        assert_eq!(keys.pairing(), Pairing::Locked);
        assert!(keys.open_setup(true, || panic!()).is_err());
        fs::write(&path, base64::engine::general_purpose::STANDARD.encode([8; 32])).unwrap();
        keys.read_from_volume();
        assert_eq!(keys.pairing(), Pairing::Paired);
        assert_eq!(keys.current(), Some([8; 32]));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn setup_expires_and_an_old_connection_cannot_use_another_window() {
        let directory = scratch("window");
        let path = directory.join("api.key");
        let keys = KeyStore::load(path.to_str().unwrap());
        assert!(keys.install(keys.snapshot(), [8; 32]).is_err());
        assert!(keys.open_setup(false, || panic!()).is_err());
        assert!(keys.open_setup(true, || Err(io::Error::other("cannot sign out"))).is_err());
        assert_eq!(keys.pairing(), Pairing::Locked);
        keys.open_setup(true, || Ok(())).unwrap();
        assert_eq!(keys.pairing(), Pairing::Unprovisioned);
        assert!(keys.open_setup(true, || panic!()).is_err());
        let stale = keys.snapshot();
        keys.expire_setup(Instant::now() + SETUP_WINDOW);
        assert_eq!(keys.pairing(), Pairing::Locked);
        assert!(keys.install(stale, [8; 32]).is_err());
        keys.open_setup(true, || Ok(())).unwrap();
        assert!(keys.install(stale, [8; 32]).is_err());
        assert!(!path.exists());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn repair_is_excluded_through_readback_and_restart_loads_the_replacement() {
        let directory = scratch("repair-lock");
        let lock = directory.join("agent.lock");
        let path = directory.join("api.key");
        let agent = crate::single_instance::acquire(&lock).unwrap();
        let keys = KeyStore::load(path.to_str().unwrap());
        keys.open_setup(true, || Ok(())).unwrap();
        let blocked = || assert_eq!(crate::single_instance::acquire(&lock).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        keys.install_observed(keys.snapshot(), [8; 32], || true, File::sync_all, blocked).unwrap();
        assert_eq!(keys.pairing(), Pairing::Paired);
        blocked();
        drop(keys);
        drop(agent);
        let repair = crate::single_instance::acquire(&lock).unwrap();
        blocked();
        storage::write_private_durably(&path, base64::engine::general_purpose::STANDARD.encode([7; 32]).as_bytes()).unwrap();
        drop(repair);
        let _restart = crate::single_instance::acquire(&lock).unwrap();
        assert_eq!(KeyStore::load(path.to_str().unwrap()).current(), Some([7; 32]));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn replacing_the_name_after_readback_opens_invalidates_the_publication() {
        let directory = scratch("readback");
        let path = directory.join("api.key");
        let keys = KeyStore::load(path.to_str().unwrap());
        keys.open_setup(true, || Ok(())).unwrap();
        let session = keys.snapshot();
        let replace = || storage::write_private_durably(&path, base64::engine::general_purpose::STANDARD.encode([7; 32]).as_bytes()).unwrap();
        assert!(keys.install_observed(session, [8; 32], || true, File::sync_all, replace).is_err());
        assert_eq!(keys.pairing(), Pairing::Locked);
        assert_eq!(keys.current(), None);
        assert_ne!(keys.generation(), session.generation);
        assert_eq!(KeyStore::load(path.to_str().unwrap()).current(), Some([7; 32]));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn restored_key_wins_over_enrollment_and_rotation_still_requires_a_fresh_session() {
        let directory = scratch("restored");
        let path = directory.join("api.key");
        let load = || KeyStore::load(path.to_str().unwrap());
        let keys = load();
        keys.open_setup(true, || Ok(())).unwrap();
        let stale = keys.snapshot();
        let restored = base64::engine::general_purpose::STANDARD.encode([7; 32]);
        storage::write_private_durably(&path, restored.as_bytes()).unwrap();
        assert!(keys.install_when(stale, [8; 32], || true).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), restored);
        assert_eq!(keys.pairing(), Pairing::Locked);
        assert_ne!(keys.generation(), stale.generation);
        keys.read_from_volume();
        assert_eq!(keys.current(), Some([7; 32]));
        assert_eq!(load().current(), keys.current());
        assert!(keys.install(stale, [8; 32]).is_err());
        keys.install(keys.snapshot(), [9; 32]).unwrap();
        assert_eq!(load().current(), Some([9; 32]));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn uncertain_publication_requires_sync_and_the_original_file() {
        let directory = scratch("sync");
        let path = directory.join("api.key");
        let keys = KeyStore::load(path.to_str().unwrap());
        keys.open_setup(true, || Ok(())).unwrap();
        let fail = |_: &File| Err(io::Error::other("sync failed"));
        assert!(keys.install_observed(keys.snapshot(), [8; 32], || true, fail, || panic!()).is_err());
        assert_eq!(read_key(&path).unwrap(), Some([8; 32]));
        keys.reload_with(|| true, fail);
        assert_eq!(keys.pairing(), Pairing::Locked);
        assert_eq!(keys.current(), None);
        fs::remove_file(&path).unwrap();
        assert!(keys.open_setup(true, || panic!()).is_err());
        storage::write_private_durably(&path, base64::engine::general_purpose::STANDARD.encode([8; 32]).as_bytes()).unwrap();
        keys.reload_with(|| true, File::sync_all);
        assert_eq!(keys.pairing(), Pairing::Locked);
        assert_eq!(keys.current(), None);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn lost_readiness_after_publication_locks_until_verified_reload() {
        let directory = scratch("published");
        let path = directory.join("api.key");
        let keys = KeyStore::load(path.to_str().unwrap());
        keys.open_setup(true, || Ok(())).unwrap();
        let stale = keys.snapshot();
        assert!(keys.install_when(stale, [8; 32], || !path.exists()).is_err());
        assert_eq!(keys.pairing(), Pairing::Locked);
        assert_eq!(keys.current(), None);
        assert_ne!(keys.generation(), stale.generation);
        assert!(keys.open_setup(true, || panic!()).is_err());
        keys.reload_with(|| false, File::sync_all);
        assert_eq!(keys.pairing(), Pairing::Locked);
        keys.reload_with(|| true, File::sync_all);
        assert_eq!(keys.current(), Some([8; 32]));
        assert_eq!(KeyStore::load(path.to_str().unwrap()).current(), keys.current());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn replacement_directory_and_lost_readiness_revoke_confirmation() {
        let root = scratch("replacement");
        let directory = root.join("settings");
        fs::create_dir(&directory).unwrap();
        let path = directory.join("api.key");
        let keys = KeyStore::load(path.to_str().unwrap());
        keys.open_setup(true, || Ok(())).unwrap();
        assert!(keys.install_when(keys.snapshot(), [8; 32], || false).is_err());
        assert_eq!(keys.pairing(), Pairing::Locked);
        assert!(!path.exists());
        keys.open_setup(true, || Ok(())).unwrap();
        fs::rename(&directory, root.join("old")).unwrap();
        fs::create_dir(&directory).unwrap();
        assert!(keys.install_when(keys.snapshot(), [8; 32], || true).is_err());
        assert_eq!(keys.pairing(), Pairing::Locked);
        assert!(!path.exists());
        assert!(!root.join("old/api.key").exists());
        assert_eq!(KeyStore::load(path.to_str().unwrap()).pairing(), Pairing::Locked);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_one_concurrent_setup_can_commit() {
        let directory = scratch("single");
        let path = directory.join("api.key");
        let keys = KeyStore::load(path.to_str().unwrap());
        keys.open_setup(true, || Ok(())).unwrap();
        let session = keys.snapshot();
        let attempts = [8, 9].map(|marker| {
            let keys = keys.clone();
            std::thread::spawn(move || keys.install_when(session, [marker; 32], || true))
        });
        assert_eq!(attempts.map(|attempt| attempt.join().unwrap()).iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(keys.pairing(), Pairing::Paired);
        assert_eq!(read_key(&path).unwrap(), keys.current());
        assert!(keys.open_setup(true, || panic!()).is_err());
        fs::remove_dir_all(&directory).unwrap();
    }
}
