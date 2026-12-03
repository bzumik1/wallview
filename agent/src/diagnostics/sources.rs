use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::command;
use crate::esphome::logs;
use crate::incidents::open_regular;

pub const BOOTS: usize = 20;
pub const INCIDENTS: usize = 30;
pub const HEALTH_LINES: usize = 50;
pub const NETWORK_LINES: usize = 30;
pub const LOG_LINES: usize = 600;
pub const CRASH_RECORDS: usize = 5;
const TAIL_BYTES: u64 = 64 * 1024;
const LOG_BYTES: u64 = 192 * 1024;
const SMALL_FILE: u64 = 4096;
const BACKTRACE_FRAMES: usize = 12;
const COMMAND_LIMIT: Duration = Duration::from_secs(3);
const SECTOR: u64 = 512;
const MISC_SECTORS: [(&str, u64, &str); 3] = [("tries", 2046, "WALLVIEW-TRIES="), ("health", 2045, "WALLVIEW-HEALTH="), ("proven", 2044, "WALLVIEW-PROVEN=")];
const HEALTH_KEYS: [&str; 19] = [
    "tick",
    "fast_since",
    "slow_since",
    "bad_since",
    "ok_since",
    "healthy_since",
    "valid_since",
    "rx_since",
    "last_network_action",
    "last_restart",
    "last_reset",
    "rebooting",
    "hung_count",
    "hung_at",
    "drm_count",
    "drm_kill",
    "config_changed",
    "display_seen",
    "proven",
];
const HEALTH_FLAGS: [(&str, &str); 3] = [("health_off", "health-off"), ("health_off_persistent", "health-off-persistent"), ("no_reboot", "no-reboot")];
const LAST_BOOT_KEYS: [&str; 9] = ["boot", "seq", "prev", "reason", "by", "ending", "detail", "alive_utc", "alive_up"];
const PANIC_PATTERNS: [&str; 7] = ["Kernel panic - not syncing", "Internal error: ", "Unable to handle kernel ", "Watchdog detected hard LOCKUP", "BUG: ", "Oops", "kernel BUG at "];

pub fn path(root: &Path, absolute: &str) -> PathBuf {
    root.join(absolute.trim_start_matches('/'))
}

pub fn read_small(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    open_regular(path).ok()?.take(SMALL_FILE).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).trim().to_string())
}

fn number(path: &Path) -> Option<u64> {
    read_small(path)?.parse().ok()
}

pub fn tail_lines(path: &Path, max_bytes: u64, max_lines: usize) -> Option<Vec<String>> {
    let mut file = open_regular(path).ok()?;
    let length = file.metadata().ok()?.len();
    let start = length.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).ok()?;
    if start > 0 {
        let skip = bytes.iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |position| position + 1);
        bytes.drain(..skip);
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<String> = text.lines().filter(|line| !line.trim().is_empty()).map(str::to_string).collect();
    Some(lines[lines.len().saturating_sub(max_lines)..].to_vec())
}

fn key_values(text: &str, keys: &[&str]) -> Map<String, Value> {
    let mut map = Map::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('=') {
            if keys.contains(&key.trim()) {
                map.insert(key.trim().to_string(), Value::String(value.trim().to_string()));
            }
        }
    }
    map
}

fn meminfo(root: &Path) -> Value {
    let text = read_small(&path(root, "/proc/meminfo")).unwrap_or_default();
    let field = |name: &str| text.lines().find_map(|line| line.strip_prefix(name)?.split_whitespace().next()?.parse::<u64>().ok()).map(|kib| kib / 1024);
    json!({ "total_mib": field("MemTotal:"), "available_mib": field("MemAvailable:") })
}

pub fn vmstat_value(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' ')?.trim().parse().ok())
}

pub fn slot(cmdline: &str) -> Option<String> {
    cmdline.split_whitespace().find_map(|word| word.strip_prefix("wallview.slot=")).map(|slot| slot.chars().filter(char::is_ascii_lowercase).collect())
}

