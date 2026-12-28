use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{layout, sys};

pub const HEARTBEAT: &str = "ui.alive";
const FULL_TIMEOUT: i64 = 5;
const MAX_HEARTBEAT: usize = 128;

pub struct Settings {
    pub binary: PathBuf,
    pub fonts: PathBuf,
    pub socket: PathBuf,
    pub directory: PathBuf,
}

pub fn enabled(switch: &Path) -> bool {
    fs::read_to_string(switch).map_or(true, |text| text.trim() != "off")
}

pub fn language(setting: Option<&str>) -> String {
    let primary = setting.unwrap_or_default().split(['-', '_', '.', '@']).next().unwrap_or_default().to_ascii_lowercase();
    if (2..=3).contains(&primary.len()) && primary.bytes().all(|byte| byte.is_ascii_lowercase()) {
        primary
    } else {
        "en".into()
    }
}

fn stale_full(text: &str, pid: libc::pid_t, now: i64) -> bool {
    let Some(line) = text.strip_suffix('\n') else { return false };
    let mut fields = line.split(' ');
    let Some(at) = fields.next().and_then(|value| value.parse::<i64>().ok()) else { return false };
    let Some(owner) = fields.next().and_then(|value| value.parse::<libc::pid_t>().ok()) else { return false };
    let Some(screen) = fields.next() else { return false };
    at >= 0
        && now.saturating_sub(at) > FULL_TIMEOUT
        && owner == pid
        && screen.split('-').all(|word| !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase()))
        && fields.next() == Some("software")
        && fields.next() == Some("1")
        && fields.next().is_some_and(|age| age == "-" || age.parse::<u64>().is_ok())
        && fields.next() == Some("full")
        && fields.next().is_none()
}

fn stale_file(path: &Path, pid: libc::pid_t, uid: libc::uid_t, now: i64) -> io::Result<bool> {
    let mut file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let status = file.metadata()?;
    if !status.is_file() || status.uid() != uid || status.len() > MAX_HEARTBEAT as u64 {
        return Ok(false);
    }
    let mut bytes = [0; MAX_HEARTBEAT + 1];
    let count = file.read(&mut bytes)?;
    if count != status.len() as usize || !std::str::from_utf8(&bytes[..count]).is_ok_and(|text| stale_full(text, pid, now)) {
        return Ok(false);
    }
    let current = fs::symlink_metadata(path)?;
    Ok(current.ino() == status.ino() && current.dev() == status.dev())
}

pub fn blocking_dashboard(directory: &Path, pid: libc::pid_t, now: i64) -> bool {
    stale_file(&directory.join(HEARTBEAT), pid, layout::UI_UID, now).unwrap_or(false)
        && fs::metadata(format!("/proc/{pid}")).is_ok_and(|process| process.uid() == layout::UI_UID)
}

