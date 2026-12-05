use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};

use serde_json::{json, Map, Value};

use crate::sys;

const SINGLETONS: [&CStr; 3] = [c"SingletonLock", c"SingletonSocket", c"SingletonCookie"];
const LAST_VERSION: &CStr = c"Last Version";
const DEFAULT: &CStr = c"Default";
const PREFERENCES: &CStr = c"Preferences";
const PREFERENCES_NEW: &CStr = c".Preferences.wallview";
const PARTITION_KEY: &str = "x";
const ZOOM_FACTOR: f64 = 1.5;
const MAX_DEPTH: usize = 32;
const MAX_VERSION_FILE: usize = 64;
const MAX_PREFERENCES: usize = 16 << 20;
pub const CACHE_LIMIT: u64 = 512 << 20;
const CACHES: &[&[&CStr]] = &[
    &[c"Default", c"Cache"],
    &[c"Default", c"Code Cache"],
    &[c"Default", c"GPUCache"],
    &[c"Default", c"DawnGraphiteCache"],
    &[c"Default", c"DawnWebGPUCache"],
    &[c"Default", c"Service Worker", c"CacheStorage"],
    &[c"Default", c"Service Worker", c"ScriptCache"],
    &[c"GrShaderCache"],
    &[c"GraphiteDawnCache"],
    &[c"ShaderCache"],
    &[c".cache"],
];

#[derive(Debug, Clone, PartialEq, PartialOrd)]
pub struct Version(Vec<u32>);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let parts = text.trim().split('.').map(|part| {
            (!part.is_empty() && part.len() <= 9 && part.bytes().all(|byte| byte.is_ascii_digit())).then(|| part.parse().ok()).flatten()
        });
        let parts: Option<Vec<u32>> = parts.collect();
        parts.filter(|parts| parts.len() <= 4).map(Version)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = self.0.iter().map(u32::to_string).collect();
        formatter.write_str(&parts.join("."))
    }
}

pub struct Request {
    pub fresh: bool,
    pub installed: Option<Version>,
    pub cache_limit: u64,
}

pub fn prepare(profile: &OwnedFd, request: &Request) -> io::Result<Vec<String>> {
    let mut notes = Vec::new();
    let fresh = if request.fresh { Some("requested".to_string()) } else { downgrade(profile, request.installed.as_ref()) };
    let fresh = match fresh {
        Some(reason) => Some(reason),
        None => match size(profile, 0) {
            Ok(size) if size > request.cache_limit => {
                wipe_caches(profile)?;
                notes.push(format!("caches wiped, the profile had {} MiB", size >> 20));
                None
            }
            Ok(_) => None,
            Err(error) => Some(format!("size unknown: {error}")),
        },
    };
    if let Some(reason) = fresh {
        empty(profile)?;
        notes.push(format!("fresh profile: {reason}"));
    }
    if let Err(error) = start_steps(profile) {
        notes.push(format!("fresh profile: {error}"));
        empty(profile)?;
        start_steps(profile)?;
    }
    Ok(notes)
}

fn downgrade(profile: &OwnedFd, installed: Option<&Version>) -> Option<String> {
    let installed = installed?;
    match read_regular(profile, LAST_VERSION, MAX_VERSION_FILE) {
        Ok(None) => None,
        Ok(Some(bytes)) => match std::str::from_utf8(&bytes).ok().and_then(Version::parse) {
            Some(version) if version > *installed => Some(format!("profile of Chromium {version}, newer than {installed}")),
            Some(_) => None,
            None => Some("unreadable Last Version".into()),
        },
        Err(error) => Some(format!("Last Version: {error}")),
    }
}