pub fn os_version(os_release: &str) -> Option<String> {
    os_release.lines().find_map(|line| line.strip_prefix("VERSION_ID=")).map(|value| value.chars().filter(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')).collect())
}

fn read_rootfs(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(SMALL_FILE).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn versions(root: &Path) -> Value {
    json!({
        "agent": env!("CARGO_PKG_VERSION"),
        "os": read_rootfs(&path(root, "/etc/os-release")).as_deref().and_then(os_version),
        "kernel": read_small(&path(root, "/proc/sys/kernel/osrelease")),
        "slot": read_small(&path(root, "/proc/cmdline")).as_deref().and_then(slot),
    })
}

pub fn system(root: &Path) -> Value {
    let vmstat = read_small_large(&path(root, "/proc/vmstat"));
    let megahertz = |file: &str| number(&path(root, file)).map(|khz| khz / 1000);
    json!({
        "uptime": read_small(&path(root, "/proc/uptime")).and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok()),
        "memory": meminfo(root),
        "oom_kill": vmstat.as_deref().and_then(|text| vmstat_value(text, "oom_kill")),
        "kernel_taint": number(&path(root, "/proc/sys/kernel/tainted")),
        "load": read_small(&path(root, "/proc/loadavg")).map(|text| text.split_whitespace().take(3).collect::<Vec<_>>().join(" ")),
        "cpu_frequency_mhz": megahertz("/sys/devices/system/cpu/cpufreq/policy0/scaling_cur_freq"),
        "cpu_frequency_limit_mhz": megahertz("/sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq"),
        "cpu_frequency_maximum_mhz": megahertz("/sys/devices/system/cpu/cpufreq/policy0/cpuinfo_max_freq"),
    })
}

fn read_small_large(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    open_regular(path).ok()?.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn last_boot(root: &Path) -> Value {
    match read_small(&path(root, "/run/wallview/last-boot")) {
        Some(text) => Value::Object(key_values(&text, &LAST_BOOT_KEYS)),
        None => Value::Null,
    }
}

fn spool_line(text: &str) -> String {
    text.lines().filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn waiting_incidents(root: &Path) -> Value {
    let directory = path(root, "/run/wallview/events");
    let mut entries: Vec<(String, String)> = fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            (!name.starts_with('.')).then_some(name)
        })
        .filter_map(|name| read_small(&directory.join(&name)).map(|text| (name, text)))
        .collect();
    entries.sort();
    let lines: Vec<Value> = entries.iter().rev().take(INCIDENTS).rev().map(|(name, text)| Value::String(format!("{} id={name}", spool_line(text)))).collect();
    Value::Array(lines)
}

pub fn spool_dropped(root: &Path) -> Option<u64> {
    number(&path(root, "/run/wallview/events/.dropped"))
}

pub fn supervisor_state(root: &Path) -> Value {
    let directory = path(root, "/run/wallview/health");
    let mut state = Map::new();
    for key in HEALTH_KEYS {
        if let Some(value) = read_small(&directory.join(key)).filter(|value| !value.is_empty() && value.len() <= 20 && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')) {
            state.insert(key.to_string(), Value::String(value));
        }
    }
    let mut flags = Map::new();
    for (name, file) in HEALTH_FLAGS {
        flags.insert(name.to_string(), Value::Bool(path(root, "/run/wallview").join(file).exists()));
    }
    json!({ "state": state, "flags": flags })
}

pub fn wifi_signal(_root: &Path) -> Value {
    let signal = command::output("iw", &["dev", "wlan0", "link"], COMMAND_LIMIT).and_then(|text| {
        text.lines().find_map(|line| line.trim_start().strip_prefix("signal:")?.split_whitespace().next()?.parse::<f64>().ok())
    });
    json!(signal)
}

pub fn wifi(root: &Path) -> Value {
    let interface = path(root, "/sys/class/net/wlan0");
    json!({
        "present": interface.exists(),
        "operstate": read_small(&interface.join("operstate")),
        "carrier_changes": number(&interface.join("carrier_changes")),
        "carrier_up_count": number(&interface.join("carrier_up_count")),
        "carrier_down_count": number(&interface.join("carrier_down_count")),
    })
}

pub fn ext4(root: &Path) -> Value {
    let directory = path(root, "/sys/fs/ext4");
    let mut devices: Vec<Value> = fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().join("errors_count").exists())
        .map(|entry| {
            let device = entry.path();
            json!({
                "device": entry.file_name().to_string_lossy(),
                "errors_count": number(&device.join("errors_count")),
                "first_error_time": number(&device.join("first_error_time")),
                "last_error_time": number(&device.join("last_error_time")),
            })
        })
        .collect();
    devices.sort_by_key(|device| device["device"].as_str().unwrap_or_default().to_string());
    Value::Array(devices)
}

pub fn emmc(root: &Path) -> Value {
    let directory = path(root, "/sys/block");
    let mut devices: Vec<Value> = fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().as_bytes().starts_with(b"mmcblk"))
        .filter(|entry| entry.path().join("device/life_time").exists())
        .map(|entry| {
            let device = entry.path().join("device");
            json!({
                "device": entry.file_name().to_string_lossy(),
                "life_time": read_small(&device.join("life_time")),
                "pre_eol_info": read_small(&device.join("pre_eol_info")),
            })
        })
        .collect();
    devices.sort_by_key(|device| device["device"].as_str().unwrap_or_default().to_string());
    Value::Array(devices)
}