pub fn prepare_directory(directory: &Path) -> io::Result<()> {
    match fs::symlink_metadata(directory) {
        Ok(status) if status.is_dir() && status.uid() == layout::UI_UID && status.mode() & 0o7777 == 0o755 => {
            let _ = fs::remove_file(directory.join(HEARTBEAT));
            return Ok(());
        }
        Ok(_) => {
            let aside = directory.with_extension("old");
            match fs::symlink_metadata(&aside) {
                Ok(status) if status.is_dir() => fs::remove_dir_all(&aside)?,
                Ok(_) => fs::remove_file(&aside)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            fs::rename(directory, &aside)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let path = sys::path(directory)?;
    sys::check(unsafe { libc::mkdir(path.as_ptr(), 0o755) })?;
    sys::check(unsafe { libc::chown(path.as_ptr(), layout::UI_UID, layout::UI_GID) })?;
    sys::check(unsafe { libc::chmod(path.as_ptr(), 0o755) }).map(drop)
}

pub fn arguments(settings: &Settings, language: &str) -> Vec<String> {
    vec![
        "run".into(),
        settings.fonts.display().to_string(),
        settings.socket.display().to_string(),
        settings.directory.join(HEARTBEAT).display().to_string(),
        language.into(),
    ]
}

pub fn spawn(settings: &Settings, wayland_socket: &Path, language: &str) -> io::Result<libc::pid_t> {
    let parent = unsafe { libc::getpid() };
    let last_capability = fs::read_to_string("/proc/sys/kernel/cap_last_cap")?.trim().parse::<libc::c_ulong>().map_err(io::Error::other)?;
    let mut command = Command::new(&settings.binary);
    command
        .args(arguments(settings, language))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &settings.directory)
        .env("XDG_RUNTIME_DIR", &settings.directory)
        .env("WAYLAND_DISPLAY", wayland_socket)
        .current_dir("/")
        .stdin(Stdio::null());
    unsafe {
        command.pre_exec(move || {
            for capability in 0..=last_capability {
                sys::check(libc::prctl(libc::PR_CAPBSET_DROP, capability, 0, 0, 0))?;
            }
            let groups = [layout::WAYLAND_GID];
            sys::check(libc::setgroups(groups.len(), groups.as_ptr()))?;
            sys::check(libc::setresgid(layout::UI_GID, layout::UI_GID, layout::UI_GID))?;
            sys::check(libc::setresuid(layout::UI_UID, layout::UI_UID, layout::UI_UID))?;
            sys::check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
            sys::check(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0))?;
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            libc::umask(0o022);
            Ok(())
        });
    }
    let child = command.spawn().map_err(|error| sys::context(error, settings.binary.display()))?;
    Ok(child.id() as libc::pid_t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_off_disables_the_ui() {
        let directory = std::env::temp_dir().join(format!("wallview-kiosk-ui-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let switch = directory.join("ui");
        assert!(enabled(&switch));
        fs::write(&switch, "off\n").unwrap();
        assert!(!enabled(&switch));
        fs::write(&switch, "on\n").unwrap();
        assert!(enabled(&switch));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn only_a_current_child_with_full_input_older_than_five_seconds_is_stale() {
        let line = "10 42 dashboard software 1 - full\n";
        assert!(stale_full(line, 42, 16));
        assert!(stale_full("10 42 display-off software 1 314 full\n", 42, 16));
        assert!(!stale_full(line, 42, 15));
        assert!(!stale_full(line, 42, 9));
        assert!(!stale_full(line, 41, 16));
        for broken in [
            "10 42 dashboard software 1 -\n", "10 42 dashboard software 1 - strip\n", "10 42 dashboard software 1 - full",
            "10 42 dashboard software 1 - full extra\n", "10 42 dashboard software 1 - full\n\n", "10 42 dashboard software 1 ? full\n",
            "10 42 dashboard software 0 - full\n", "10 42 dashboard ? 1 - full\n", "-1 42 dashboard software 1 - full\n", "",
        ] {
            assert!(!stale_full(broken, 42, 30), "{broken:?}");
        }
    }

    #[test]
    fn never_follow_a_link_or_block_on_a_pipe_in_the_ui_directory() {
        let directory = std::env::temp_dir().join(format!("wallview-kiosk-beat-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join(HEARTBEAT);
        let uid = unsafe { libc::geteuid() };
        let stale = || stale_file(&path, 42, uid, 16).unwrap_or(false);
        assert!(!stale());
        let target = directory.join("target");
        fs::write(&target, "10 42 dashboard software 1 - full\n").unwrap();
        assert!(stale_file(&target, 42, uid, 16).unwrap());
        assert!(!stale_file(&target, 42, uid.wrapping_add(1), 16).unwrap());
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(!stale());
        fs::remove_file(&path).unwrap();
        let fifo = sys::path(&path).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(!stale());
        fs::remove_file(&path).unwrap();
        fs::write(&path, format!("10 42 {} software 1 - full\n", "a".repeat(MAX_HEARTBEAT))).unwrap();
        assert!(!stale());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn takes_the_language_code_of_the_setting() {
        assert_eq!(language(Some("cs")), "cs");
        assert_eq!(language(Some("cs-CZ")), "cs");
        assert_eq!(language(Some("CS_cz")), "cs");
        assert_eq!(language(Some("cs_CZ.UTF-8")), "cs");
        assert_eq!(language(Some("de_DE.UTF-8@euro")), "de");
        assert_eq!(language(Some("en-GB")), "en");
        assert_eq!(language(Some("csb")), "csb");
        assert_eq!(language(Some("czech")), "en");
        assert_eq!(language(Some("C.UTF-8")), "en");
        assert_eq!(language(Some("")), "en");
        assert_eq!(language(None), "en");
    }

    #[test]
    fn runs_the_service_with_its_heartbeat() {
        let settings = Settings {
            binary: "/usr/bin/wallview-ui".into(),
            fonts: "/usr/share/wallview/ui/fonts".into(),
            socket: "/run/wallview/ui.sock".into(),
            directory: "/run/wallview/ui".into(),
        };
        assert_eq!(arguments(&settings, "cs"), ["run", "/usr/share/wallview/ui/fonts", "/run/wallview/ui.sock", "/run/wallview/ui/ui.alive", "cs"]);
    }
}
