use std::collections::HashMap;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

const READY_FLAG: &str = "/run/wallview/storage-ready";
const MOUNT_TABLE: &str = "/proc/self/mountinfo";
const MOUNT_POINT: &str = "/data";
const DATA_DIRECTORY: &str = "/data/wallview";
const VOLATILE_FILE_SYSTEMS: [&str; 3] = ["tmpfs", "ramfs", "overlay"];
const RETRY: Duration = Duration::from_secs(5);
const SHARED_MODE: u32 = 0o666;
const PRIVATE_MODE: u32 = 0o600;

#[cfg(test)]
thread_local! {
    static FAILURES: std::cell::RefCell<std::collections::VecDeque<&'static str>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

#[cfg(test)]
pub fn fail_next(steps: &[&'static str]) {
    FAILURES.with_borrow_mut(|failures| *failures = steps.iter().copied().collect());
}

#[cfg(test)]
fn inject(step: &str) -> io::Result<()> {
    FAILURES.with_borrow_mut(|failures| {
        if failures.front().copied() == Some(step) {
            failures.pop_front();
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    })
}

pub fn ready() -> bool {
    Path::new(READY_FLAG).exists()
        && fs::read_to_string(MOUNT_TABLE).is_ok_and(|table| writable_mount(&table, MOUNT_POINT))
}

pub fn wait_until_ready(purpose: &str) {
    let mut reported = false;
    while !ready() {
        if !reported {
            crate::log_notice!("{purpose} waits until {MOUNT_POINT} is ready");
            reported = true;
        }
        thread::sleep(RETRY);
    }
}

fn writable_mount(mount_table: &str, mount_point: &str) -> bool {
    let Some(line) = mount_table.lines().rev().find(|line| line.split(' ').nth(4) == Some(mount_point)) else {
        return false;
    };
    let fields: Vec<&str> = line.split(' ').collect();
    let read_only = |options: Option<&&str>| options.is_some_and(|options| options.split(',').any(|option| option == "ro"));
    let separator = fields.iter().position(|field| *field == "-");
    let file_system = separator.and_then(|separator| fields.get(separator + 1));
    let super_options = separator.and_then(|separator| fields.get(separator + 3));
    !file_system.is_some_and(|file_system| VOLATILE_FILE_SYSTEMS.contains(file_system))
        && !read_only(fields.get(5))
        && !read_only(super_options)
}

fn lock_for(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let locks = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    locks.lock().unwrap().entry(path.to_path_buf()).or_default().clone()
}

pub fn write_durably(path: impl AsRef<Path>, contents: &[u8]) -> io::Result<()> {
    replace_durably(path.as_ref(), contents, SHARED_MODE)
}

pub fn write_setting(path: impl AsRef<Path>, contents: &[u8]) -> io::Result<()> {
    let path = path.as_ref();
    let lock = lock_for(path);
    let _guard = lock.lock().unwrap();
    replace(path, contents, SHARED_MODE)?;
    if let Err(error) = sync_parent(path) {
        crate::log_warning!("{error}");
    }
    Ok(())
}

pub fn write_private_durably(path: impl AsRef<Path>, contents: &[u8]) -> io::Result<()> {
    replace_durably(path.as_ref(), contents, PRIVATE_MODE)
}

pub fn make_private(path: impl AsRef<Path>) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(PRIVATE_MODE))
}

fn replace_durably(path: &Path, contents: &[u8], mode: u32) -> io::Result<()> {
    let lock = lock_for(path);
    let _guard = lock.lock().unwrap();
    replace(path, contents, mode)?;
    sync_parent(path)
}

fn replace(path: &Path, contents: &[u8], mode: u32) -> io::Result<()> {
    let temporary = PathBuf::from(format!("{}.new", path.display()));
    let _ = fs::remove_file(&temporary);
    #[cfg(test)]
    inject("create")?;
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(contents)?;
            #[cfg(test)]
            inject("data")?;
            file.sync_all()
        })
        .and_then(|_| {
            #[cfg(test)]
            inject("rename")?;
            fs::rename(&temporary, path)
        });
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    File::open(parent).and_then(|directory| {
        #[cfg(test)]
        inject("directory")?;
        directory.sync_all()
    }).map_err(|error| {
        io::Error::new(error.kind(), format!("durability uncertain for {}: cannot sync {}: {error}", path.display(), parent.display()))
    })
}

pub fn remove_durably(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    let lock = lock_for(path);
    let _guard = lock.lock().unwrap();
    remove_entry(path)?;
    sync_parent(path)
}

fn remove_entry(path: &Path) -> io::Result<()> {
    #[cfg(test)]
    inject("unlink")?;
    unlink(path)
}