fn start_steps(profile: &OwnedFd) -> io::Result<()> {
    for name in SINGLETONS {
        remove(profile, name).map_err(|error| sys::context(error, name.to_string_lossy()))?;
    }
    let default = match sys::open_directory(profile.as_raw_fd(), DEFAULT) {
        Err(error) if error.raw_os_error() == Some(libc::ENOENT) => {
            sys::check(unsafe { libc::mkdirat(profile.as_raw_fd(), DEFAULT.as_ptr(), 0o700) })?;
            sys::open_directory(profile.as_raw_fd(), DEFAULT)
        }
        other => other,
    }
    .map_err(|error| sys::context(error, "Default"))?;
    let current = read_regular(&default, PREFERENCES, MAX_PREFERENCES).map_err(|error| sys::context(error, "Preferences"))?;
    let mut preferences = match current.and_then(|bytes| serde_json::from_slice(&bytes).ok()) {
        Some(Value::Object(preferences)) => preferences,
        _ => Map::new(),
    };
    if set_zoom(&mut preferences) {
        let bytes = serde_json::to_vec(&preferences).map_err(io::Error::other)?;
        write_atomically(&default, &bytes).map_err(|error| sys::context(error, "Preferences"))?;
    }
    Ok(())
}

pub fn zoom_level() -> f64 {
    ZOOM_FACTOR.ln() / 1.2f64.ln()
}

fn set_zoom(preferences: &mut Map<String, Value>) -> bool {
    let level = zoom_level();
    let partition = preferences.entry("partition").or_insert_with(|| json!({}));
    if !partition.is_object() {
        *partition = json!({});
    }
    let Value::Object(partition) = partition else { unreachable!() };
    let mut changed = false;
    let current = partition.get("default_zoom_level").and_then(|levels| levels.get(PARTITION_KEY)).and_then(Value::as_f64);
    if !current.is_some_and(|current| (current - level).abs() < 1e-9) {
        let levels = partition.entry("default_zoom_level").or_insert_with(|| json!({}));
        if !levels.is_object() {
            *levels = json!({});
        }
        levels[PARTITION_KEY] = json!(level);
        changed = true;
    }
    let all_empty = |hosts: &Value| hosts.as_object().is_some_and(|hosts| hosts.values().all(|host| host.as_object().is_some_and(Map::is_empty)));
    if partition.get("per_host_zoom_levels").is_some_and(|hosts| !all_empty(hosts)) {
        partition.remove("per_host_zoom_levels");
        changed = true;
    }
    changed
}

fn write_atomically(directory: &OwnedFd, bytes: &[u8]) -> io::Result<()> {
    remove(directory, PREFERENCES_NEW)?;
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW;
    let file = sys::openat(directory.as_raw_fd(), PREFERENCES_NEW, flags, 0o600)?;
    sys::write_all(&file, bytes)?;
    sys::fsync(&file)?;
    drop(file);
    let fd = directory.as_raw_fd();
    sys::check(unsafe { libc::renameat(fd, PREFERENCES_NEW.as_ptr(), fd, PREFERENCES.as_ptr()) })?;
    sys::fsync(directory)
}

fn read_regular(directory: &OwnedFd, name: &CStr, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let file = match sys::openat(directory.as_raw_fd(), name, libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK, 0) {
        Err(error) if error.raw_os_error() == Some(libc::ENOENT) => return Ok(None),
        other => other?,
    };
    if !sys::is_regular(&sys::fstat(&file)?) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a regular file"));
    }
    sys::read_to_end(&file, limit).map(Some)
}

fn remove(directory: &OwnedFd, name: &CStr) -> io::Result<()> {
    let status = match sys::lstatat(directory.as_raw_fd(), name) {
        Err(error) if error.raw_os_error() == Some(libc::ENOENT) => return Ok(()),
        other => other?,
    };
    if sys::is_directory(&status) {
        let child = open_to_empty(directory, name)?;
        empty(&child)?;
        sys::unlinkat(directory.as_raw_fd(), name, libc::AT_REMOVEDIR)
    } else {
        sys::unlinkat(directory.as_raw_fd(), name, 0)
    }
}

fn empty(root: &OwnedFd) -> io::Result<()> {
    let mut moved = 0;
    while empty_below(root, root, 0, &mut moved)? {}
    Ok(())
}

