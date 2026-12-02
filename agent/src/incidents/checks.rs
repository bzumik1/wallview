use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::spool::{self, Severity};

const KILLED: &str = "Out of memory: Killed process ";
const MAX_RECORDS: usize = 100_000;
const MAX_VICTIMS: usize = 5;
const RECORD_BUFFER: usize = 8192;

pub fn load_state(path: &Path) -> HashMap<String, String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once('=').map(|(key, value)| (key.trim().to_string(), value.trim().to_string())))
        .collect()
}

pub fn save_state(path: &Path, pairs: &[(&str, String)]) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        if !directory.is_dir() {
            fs::DirBuilder::new().mode(0o700).recursive(true).create(directory)?;
        }
    }
    let content: String = pairs.iter().map(|(key, value)| format!("{key}={value}\n")).collect();
    let temporary = path.with_extension("new");
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)?;
    file.write_all(content.as_bytes())?;
    drop(file);
    fs::rename(&temporary, path)
}

pub fn oom_kills(vmstat: &str) -> Option<u64> {
    vmstat.lines().find_map(|line| line.strip_prefix("oom_kill ")?.trim().parse().ok())
}

pub fn kmsg_record(record: &str) -> Option<(u64, &str)> {
    let (header, message) = record.split_once(';')?;
    let sequence = header.split(',').nth(1)?.parse().ok()?;
    Some((sequence, message.lines().next().unwrap_or("")))
}

pub fn victim(message: &str) -> Option<String> {
    let rest = message.strip_prefix(KILLED)?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let pid = &rest[..digits];
    let name = rest[digits..].strip_prefix(" (")?;
    let end = name.find(") total-vm:").or_else(|| name.rfind(')'))?;
    if pid.is_empty() || end == 0 {
        return None;
    }
    let name: String = name[..end].chars().take(16).filter(|character| !character.is_control()).collect();
    Some(format!("{name} ({pid})"))
}

fn read_victims(path: &Path, after: u64) -> (Vec<String>, u64) {
    let mut victims = Vec::new();
    let mut last = after;
    let Ok(mut file) = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) else {
        return (victims, last);
    };
    let mut buffer = vec![0u8; RECORD_BUFFER];
    for _ in 0..MAX_RECORDS {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => {
                let record = String::from_utf8_lossy(&buffer[..length]);
                if let Some((sequence, message)) = kmsg_record(&record) {
                    if sequence > after {
                        last = last.max(sequence);
                        victims.extend(victim(message));
                    }
                }
            }
            Err(error) if error.raw_os_error() == Some(libc::EPIPE) || error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (victims, last)
}

pub fn describe_kills(count: u64, victims: &[String]) -> String {
    if victims.is_empty() {
        return format!("the kernel killed {count} process(es) for lack of memory; its log line was not found");
    }
    let shown: Vec<&str> = victims.iter().rev().take(MAX_VICTIMS).rev().map(String::as_str).collect();
    let mut detail = format!("the kernel killed {} for lack of memory", shown.join(", "));
    if count > shown.len() as u64 {
        detail.push_str(&format!(", {count} kills in total"));
    }
    detail
}

pub struct OomCheck {
    vmstat: PathBuf,
    kmsg: PathBuf,
    state: PathBuf,
    spool: PathBuf,
    baseline: Option<(u64, u64)>,
    failing: bool,
}

impl OomCheck {
    pub fn new(vmstat: PathBuf, kmsg: PathBuf, state: PathBuf, spool: PathBuf) -> Self {
        OomCheck { vmstat, kmsg, state, spool, baseline: None, failing: false }
    }

    pub fn run(&mut self) {
        let Some(current) = fs::read_to_string(&self.vmstat).ok().as_deref().and_then(oom_kills) else {
            return;
        };
        let state = &self.state;
        let (count, sequence) = *self.baseline.get_or_insert_with(|| {
            let saved = load_state(state);
            let number = |key: &str| saved.get(key).and_then(|value| value.parse().ok()).unwrap_or(0);
            (number("oom_kill"), number("kmsg_seq"))
        });
        if current == count {
            return;
        }
        let mut next = (current, sequence);
        if current > count {
            let (victims, last) = read_victims(&self.kmsg, sequence);
            match spool::write(&self.spool, "out_of_memory", Severity::Warning, &describe_kills(current - count, &victims)) {
                Ok(name) => {
                    self.failing = false;
                    crate::log_notice!("out of memory: incident {name}");
                }
                Err(error) => {
                    if !std::mem::replace(&mut self.failing, true) {
                        crate::log_warning!("out of memory: cannot write the incident: {error}");
                    }
                    return;
                }
            }
            next.1 = last;
        }
        self.baseline = Some(next);
        if let Err(error) = save_state(&self.state, &[("oom_kill", next.0.to_string()), ("kmsg_seq", next.1.to_string())]) {
            crate::log_warning!("out of memory: cannot keep the baseline: {error}");
        }
    }
}

