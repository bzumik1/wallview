use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

pub const FILE_NAME: &str = "browser-allowed";
pub const DATA_WIFI: &str = "wpa_supplicant.conf";
pub const BUILTIN_WIFI: &str = "/etc/wpa_supplicant.conf";
pub const TEMPORARY_PREFIX: &str = ".browser-allowed.";
pub const TEMPORARY_SUFFIX: &str = ".tmp";

const FORMAT: &str = "wallview-browser-allowed 1";
const HASH_DOMAIN: &[u8] = b"wallview network trust v1\0";
const MAX_SIZE: u64 = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub url_known: bool,
    pub network_trusted: bool,
    pub wifi: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    Missing,
    Refused(&'static str),
}

impl Grant {
    pub fn render(&self) -> String {
        format!("{FORMAT}\nurl-known {}\nnetwork-trusted {}\nwifi {}\n", u8::from(self.url_known), u8::from(self.network_trusted), self.wifi)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != FORMAT {
            return None;
        }
        let (mut url_known, mut network_trusted, mut wifi) = (None, None, None);
        for line in lines {
            match line.split_once(' ')? {
                ("url-known", value) => url_known = Some(flag(value)?),
                ("network-trusted", value) => network_trusted = Some(flag(value)?),
                ("wifi", value) if is_hash(value) => wifi = Some(value.to_string()),
                _ => return None,
            }
        }
        Some(Self { url_known: url_known?, network_trusted: network_trusted?, wifi: wifi? })
    }
}

