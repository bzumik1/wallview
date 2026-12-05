use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::sys;

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const GROUP: &str = "wallview-browser";

#[derive(Clone)]
pub enum Freezer {
    Cgroup(PathBuf),
    Signals,
}

impl Freezer {
    pub fn setup() -> (Self, Option<String>) {
        match cgroup() {
            Ok(group) => (Self::Cgroup(group), None),
            Err(error) => (Self::Signals, Some(format!("no cgroup v2 freezer ({error}), freezing with SIGSTOP"))),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Cgroup(_) => "cgroup",
            Self::Signals => "signals",
        }
    }

    pub fn procs(&self) -> Option<File> {
        match self {
            Self::Cgroup(group) => OpenOptions::new().write(true).custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW).open(group.join("cgroup.procs")).ok(),
            Self::Signals => None,
        }
    }

    pub fn freeze(&self, init: libc::pid_t) {
        match self {
            Self::Cgroup(group) => {
                let _ = fs::write(group.join("cgroup.freeze"), "1");
            }
            Self::Signals => {
                for pid in descendants(init, &process_parents()) {
                    unsafe { libc::kill(pid, libc::SIGSTOP) };
                }
            }
        }
    }

    pub fn frozen(&self, init: libc::pid_t) -> bool {
        match self {
            Self::Cgroup(group) => fs::read_to_string(group.join("cgroup.events")).is_ok_and(|events| events.lines().any(|line| line == "frozen 1")),
            Self::Signals => {
                let running: Vec<libc::pid_t> = descendants(init, &process_parents()).into_iter().filter(|pid| !stopped(*pid)).collect();
                for pid in &running {
                    unsafe { libc::kill(*pid, libc::SIGSTOP) };
                }
                running.is_empty()
            }
        }
    }

    pub fn thaw(&self, init: Option<libc::pid_t>) {
        match self {
            Self::Cgroup(group) => {
                let _ = fs::write(group.join("cgroup.freeze"), "0");
            }
            Self::Signals => {
                if let Some(init) = init {
                    for pid in descendants(init, &process_parents()) {
                        unsafe { libc::kill(pid, libc::SIGCONT) };
                    }
                }
            }
        }
    }
}

fn cgroup() -> io::Result<PathBuf> {
    let root = match cgroup2_mount()? {
        Some(root) => root,
        None => {
            let target = sys::path(Path::new(CGROUP_ROOT))?;
            let kind = sys::path(Path::new("cgroup2"))?;
            sys::check(unsafe { libc::mount(kind.as_ptr(), target.as_ptr(), kind.as_ptr(), libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC, std::ptr::null()) })?;
            PathBuf::from(CGROUP_ROOT)
        }
    };
    let group = root.join(GROUP);
    match fs::create_dir(&group) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if !fs::symlink_metadata(&group)?.is_dir() {
        return Err(io::Error::other(format!("{} is not a directory", group.display())));
    }
    fs::write(group.join("cgroup.freeze"), "0")?;
    Ok(group)
}

fn cgroup2_mount() -> io::Result<Option<PathBuf>> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo")?;
    Ok(mountinfo.lines().find_map(|line| {
        let (before, after) = line.split_once(" - ")?;
        if after.split(' ').next() != Some("cgroup2") {
            return None;
        }
        before.split(' ').nth(4).map(PathBuf::from)
    }))
}

fn stopped(pid: libc::pid_t) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().next()).is_some_and(|state| state == "T" || state == "t" || state == "Z" || state == "X"))
}

pub fn process_parents() -> HashMap<libc::pid_t, libc::pid_t> {
    let mut parents = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else { return parents };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<libc::pid_t>().ok()) else { continue };
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let parent = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1)).and_then(|field| field.parse().ok());
        if let Some(parent) = parent {
            parents.insert(pid, parent);
        }
    }
    parents
}

pub fn descendants(init: libc::pid_t, parents: &HashMap<libc::pid_t, libc::pid_t>) -> Vec<libc::pid_t> {
    let below = |mut pid: libc::pid_t| {
        for _ in 0..64 {
            match parents.get(&pid) {
                Some(&parent) if parent == init => return true,
                Some(&parent) if parent > 1 => pid = parent,
                _ => return false,
            }
        }
        false
    };
    let mut pids: Vec<libc::pid_t> = parents.keys().copied().filter(|pid| below(*pid)).collect();
    pids.sort_unstable();
    pids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descendants_stop_at_the_init() {
        let parents = HashMap::from([(10, 1), (11, 10), (12, 11), (13, 12), (20, 1), (21, 20)]);
        assert_eq!(descendants(10, &parents), vec![11, 12, 13]);
        assert_eq!(descendants(11, &parents), vec![12, 13]);
        assert!(descendants(30, &parents).is_empty());
    }
}