pub fn storage_flags(root: &Path) -> Value {
    json!({
        "storage_ready": path(root, "/run/wallview/storage-ready").exists(),
        "storage_failed": path(root, "/run/wallview/storage-failed").exists(),
    })
}

pub fn log_tail(root: &Path) -> Value {
    let current = tail_lines(&path(root, "/run/wallview/log/messages"), LOG_BYTES, LOG_LINES).unwrap_or_default();
    let mut lines = Vec::new();
    if current.len() < LOG_LINES {
        let older = tail_lines(&path(root, "/run/wallview/log/messages.0"), LOG_BYTES, LOG_LINES - current.len()).unwrap_or_default();
        lines.extend(older);
    }
    lines.extend(current);
    Value::Array(lines.iter().filter_map(|line| logs::without_host(line)).map(Value::String).collect())
}

pub fn statvfs(target: &Path) -> Option<Value> {
    let path = std::ffi::CString::new(target.as_os_str().as_bytes()).ok()?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stats) } != 0 {
        return None;
    }
    let block = stats.f_frsize as u64;
    Some(json!({
        "size_kib": stats.f_blocks as u64 * block / 1024,
        "free_kib": stats.f_bfree as u64 * block / 1024,
        "available_kib": stats.f_bavail as u64 * block / 1024,
        "read_only": stats.f_flag & libc::ST_RDONLY != 0,
    }))
}

pub fn data_state(root: &Path) -> Value {
    let data = path(root, "/data");
    let mut state = statvfs(&data).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut state {
        map.insert("log_off".into(), Value::Bool(data.join("wallview/log-off").exists()));
        map.insert("storage_reset".into(), Value::Bool(data.join("wallview/storage-reset").exists()));
    }
    state
}

pub fn incident_copies(root: &Path) -> Value {
    let directory = path(root, "/data/wallview/log/incidents");
    let files = fs::read_dir(&directory).map(|entries| entries.flatten().filter(|entry| !entry.file_name().as_bytes().starts_with(b".")).count()).ok();
    json!({ "files": files, "dropped": number(&path(root, "/data/wallview/log/incidents-dropped")) })
}

pub fn counters(root: &Path) -> Value {
    json!({
        "fault_restarts": number(&path(root, "/data/wallview/log/fault-restarts")),
        "power_cuts": number(&path(root, "/data/wallview/log/power-cuts")),
    })
}

fn tail_value(file: &Path, lines: usize) -> Value {
    match tail_lines(file, TAIL_BYTES, lines) {
        Some(lines) => Value::Array(lines.into_iter().map(Value::String).collect()),
        None => Value::Null,
    }
}

pub fn boots(root: &Path) -> Value {
    tail_value(&path(root, "/data/wallview/log/boots"), BOOTS)
}

pub fn delivered(root: &Path) -> Value {
    tail_value(&path(root, "/data/wallview/log/delivered"), INCIDENTS)
}

pub fn health_log(root: &Path) -> Value {
    match tail_value(&path(root, "/data/wallview/health.log"), HEALTH_LINES) {
        Value::Null => tail_value(&path(root, "/run/wallview/health.log"), HEALTH_LINES),
        lines => lines,
    }
}

pub fn network_log(root: &Path) -> Value {
    tail_value(&path(root, "/data/wallview/network.log"), NETWORK_LINES)
}

fn dump_prefix() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"^<[0-9]+>\[ *[0-9.]+\] ").unwrap())
}

