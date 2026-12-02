use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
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

pub fn ready() -> bool {
    Path::new(READY_FLAG).exists()
        && fs::read_to_string(MOUNT_TABLE).is_ok_and(|table| writable_mount(&table, MOUNT_POINT))
}

pub fn wait_until_ready(purpose: &str) {
    let mut reported = false;
    while !ready() {
        if !reported {
            eprintln!("wallview-agent: {purpose} waits until {MOUNT_POINT} is ready");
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
    let path = path.as_ref();
    let lock = lock_for(path);
    let _guard = lock.lock().unwrap();
    let temporary = PathBuf::from(format!("{}.new", path.display()));
    let written = File::create(&temporary)
        .and_then(|mut file| {
            file.write_all(contents)?;
            file.sync_all()
        })
        .and_then(|_| fs::rename(&temporary, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Some(directory) = path.parent() {
        if let Err(error) = File::open(directory).and_then(|directory| directory.sync_all()) {
            eprintln!("wallview-agent: cannot sync {}: {error}", directory.display());
        }
    }
    Ok(())
}

pub fn remove_durably(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    let lock = lock_for(path);
    let _guard = lock.lock().unwrap();
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    if let Some(directory) = path.parent() {
        if let Err(error) = File::open(directory).and_then(|directory| directory.sync_all()) {
            eprintln!("wallview-agent: cannot sync {}: {error}", directory.display());
        }
    }
    Ok(())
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