fn unlink(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn key_matches(path: &Path, next: Option<&[u8]>) -> bool {
    match (next, fs::read(path)) {
        (Some(expected), Ok(actual)) => actual == expected,
        (None, Err(error)) => error.kind() == io::ErrorKind::NotFound,
        _ => false,
    }
}

fn restore_key(path: &Path, backup: &Path, previous: bool) -> io::Result<()> {
    #[cfg(test)]
    inject("restore")?;
    if previous {
        fs::rename(backup, path)
    } else {
        unlink(path)
    }
}

fn confirm_key(path: &Path, next: Option<&[u8]>, backup: &Path, previous: bool) -> io::Result<()> {
    let Err(error) = sync_parent(path) else {
        return Ok(());
    };
    if key_matches(path, next) && sync_parent(path).is_ok() {
        return Ok(());
    }
    match restore_key(path, backup, previous) {
        Ok(()) => {
            sync_parent(path)?;
            Err(error)
        }
        Err(restore) if key_matches(path, next) => {
            crate::log_warning!("{error}, cannot restore the previous key: {restore}, using the visible change");
            Ok(())
        }
        Err(restore) => Err(restore),
    }
}

pub fn change_key(path: &Path, next: Option<&[u8]>) -> io::Result<()> {
    let lock = lock_for(path);
    let _guard = lock.lock().unwrap();
    let backup = path.with_extension("key.previous.new");
    unlink(&backup)?;
    let previous = match fs::hard_link(path, &backup) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let change = match next {
        Some(bytes) => replace(path, bytes, PRIVATE_MODE),
        None => remove_entry(path),
    };
    let change = change.and_then(|()| confirm_key(path, next, &backup, previous));
    if previous {
        if let Err(error) = unlink(&backup) {
            crate::log_warning!("cannot remove the temporary key link: {error}");
        }
    }
    change
}

pub fn remove_leftovers() {
    remove_leftovers_in(Path::new(DATA_DIRECTORY));
}

fn remove_leftovers_in(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().ends_with(".new") && entry.path().is_file() {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-storage-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn accepts_only_a_writable_persistent_mount() {
        let table = "22 1 179:2 / / ro,relatime - erofs /dev/root ro\n31 22 7:0 / /data rw,noatime - ext4 /dev/loop1 rw\n";
        assert!(writable_mount(table, "/data"));
        assert!(!writable_mount(table, "/dat"));
        assert!(!writable_mount("22 1 179:2 / / ro - erofs /dev/root ro\n", "/data"));
        assert!(!writable_mount("31 22 7:0 / /data rw,noatime - ext4 /dev/loop1 ro,errors=remount-ro\n", "/data"));
        assert!(!writable_mount("31 22 7:0 / /data ro,noatime - ext4 /dev/loop1 rw\n", "/data"));
        assert!(!writable_mount("31 22 0:30 / /data rw - tmpfs tmpfs rw\n", "/data"));
        assert!(!writable_mount("31 22 0:31 / /data rw - overlay overlay rw,lowerdir=/a\n", "/data"));
        assert!(writable_mount("31 22 7:0 / /data rw shared:1 - ext4 /dev/loop1 rw\n", "/data"));
        assert!(!writable_mount(&format!("{table}40 22 7:2 / /data ro - ext4 /dev/loop2 ro\n"), "/data"));
    }

    #[test]
    fn writes_durably_and_replaces_the_file() {
        let directory = scratch("write");
        let path = directory.join("setting");
        write_durably(&path, b"one\n").unwrap();
        write_durably(&path, b"two\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two\n");
        assert!(!directory.join("setting.new").exists());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn writes_a_private_file_even_over_a_readable_leftover() {
        let directory = scratch("private");
        let path = directory.join("api.key");
        let leftover = directory.join("api.key.new");
        fs::write(&path, "old\n").unwrap();
        fs::write(&leftover, "partial").unwrap();
        fs::set_permissions(&leftover, Permissions::from_mode(0o644)).unwrap();
        write_private_durably(&path, b"new\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new\n");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!leftover.exists());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn removes_durably_and_tolerates_a_missing_file() {
        let directory = scratch("remove");
        let path = directory.join("api.key");
        write_durably(&path, b"key\n").unwrap();
        remove_durably(&path).unwrap();
        assert!(!path.exists());
        remove_durably(&path).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_setting_tracks_the_visible_value_only_after_the_rename() {
        let directory = scratch("setting");
        let path = directory.join("setting");
        fail_next(&["directory", "rename"]);
        write_setting(&path, b"visible").unwrap();
        assert!(write_setting(&path, b"failed").is_err());
        assert_eq!(fs::read(path).unwrap(), b"visible");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_visible_change_needs_a_directory_sync_even_when_retrying_removal() {
        let directory = scratch("sync");
        let path = directory.join("setting");
        fail_next(&["directory", "directory", "directory"]);
        let write = write_private_durably(&path, b"new");
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let remove = remove_durably(&path);
        assert!(!path.try_exists().unwrap());
        let retry = remove_durably(&path);
        remove_durably(&path).unwrap();
        fs::remove_dir_all(directory).unwrap();
        for result in [write, remove, retry] {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), io::Error::from_raw_os_error(libc::EIO).kind());
            assert!(error.to_string().contains("durability uncertain"));
        }
    }

    #[test]
    fn leaves_no_temporary_file_when_the_rename_fails() {
        let directory = scratch("fail");
        let target = directory.join("occupied");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("child"), "x").unwrap();
        assert!(write_durably(&target, b"value\n").is_err());
        assert!(!directory.join("occupied.new").exists());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn removes_only_leftover_temporary_files() {
        let directory = scratch("leftovers");
        fs::write(directory.join("url"), "u\n").unwrap();
        fs::write(directory.join("url.new"), "partial").unwrap();
        fs::create_dir(directory.join("folder.new")).unwrap();
        remove_leftovers_in(&directory);
        assert!(directory.join("url").exists());
        assert!(!directory.join("url.new").exists());
        assert!(directory.join("folder.new").exists());
        fs::remove_dir_all(&directory).unwrap();
    }
}