fn address_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"(0x)?[0-9a-fA-F]{8,}").unwrap())
}

pub fn without_addresses(text: &str) -> String {
    let removed = address_pattern().replace_all(text, "");
    removed.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn crash_summary(text: &str) -> Value {
    let header = text.lines().next().filter(|line| !dump_prefix().is_match(line)).map(without_addresses);
    let lines: Vec<&str> = text.lines().filter_map(|line| dump_prefix().find(line).map(|prefix| &line[prefix.end()..])).collect();
    let panic = lines.iter().find(|line| PANIC_PATTERNS.iter().any(|pattern| line.contains(pattern))).map(|line| without_addresses(line));
    let backtrace: Vec<Value> = lines
        .iter()
        .position(|line| line.trim() == "Call trace:")
        .map(|start| lines[start + 1..].iter().take_while(|line| line.starts_with(' ')).take(BACKTRACE_FRAMES).map(|line| Value::String(without_addresses(line))).collect())
        .unwrap_or_default();
    json!({ "header": header, "panic": panic, "backtrace": backtrace })
}

pub fn crash_records(root: &Path) -> Value {
    let directory = path(root, "/data/wallview/pstore");
    let mut records: Vec<(u64, PathBuf)> = fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.file_name().to_str()?.parse::<u64>().ok()?, entry.path())))
        .collect();
    records.sort_by_key(|record| record.0);
    let newest = records.len().saturating_sub(CRASH_RECORDS);
    let mut summaries = Vec::new();
    for (number, record) in records.into_iter().skip(newest) {
        let saved_by = read_small(&record.join("saved-by-boot-id")).map(|id| id.chars().take(8).collect::<String>());
        let mut dumps: Vec<PathBuf> = fs::read_dir(&record)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|file| file.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("dmesg-") && name.ends_with(".gz")))
            .filter(|file| fs::symlink_metadata(file).is_ok_and(|metadata| metadata.is_file()))
            .collect();
        dumps.sort();
        for dump in dumps {
            let Some(file) = dump.to_str() else {
                continue;
            };
            let mut summary = match command::output("gzip", &["-dc", file], COMMAND_LIMIT) {
                Some(text) => crash_summary(&text),
                None => json!({ "unavailable": "cannot decompress" }),
            };
            if let Value::Object(map) = &mut summary {
                map.insert("record".into(), Value::String(format!("{number}/{}", dump.file_name().unwrap_or_default().to_string_lossy())));
                map.insert("saved_by_boot".into(), saved_by.clone().map_or(Value::Null, Value::String));
            }
            summaries.push(summary);
        }
    }
    Value::Array(summaries)
}

fn find_misc(root: &Path) -> Option<PathBuf> {
    for entry in fs::read_dir(path(root, "/sys/class/block")).ok()?.flatten() {
        let text = read_small(&entry.path().join("uevent")).unwrap_or_default();
        if text.lines().any(|line| line == "PARTNAME=misc") {
            let name = text.lines().find_map(|line| line.strip_prefix("DEVNAME="))?;
            if name.is_empty() || name.contains('/') || name.contains("..") {
                return None;
            }
            return Some(path(root, "/dev").join(name));
        }
    }
    None
}

pub fn sector_value(sector: &[u8], prefix: &str) -> Option<String> {
    let text: String = String::from_utf8_lossy(sector).chars().filter(|character| *character != '\0').collect();
    let value: String = text.strip_prefix(prefix)?.chars().take_while(|character| character.is_ascii_alphanumeric()).collect();
    (!value.is_empty()).then_some(value)
}

pub fn misc(root: &Path) -> Value {
    let Some(device) = find_misc(root) else {
        return Value::Null;
    };
    let Ok(mut file) = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&device) else {
        return Value::Null;
    };
    let mut values = Map::new();
    for (name, sector, prefix) in MISC_SECTORS {
        let mut buffer = vec![0u8; SECTOR as usize];
        let read = file.seek(SeekFrom::Start(sector * SECTOR)).and_then(|_| file.read_exact(&mut buffer));
        let value = read.ok().and_then(|_| sector_value(&buffer, prefix));
        values.insert(name.to_string(), value.map_or(Value::Null, Value::String));
    }
    Value::Object(values)
}