fn empty_below(root: &OwnedFd, directory: &OwnedFd, depth: usize, moved: &mut u64) -> io::Result<bool> {
    let mut lifted = false;
    for name in sys::entries(directory)? {
        let status = match sys::lstatat(directory.as_raw_fd(), &name) {
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => continue,
            other => other?,
        };
        if !sys::is_directory(&status) {
            sys::unlinkat(directory.as_raw_fd(), &name, 0)?;
        } else if depth >= MAX_DEPTH {
            make_writable(directory, &name)?;
            lift(root, directory, &name, moved)?;
            lifted = true;
        } else {
            let child = open_to_empty(directory, &name)?;
            lifted |= empty_below(root, &child, depth + 1, moved)?;
            sys::unlinkat(directory.as_raw_fd(), &name, libc::AT_REMOVEDIR)?;
        }
    }
    Ok(lifted)
}

fn make_writable(directory: &OwnedFd, name: &CStr) -> io::Result<()> {
    sys::check(unsafe { libc::fchmodat(directory.as_raw_fd(), name.as_ptr(), 0o700, 0) }).map(drop)
}

fn open_to_empty(directory: &OwnedFd, name: &CStr) -> io::Result<OwnedFd> {
    make_writable(directory, name)?;
    sys::open_directory(directory.as_raw_fd(), name)
}

fn lift(root: &OwnedFd, directory: &OwnedFd, name: &CStr, moved: &mut u64) -> io::Result<()> {
    loop {
        *moved += 1;
        let target = CString::new(format!(".wallview-lifted-{moved}")).map_err(io::Error::other)?;
        let result = unsafe {
            libc::renameat2(directory.as_raw_fd(), name.as_ptr(), root.as_raw_fd(), target.as_ptr(), libc::RENAME_NOREPLACE)
        };
        match sys::check(result) {
            Err(error) if error.raw_os_error() == Some(libc::EEXIST) => continue,
            other => return other.map(drop),
        }
    }
}

fn size(directory: &OwnedFd, depth: usize) -> io::Result<u64> {
    let mut total = 0u64;
    for name in sys::entries(directory)? {
        let status = match sys::lstatat(directory.as_raw_fd(), &name) {
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => continue,
            other => other?,
        };
        total = total.saturating_add(status.st_blocks as u64 * 512);
        if sys::is_directory(&status) {
            if depth >= MAX_DEPTH {
                return Err(io::Error::other(format!("deeper than {MAX_DEPTH} directories")));
            }
            total = total.saturating_add(size(&sys::open_directory(directory.as_raw_fd(), &name)?, depth + 1)?);
        }
    }
    Ok(total)
}

