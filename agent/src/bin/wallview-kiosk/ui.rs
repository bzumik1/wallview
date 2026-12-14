use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{layout, sys};

pub const HEARTBEAT: &str = "ui.alive";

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