fn flag(value: &str) -> Option<bool> {
    match value {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn is_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn wifi_hash(config: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(HASH_DOMAIN);
    let network = config.map(network_fields).unwrap_or_default();
    for (key, value) in &network {
        hasher.update(key.as_bytes());
        hasher.update(b"=");
        hasher.update(value.as_bytes());
        hasher.update(b"\0");
    }
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn network_fields(config: &str) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut inside = false;
    for line in config.lines().map(str::trim) {
        if !inside {
            inside = line.starts_with("network=") && line.ends_with('{');
            continue;
        }
        if line == "}" {
            break;
        }
        if let Some((key, value)) = line.split_once('=') {
            if matches!(key, "ssid" | "psk" | "key_mgmt" | "sae_password") {
                fields.push((key.to_string(), value.to_string()));
            }
        }
    }
    fields.sort();
    fields
}

pub fn current_wifi_hash(data: &Path, builtin: &Path) -> String {
    let read = |path: &Path| fs::read_to_string(path).ok();
    let config = read(&data.join(DATA_WIFI)).or_else(|| read(builtin));
    wifi_hash(config.as_deref())
}

pub fn write(data: &Path, grant: &Grant) -> io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = data.join(format!("{TEMPORARY_PREFIX}{}.{sequence}{TEMPORARY_SUFFIX}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let written = write_new(&temporary, grant).and_then(|()| fs::rename(&temporary, data.join(FILE_NAME)));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written?;
    File::open(data)?.sync_all()
}

fn write_new(path: &Path, grant: &Grant) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)?;
    file.write_all(grant.render().as_bytes())?;
    file.sync_all()
}

pub fn check(data: &Path, current_wifi: &str, owner: u32) -> Verdict {
    let path = data.join(FILE_NAME);
    let mut file = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Verdict::Missing,
        Err(_) => return Verdict::Refused("cannot be opened"),
    };
    let Ok(status) = file.metadata() else { return Verdict::Refused("cannot be read") };
    if !status.file_type().is_file() || status.uid() != owner || status.mode() & 0o7777 != 0o600 || status.size() > MAX_SIZE {
        return Verdict::Refused("is not a regular file of root with mode 0600");
    }
    let mut text = String::new();
    if file.read_to_string(&mut text).is_err() {
        return Verdict::Refused("cannot be read");
    }
    match Grant::parse(&text) {
        None => Verdict::Refused("is not valid"),
        Some(grant) if !grant.url_known => Verdict::Refused("says no dashboard URL is known"),
        Some(grant) if !grant.network_trusted => Verdict::Refused("says the network is not trusted"),
        Some(grant) if grant.wifi != current_wifi => Verdict::Refused("vouches for another Wi-Fi configuration"),
        Some(_) => Verdict::Allowed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    const CONFIG: &str = "ctrl_interface=/run/wpa_supplicant\nnetwork={\n\tssid=486f6d654e6574\n\tpsk=00ff\n}\n";

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-browser-allowed-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn owner() -> u32 {
        unsafe { libc::geteuid() }
    }

    #[test]
    fn the_hash_follows_ssid_and_key_only() {
        let hash = wifi_hash(Some(CONFIG));
        assert!(is_hash(&hash));
        assert_eq!(hash, wifi_hash(Some("network={\n psk=00ff\n ssid=486f6d654e6574\n scan_ssid=1\n}\n")));
        assert_ne!(hash, wifi_hash(Some(&CONFIG.replace("00ff", "00fe"))));
        assert_ne!(hash, wifi_hash(Some(&CONFIG.replace("486f", "486e"))));
        assert_ne!(hash, wifi_hash(None));
        assert_eq!(wifi_hash(None), wifi_hash(Some("ctrl_interface=/run/wpa_supplicant\n")));
    }

    #[test]
    fn a_written_grant_is_accepted_for_its_network_only() {
        let data = scratch("write");
        fs::write(data.join(DATA_WIFI), CONFIG).unwrap();
        let wifi = current_wifi_hash(&data, Path::new("/nonexistent"));
        assert_eq!(check(&data, &wifi, owner()), Verdict::Missing);
        write(&data, &Grant { url_known: true, network_trusted: true, wifi: wifi.clone() }).unwrap();
        assert_eq!(fs::metadata(data.join(FILE_NAME)).unwrap().mode() & 0o7777, 0o600);
        assert_eq!(check(&data, &wifi, owner()), Verdict::Allowed);
        fs::write(data.join(DATA_WIFI), CONFIG.replace("00ff", "1234")).unwrap();
        let changed = current_wifi_hash(&data, Path::new("/nonexistent"));
        assert!(matches!(check(&data, &changed, owner()), Verdict::Refused(_)));
        assert!(matches!(check(&data, &wifi, owner() + 1), Verdict::Refused(_)));
        write(&data, &Grant { url_known: true, network_trusted: false, wifi: wifi.clone() }).unwrap();
        assert!(matches!(check(&data, &wifi, owner()), Verdict::Refused(_)));
        write(&data, &Grant { url_known: false, network_trusted: true, wifi: wifi.clone() }).unwrap();
        assert!(matches!(check(&data, &wifi, owner()), Verdict::Refused(_)));
        fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn links_loose_modes_and_garbage_are_refused() {
        let data = scratch("refuse");
        let wifi = wifi_hash(None);
        let grant = Grant { url_known: true, network_trusted: true, wifi: wifi.clone() };
        let elsewhere = data.join("elsewhere");
        fs::write(&elsewhere, grant.render()).unwrap();
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, data.join(FILE_NAME)).unwrap();
        assert!(matches!(check(&data, &wifi, owner()), Verdict::Refused(_)));
        fs::remove_file(data.join(FILE_NAME)).unwrap();
        write(&data, &grant).unwrap();
        fs::set_permissions(data.join(FILE_NAME), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(check(&data, &wifi, owner()), Verdict::Refused(_)));
        fs::set_permissions(data.join(FILE_NAME), fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(data.join(FILE_NAME), "wallview-browser-allowed 1\nurl-known 1\n").unwrap();
        assert!(matches!(check(&data, &wifi, owner()), Verdict::Refused(_)));
        fs::create_dir(data.join("dir")).unwrap();
        assert!(matches!(check(&data.join("dir"), &wifi, owner()), Verdict::Missing));
        fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn writers_never_share_a_temporary_file_and_leave_none_behind() {
        let data = scratch("concurrent");
        let grant = Grant { url_known: true, network_trusted: true, wifi: wifi_hash(None) };
        let writers: Vec<_> = (0..8)
            .map(|_| {
                let (data, grant) = (data.clone(), grant.clone());
                std::thread::spawn(move || (0..20).all(|_| write(&data, &grant).is_ok()))
            })
            .collect();
        assert!(writers.into_iter().all(|writer| writer.join().unwrap()));
        assert_eq!(check(&data, &grant.wifi, owner()), Verdict::Allowed);
        assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
        fs::remove_file(data.join(FILE_NAME)).unwrap();
        fs::create_dir(data.join(FILE_NAME)).unwrap();
        fs::write(data.join(FILE_NAME).join("child"), "x").unwrap();
        assert!(write(&data, &grant).is_err());
        assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
        fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn grants_round_trip() {
        let grant = Grant { url_known: true, network_trusted: false, wifi: wifi_hash(Some(CONFIG)) };
        assert_eq!(Grant::parse(&grant.render()), Some(grant));
        assert_eq!(Grant::parse("wallview-browser-allowed 2\n"), None);
    }
}