fn wipe_caches(profile: &OwnedFd) -> io::Result<()> {
    for path in CACHES {
        let (last, parents) = path.split_last().expect("cache paths are not empty");
        let mut directory = None;
        let mut reachable = true;
        for parent in parents {
            let at = directory.as_ref().unwrap_or(profile).as_raw_fd();
            match sys::open_directory(at, parent) {
                Ok(fd) => directory = Some(fd),
                Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP)) => {
                    reachable = false;
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        if reachable {
            remove(directory.as_ref().unwrap_or(profile), last)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{symlink, MetadataExt};
    use std::path::{Path, PathBuf};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("wallview-kiosk-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(path.join("profile")).unwrap();
            fs::create_dir_all(path.join("outside")).unwrap();
            fs::write(path.join("outside/canary"), "canary").unwrap();
            Scratch(path)
        }

        fn profile(&self) -> PathBuf {
            self.0.join("profile")
        }

        fn open(&self) -> OwnedFd {
            let path = sys::path(&self.profile()).unwrap();
            sys::open_directory(libc::AT_FDCWD, &path).unwrap()
        }

        fn outside_untouched(&self) {
            assert_eq!(fs::read_to_string(self.0.join("outside/canary")).unwrap(), "canary");
            assert_eq!(fs::read_dir(self.0.join("outside")).unwrap().count(), 1);
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn request() -> Request {
        Request { fresh: false, installed: Version::parse("156.0.8078.114"), cache_limit: CACHE_LIMIT }
    }

    fn preferences(profile: &Path) -> Value {
        serde_json::from_slice(&fs::read(profile.join("Default/Preferences")).unwrap()).unwrap()
    }

    fn zoom(profile: &Path) -> f64 {
        preferences(profile)["partition"]["default_zoom_level"][PARTITION_KEY].as_f64().unwrap()
    }

    #[test]
    fn compares_full_versions() {
        let installed = Version::parse("156.0.8078.114").unwrap();
        assert!(Version::parse("156.0.8078.115").unwrap() > installed);
        assert!(Version::parse("157.0.1.0").unwrap() > installed);
        assert!(Version::parse("156.0.8078.9").unwrap() < installed);
        assert_eq!(Version::parse(" 156.0.8078.114\n"), Some(installed));
        for bad in ["", "156..1", "+156.0", "156.0.a", "1.2.3.4.5", "9999999999"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn removes_singletons_and_sets_the_zoom_once() {
        let scratch = Scratch::new("singletons");
        let profile = scratch.profile();
        symlink(scratch.0.join("outside/canary"), profile.join("SingletonLock")).unwrap();
        symlink("/nonexistent", profile.join("SingletonCookie")).unwrap();
        fs::create_dir(profile.join("SingletonSocket")).unwrap();
        fs::write(profile.join("SingletonSocket/inner"), "x").unwrap();
        fs::write(profile.join("Local State"), "{}").unwrap();
        let notes = prepare(&scratch.open(), &request()).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        for name in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
            assert!(fs::symlink_metadata(profile.join(name)).is_err(), "{name}");
        }
        assert!(profile.join("Local State").exists());
        assert!((zoom(&profile) - 2.2239010857415).abs() < 1e-9);
        let inode = fs::metadata(profile.join("Default/Preferences")).unwrap().ino();
        prepare(&scratch.open(), &request()).unwrap();
        assert_eq!(fs::metadata(profile.join("Default/Preferences")).unwrap().ino(), inode);
        scratch.outside_untouched();
    }

    #[test]
    fn keeps_other_preferences_and_clears_per_host_zoom() {
        let scratch = Scratch::new("preferences");
        let profile = scratch.profile();
        fs::create_dir(profile.join("Default")).unwrap();
        let before = json!({
            "intl": {"accept_languages": "cs"},
            "partition": {"default_zoom_level": {"x": 0.0, "123": 1.0}, "per_host_zoom_levels": {"x": {"ha.example": {"zoom_level": 3.0}}}},
        });
        fs::write(profile.join("Default/Preferences"), before.to_string()).unwrap();
        prepare(&scratch.open(), &request()).unwrap();
        let after = preferences(&profile);
        assert_eq!(after["intl"], before["intl"]);
        assert_eq!(after["partition"]["default_zoom_level"]["123"], json!(1.0));
        assert!(after["partition"].get("per_host_zoom_levels").is_none());
        assert!((zoom(&profile) - zoom_level()).abs() < 1e-12);
        fs::write(profile.join("Default/Preferences"), r#"{"partition": {"default_zoom_level": {"x": 2.223901085741545}, "per_host_zoom_levels": {"x": {}}}}"#).unwrap();
        let inode = fs::metadata(profile.join("Default/Preferences")).unwrap().ino();
        prepare(&scratch.open(), &request()).unwrap();
        assert_eq!(fs::metadata(profile.join("Default/Preferences")).unwrap().ino(), inode);
    }

    #[test]
    fn a_planted_link_gives_a_fresh_profile_and_is_never_followed() {
        for planted in ["Default", "Default/Preferences", "Last Version"] {
            let scratch = Scratch::new("planted");
            let profile = scratch.profile();
            fs::create_dir(profile.join("Default")).unwrap();
            fs::write(profile.join("Default/History"), "old").unwrap();
            let target = if planted == "Default" { scratch.0.join("outside") } else { scratch.0.join("outside/canary") };
            let _ = fs::remove_dir_all(profile.join(planted));
            symlink(&target, profile.join(planted)).unwrap();
            let notes = prepare(&scratch.open(), &request()).unwrap();
            assert!(notes.iter().any(|note| note.starts_with("fresh profile")), "{planted}: {notes:?}");
            assert!(!profile.join("Default/History").exists(), "{planted}");
            assert!(fs::symlink_metadata(profile.join("Default/Preferences")).unwrap().file_type().is_file(), "{planted}");
            scratch.outside_untouched();
        }
    }

    #[test]
    fn a_planted_fifo_does_not_block() {
        let scratch = Scratch::new("fifo");
        let profile = scratch.profile();
        fs::create_dir(profile.join("Default")).unwrap();
        let fifo = sys::path(&profile.join("Default/Preferences")).unwrap();
        sys::check(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }).unwrap();
        let notes = prepare(&scratch.open(), &request()).unwrap();
        assert!(notes.iter().any(|note| note.starts_with("fresh profile")), "{notes:?}");
        assert!(fs::symlink_metadata(profile.join("Default/Preferences")).unwrap().file_type().is_file());
    }

    #[test]
    fn a_newer_profile_or_a_request_starts_fresh() {
        for (version, fresh) in [("157.0.1.2", true), ("156.0.8078.115", true), ("156.0.8078.114", false), ("155.1.2.3", false), ("garbage", true)] {
            let scratch = Scratch::new("downgrade");
            let profile = scratch.profile();
            fs::write(profile.join("Last Version"), version).unwrap();
            fs::write(profile.join("Cookies"), "c").unwrap();
            prepare(&scratch.open(), &request()).unwrap();
            assert_eq!(!profile.join("Cookies").exists(), fresh, "{version}");
        }
        let scratch = Scratch::new("requested");
        fs::write(scratch.profile().join("Cookies"), "c").unwrap();
        prepare(&scratch.open(), &Request { fresh: true, ..request() }).unwrap();
        assert!(!scratch.profile().join("Cookies").exists());
    }

    #[test]
    fn empties_a_tree_deeper_than_the_walk() {
        let scratch = Scratch::new("deep");
        let mut path = scratch.profile();
        for level in 0..(MAX_DEPTH * 3) {
            path.push(format!("d{level}"));
        }
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("leaf"), "x").unwrap();
        symlink(scratch.0.join("outside"), path.join("link")).unwrap();
        prepare(&scratch.open(), &Request { fresh: true, ..request() }).unwrap();
        let left: Vec<_> = fs::read_dir(scratch.profile()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(left, ["Default"]);
        scratch.outside_untouched();
    }

    #[test]
    fn wipes_rebuildable_caches_above_the_limit() {
        let scratch = Scratch::new("caches");
        let profile = scratch.profile();
        fs::create_dir_all(profile.join("Default/Service Worker/CacheStorage/abc")).unwrap();
        fs::write(profile.join("Default/Service Worker/CacheStorage/abc/blob"), vec![1u8; 64 << 10]).unwrap();
        fs::create_dir_all(profile.join("Default/Local Storage")).unwrap();
        fs::write(profile.join("Default/Local Storage/data"), "keep").unwrap();
        symlink(scratch.0.join("outside"), profile.join("GrShaderCache")).unwrap();
        prepare(&scratch.open(), &Request { cache_limit: 1 << 30, ..request() }).unwrap();
        assert!(profile.join("Default/Service Worker/CacheStorage/abc/blob").exists());
        let notes = prepare(&scratch.open(), &Request { cache_limit: 16 << 10, ..request() }).unwrap();
        assert!(notes.iter().any(|note| note.starts_with("caches wiped")), "{notes:?}");
        assert!(!profile.join("Default/Service Worker/CacheStorage").exists());
        assert!(fs::symlink_metadata(profile.join("GrShaderCache")).is_err());
        assert_eq!(fs::read_to_string(profile.join("Default/Local Storage/data")).unwrap(), "keep");
        scratch.outside_untouched();
    }
}