fn unescape_mount(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            if let Some(value) = field.get(index + 1..index + 4).and_then(|digits| u8::from_str_radix(digits, 8).ok()) {
                output.push(value);
                index += 4;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

pub fn ext4_device(mountinfo: &str, mount_point: &str) -> Option<String> {
    mountinfo
        .lines()
        .filter_map(|line| {
            let (mount, filesystem) = line.split_once(" - ")?;
            let point = unescape_mount(mount.split(' ').nth(4)?);
            let mut fields = filesystem.split(' ');
            let kind = fields.next()?;
            let source = unescape_mount(fields.next()?);
            (point == mount_point && kind == "ext4").then(|| source.rsplit('/').next().unwrap_or("").to_string())
        })
        .filter(|device| !device.is_empty())
        .last()
}

pub struct StorageCheck {
    mountinfo: PathBuf,
    ext4: PathBuf,
    mount_point: String,
    state: PathBuf,
    spool: PathBuf,
    baseline: Option<(String, u64)>,
    loaded: bool,
    failing: bool,
}

impl StorageCheck {
    pub fn new(mountinfo: PathBuf, ext4: PathBuf, mount_point: &str, state: PathBuf, spool: PathBuf) -> Self {
        StorageCheck { mountinfo, ext4, mount_point: mount_point.to_string(), state, spool, baseline: None, loaded: false, failing: false }
    }

    pub fn run(&mut self) {
        let Some(device) = fs::read_to_string(&self.mountinfo).ok().and_then(|text| ext4_device(&text, &self.mount_point)) else {
            return;
        };
        let Some(errors) = fs::read_to_string(self.ext4.join(&device).join("errors_count")).ok().and_then(|text| text.trim().parse::<u64>().ok()) else {
            return;
        };
        if !self.loaded {
            self.loaded = true;
            let saved = load_state(&self.state);
            if let (Some(saved_device), Some(saved_errors)) = (saved.get("device"), saved.get("errors_count").and_then(|value| value.parse().ok())) {
                self.baseline = Some((saved_device.clone(), saved_errors));
            }
        }
        match &self.baseline {
            Some((known, before)) if *known == device && errors > *before => {
                let detail = format!("the ext4 error count of {} rose from {before} to {errors}", self.mount_point);
                match spool::write(&self.spool, "storage_problem", Severity::Warning, &detail) {
                    Ok(name) => {
                        self.failing = false;
                        crate::log_notice!("storage problem: incident {name}");
                    }
                    Err(error) => {
                        if !std::mem::replace(&mut self.failing, true) {
                            crate::log_warning!("storage problem: cannot write the incident: {error}");
                        }
                        return;
                    }
                }
            }
            Some((known, before)) if *known == device && errors == *before => return,
            _ => {}
        }
        self.baseline = Some((device.clone(), errors));
        if let Err(error) = save_state(&self.state, &[("device", device), ("errors_count", errors.to_string())]) {
            crate::log_warning!("storage problem: cannot keep the baseline: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::incidents::temporary_directory;

    #[test]
    fn reads_the_oom_counter() {
        assert_eq!(oom_kills("pgfault 12\noom_kill 3\nfoo 1\n"), Some(3));
        assert_eq!(oom_kills("pgfault 12\n"), None);
    }

    #[test]
    fn finds_the_victim_only_in_an_anchored_kernel_line() {
        let record = "3,1234,5678901,-;Out of memory: Killed process 4321 (cog) total-vm:123kB, anon-rss:1kB, file-rss:0kB, shmem-rss:0kB, UID:0 pgtables:1kB oom_score_adj:0\n SUBSYSTEM=x\n";
        let (sequence, message) = kmsg_record(record).unwrap();
        assert_eq!(sequence, 1234);
        assert_eq!(victim(message).as_deref(), Some("cog (4321)"));
        assert_eq!(victim("Out of memory: Killed process 7 (a) b)").as_deref(), Some("a) b (7)"));
        assert_eq!(victim("wallview: Out of memory: Killed process 4321 (fake)"), None);
        assert_eq!(victim("Memory cgroup out of memory: Killed process 4321 (x)"), None);
        assert_eq!(victim("Out of memory: Killed process (x)"), None);
        assert_eq!(kmsg_record("garbage"), None);
    }

    #[test]
    fn describes_the_kills() {
        assert_eq!(describe_kills(1, &["cog (1)".into()]), "the kernel killed cog (1) for lack of memory");
        assert_eq!(describe_kills(3, &["a (1)".into(), "b (2)".into()]), "the kernel killed a (1), b (2) for lack of memory, 3 kills in total");
        assert!(describe_kills(2, &[]).contains("not found"));
    }

    #[test]
    fn an_oom_kill_raises_one_incident_and_survives_an_agent_restart() {
        let directory = temporary_directory("oom");
        let vmstat = directory.join("vmstat");
        let kmsg = directory.join("kmsg");
        let state = directory.join("agent").join("oom");
        let spool = directory.join("events");
        fs::write(&vmstat, "oom_kill 0\n").unwrap();
        fs::write(&kmsg, "").unwrap();
        let mut check = OomCheck::new(vmstat.clone(), kmsg.clone(), state.clone(), spool.clone());
        check.run();
        assert!(spool::list(&spool).is_empty());
        fs::write(&vmstat, "oom_kill 1\n").unwrap();
        fs::write(&kmsg, "3,77,1,-;Out of memory: Killed process 99 (hog) total-vm:1kB\n").unwrap();
        let mut restarted = OomCheck::new(vmstat.clone(), kmsg.clone(), state.clone(), spool.clone());
        restarted.run();
        let names = spool::list(&spool);
        assert_eq!(names.len(), 1);
        let event = spool::read(&spool, &names[0]).unwrap();
        assert_eq!(event.kind, "out_of_memory");
        assert!(event.detail.contains("hog (99)"), "{}", event.detail);
        restarted.run();
        OomCheck::new(vmstat, kmsg, state.clone(), spool.clone()).run();
        assert_eq!(spool::list(&spool).len(), 1);
        assert_eq!(load_state(&state).get("kmsg_seq").map(String::as_str), Some("77"));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn finds_the_ext4_device_of_data() {
        let mountinfo = "22 1 179:2 / / ro,relatime - ext4 /dev/root ro\n30 22 179:8 / /data rw,noatime - ext4 /dev/mmcblk0p8 rw\n31 22 0:5 / /run rw - tmpfs tmpfs rw\n";
        assert_eq!(ext4_device(mountinfo, "/data").as_deref(), Some("mmcblk0p8"));
        assert_eq!(ext4_device(mountinfo, "/run"), None);
        assert_eq!(ext4_device("40 22 179:9 / /my\\040data rw - ext4 /dev/mmcblk0p9 rw\n", "/my data").as_deref(), Some("mmcblk0p9"));
    }

    #[test]
    fn a_growing_error_count_raises_an_incident() {
        let directory = temporary_directory("storage");
        let mountinfo = directory.join("mountinfo");
        let ext4 = directory.join("ext4");
        let state = directory.join("agent").join("storage");
        let spool = directory.join("events");
        fs::write(&mountinfo, "30 22 179:8 / /data rw - ext4 /dev/mmcblk0p8 rw\n").unwrap();
        fs::create_dir_all(ext4.join("mmcblk0p8")).unwrap();
        fs::write(ext4.join("mmcblk0p8/errors_count"), "2\n").unwrap();
        StorageCheck::new(mountinfo.clone(), ext4.clone(), "/data", state.clone(), spool.clone()).run();
        assert!(spool::list(&spool).is_empty());
        fs::write(ext4.join("mmcblk0p8/errors_count"), "3\n").unwrap();
        let mut check = StorageCheck::new(mountinfo, ext4, "/data", state, spool.clone());
        check.run();
        check.run();
        let names = spool::list(&spool);
        assert_eq!(names.len(), 1);
        let event = spool::read(&spool, &names[0]).unwrap();
        assert_eq!((event.kind.as_str(), event.detail.as_str()), ("storage_problem", "the ext4 error count of /data rose from 2 to 3"));
        let _ = fs::remove_dir_all(&directory);
    }
}
