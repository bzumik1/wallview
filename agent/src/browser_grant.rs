use std::fs;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use crate::browser_allowed::{self, Grant, Verdict, FILE_NAME, TEMPORARY_PREFIX, TEMPORARY_SUFFIX};
use crate::storage;

const DATA_DIRECTORY: &str = "/data/wallview";
const CHECK_INTERVAL: Duration = Duration::from_secs(60);
const ROOT: u32 = 0;

static WRITER: Mutex<Writer> = Mutex::new(Writer { failing: false });

struct Writer {
    failing: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Allowed,
    Written(&'static str),
}

pub fn run() {
    storage::wait_until_ready(FILE_NAME);
    {
        let _writer = WRITER.lock().unwrap();
        remove_leftovers(Path::new(DATA_DIRECTORY));
    }
    loop {
        ensure();
        thread::sleep(CHECK_INTERVAL);
    }
}

pub fn ensure() {
    if !storage::ready() {
        return;
    }
    let mut writer = WRITER.lock().unwrap();
    let result = ensure_in(Path::new(DATA_DIRECTORY), Path::new(browser_allowed::BUILTIN_WIFI), ROOT);
    writer.report(result);
}

impl Writer {
    fn report(&mut self, result: io::Result<Outcome>) {
        match result {
            Ok(Outcome::Allowed) => self.failing = false,
            Ok(Outcome::Written(reason)) => {
                self.failing = false;
                crate::log_notice!("{FILE_NAME} {reason}, written for the current Wi-Fi configuration");
            }
            Err(error) => {
                if !self.failing {
                    crate::log_warning!("cannot write {FILE_NAME}: {error}");
                }
                self.failing = true;
            }
        }
    }
}

fn ensure_in(data: &Path, builtin_wifi: &Path, owner: u32) -> io::Result<Outcome> {
    let wifi = browser_allowed::current_wifi_hash(data, builtin_wifi);
    let reason = match browser_allowed::check(data, &wifi, owner) {
        Verdict::Allowed => return Ok(Outcome::Allowed),
        Verdict::Missing => "is missing",
        Verdict::Refused(reason) => reason,
    };
    browser_allowed::write(data, &Grant { url_known: true, network_trusted: true, wifi })?;
    Ok(Outcome::Written(reason))
}

fn remove_leftovers(data: &Path) {
    let Ok(entries) = fs::read_dir(data) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let leftover = name.starts_with(TEMPORARY_PREFIX) && name.ends_with(TEMPORARY_SUFFIX);
        if leftover && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;

    const CONFIG: &str = "ctrl_interface=/run/wpa_supplicant\nnetwork={\n\tssid=486f6d654e6574\n\tpsk=00ff\n}\n";
    const NO_BUILTIN: &str = "/nonexistent";

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-browser-grant-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn owner() -> u32 {
        unsafe { libc::geteuid() }
    }

    fn ensure_here(data: &Path) -> Outcome {
        ensure_in(data, Path::new(NO_BUILTIN), owner()).unwrap()
    }

    fn written(data: &Path) -> Grant {
        let path = data.join(FILE_NAME);
        let status = fs::symlink_metadata(&path).unwrap();
        assert!(status.file_type().is_file());
        assert_eq!((status.mode() & 0o7777, status.uid()), (0o600, owner()));
        Grant::parse(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn a_missing_grant_is_written_for_the_current_network_and_then_left_alone() {
        let data = scratch("missing");
        fs::write(data.join(browser_allowed::DATA_WIFI), CONFIG).unwrap();
        let wifi = browser_allowed::current_wifi_hash(&data, Path::new(NO_BUILTIN));
        assert_eq!(ensure_here(&data), Outcome::Written("is missing"));
        assert_eq!(written(&data), Grant { url_known: true, network_trusted: true, wifi: wifi.clone() });
        let before = fs::metadata(data.join(FILE_NAME)).unwrap().ino();
        assert_eq!(ensure_here(&data), Outcome::Allowed);
        assert_eq!(fs::metadata(data.join(FILE_NAME)).unwrap().ino(), before);
        fs::remove_file(data.join(FILE_NAME)).unwrap();
        assert_eq!(ensure_here(&data), Outcome::Written("is missing"));
        assert_eq!(written(&data).wifi, wifi);
        fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_new_network_gets_a_new_grant() {
        let data = scratch("network");
        assert_eq!(ensure_here(&data), Outcome::Written("is missing"));
        assert_eq!(written(&data).wifi, browser_allowed::wifi_hash(None));
        fs::write(data.join(browser_allowed::DATA_WIFI), CONFIG).unwrap();
        assert_eq!(ensure_here(&data), Outcome::Written("vouches for another Wi-Fi configuration"));
        assert_eq!(written(&data).wifi, browser_allowed::wifi_hash(Some(CONFIG)));
        assert_eq!(ensure_here(&data), Outcome::Allowed);
        fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_refused_grant_is_replaced() {
        let data = scratch("refused");
        let wifi = browser_allowed::wifi_hash(None);
        browser_allowed::write(&data, &Grant { url_known: true, network_trusted: false, wifi: wifi.clone() }).unwrap();
        assert_eq!(ensure_here(&data), Outcome::Written("says the network is not trusted"));
        fs::set_permissions(data.join(FILE_NAME), fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(ensure_here(&data), Outcome::Written("is not a regular file of root with mode 0600"));
        fs::write(data.join(FILE_NAME), "garbage\n").unwrap();
        fs::set_permissions(data.join(FILE_NAME), fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(ensure_here(&data), Outcome::Written("is not valid"));
        fs::remove_file(data.join(FILE_NAME)).unwrap();
        fs::write(data.join("elsewhere"), "kept\n").unwrap();
        std::os::unix::fs::symlink(data.join("elsewhere"), data.join(FILE_NAME)).unwrap();
        assert_eq!(ensure_here(&data), Outcome::Written("cannot be opened"));
        assert_eq!(written(&data).wifi, wifi);
        assert_eq!(fs::read_to_string(data.join("elsewhere")).unwrap(), "kept\n");
        fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_grant_that_cannot_be_written_is_an_error() {
        let data = scratch("unwritable");
        fs::create_dir(data.join(FILE_NAME)).unwrap();
        fs::write(data.join(FILE_NAME).join("child"), "x").unwrap();
        assert!(ensure_in(&data, Path::new(NO_BUILTIN), owner()).is_err());
        assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
        fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn only_temporary_grant_files_are_removed_as_leftovers() {
        let data = scratch("leftovers");
        for name in [".browser-allowed.812.0.tmp", ".browser-allowed.tmp", "browser-allowed", "url", "url.new", ".browser-allowed.812.0"] {
            fs::write(data.join(name), "x").unwrap();
        }
        fs::create_dir(data.join(".browser-allowed.dir.tmp")).unwrap();
        remove_leftovers(&data);
        let mut left: Vec<String> = fs::read_dir(&data).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [".browser-allowed.812.0", ".browser-allowed.dir.tmp", "browser-allowed", "url", "url.new"]);
        fs::remove_dir_all(&data).unwrap();
    }
}
