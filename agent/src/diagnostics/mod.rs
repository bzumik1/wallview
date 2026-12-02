mod sources;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender as ChannelSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::clock;
use crate::esphome::logs::LiveLogs;
use crate::incidents::Incidents;
use crate::redact;

pub const LIMIT: usize = 60 * 1024;
const TARGET: usize = LIMIT - 1024;
const CACHE_FOR: Duration = Duration::from_secs(30);
const ANSWER_LIMIT: Duration = Duration::from_secs(9);
const COLLECT_LIMIT: Duration = Duration::from_secs(6);
const MAX_PENDING: usize = 4;
const SAMPLE_INTERVAL: Duration = Duration::from_secs(10);
const STRING_LIMIT: usize = 1024;
const DATA_SECTIONS: [&[&str]; 9] = [
    &["boots"],
    &["incidents", "delivered"],
    &["incidents", "data_copies"],
    &["restart", "counters"],
    &["crash_records"],
    &["supervisor", "log"],
    &["network", "log"],
    &["storage", "data"],
    &["storage", "data_log"],
];
const MISC_SECTIONS: [&[&str]; 1] = [&["misc"]];
const LINK_SECTIONS: [&[&str]; 1] = [&["network", "wifi", "signal_dbm"]];
const TRIM_ORDER: [&[&str]; 7] = [&["log"], &["network", "log"], &["supervisor", "log"], &["crash_records"], &["incidents", "delivered"], &["boots"], &["incidents", "waiting"]];
const DROP_ORDER: [&str; 12] = ["log", "network", "supervisor", "crash_records", "time", "misc", "storage", "boots", "incidents", "restart", "system", "versions"];

type Section = (&'static [&'static str], Value);
type SectionSender = ChannelSender<Section>;
type Reader = fn(&Path) -> Value;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Thermal {
    since: Option<f64>,
    current: Option<f64>,
    maximum: Option<f64>,
    maximum_at: Option<f64>,
    throttled: f64,
    last_sample: Option<f64>,
}

impl Thermal {
    fn sample(&mut self, up: f64, temperature: Option<f64>, throttled: bool) {
        if let (Some(last), true) = (self.last_sample, throttled) {
            self.throttled += (up - last).max(0.0);
        }
        self.since.get_or_insert(up);
        self.last_sample = Some(up);
        self.current = temperature;
        if let Some(value) = temperature {
            if self.maximum.is_none_or(|maximum| value > maximum) {
                self.maximum = Some(value);
                self.maximum_at = Some(up);
            }
        }
    }

    fn value(&self) -> Value {
        json!({
            "current_c": self.current,
            "maximum_c": self.maximum,
            "maximum_at_uptime": self.maximum_at.map(|up| up.round()),
            "throttled_s": self.throttled.round(),
            "sampled_since_uptime": self.since.map(|up| up.round()),
        })
    }
}

fn throttled(root: &Path) -> bool {
    std::fs::read_dir(sources::path(root, "/sys/class/thermal"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("cooling_device"))
        .filter(|entry| sources::read_small(&entry.path().join("type")).is_some_and(|kind| kind.contains("cpufreq") || kind.starts_with("cpu")))
        .any(|entry| sources::read_small(&entry.path().join("cur_state")).and_then(|state| state.parse::<u64>().ok()).is_some_and(|state| state > 0))
}

fn temperature(root: &Path) -> Option<f64> {
    Some(sources::read_small(&sources::path(root, "/sys/class/thermal/thermal_zone0/temp"))?.parse::<f64>().ok()? / 1000.0)
}

#[derive(Default)]
struct State {
    cached: Option<(Instant, Arc<Vec<u8>>)>,
    building: bool,
    pending: usize,
}

struct Shared {
    state: Mutex<State>,
    built: Condvar,
    thermal: Mutex<Thermal>,
    data_busy: Arc<AtomicBool>,
    misc_busy: Arc<AtomicBool>,
    link_busy: Arc<AtomicBool>,
    data_reader: fn(&Path, &SectionSender),
    root: PathBuf,
    incidents: Incidents,
    logs: LiveLogs,
    need_dictionary: bool,
    cache_for: Duration,
    collect_limit: Duration,
}

#[derive(Clone)]
pub struct Diagnostics {
    shared: Arc<Shared>,
}

pub struct Pending {
    diagnostics: Diagnostics,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.diagnostics.lock().pending -= 1;
    }
}

fn set(report: &mut Value, path: &[&str], value: Value) {
    let mut node = report;
    for key in &path[..path.len() - 1] {
        if !node.get(*key).is_some_and(Value::is_object) {
            node[*key] = Value::Object(Map::new());
        }
        node = &mut node[*key];
    }
    node[path[path.len() - 1]] = value;
}

fn get_mut<'a>(report: &'a mut Value, path: &[&str]) -> Option<&'a mut Value> {
    path.iter().try_fold(report, |node, key| node.get_mut(*key))
}

fn size(value: &Value) -> usize {
    serde_json::to_vec(value).map(|bytes| bytes.len()).unwrap_or(usize::MAX)
}

pub fn redact_strings(value: &mut Value) {
    match value {
        Value::String(text) => *text = redact::outgoing(text, STRING_LIMIT),
        Value::Array(items) => items.iter_mut().for_each(redact_strings),
        Value::Object(map) => {
            *map = std::mem::take(map)
                .into_iter()
                .map(|(key, mut item)| {
                    redact_strings(&mut item);
                    (redact::outgoing(&key, STRING_LIMIT), item)
                })
                .collect();
        }
        _ => {}
    }
}

pub fn trim(report: &mut Value, target: usize) -> Vec<String> {
    let mut truncated = Vec::new();
    for path in TRIM_ORDER {
        let total = size(report);
        if total <= target {
            return truncated;
        }
        let Some(Value::Array(items)) = get_mut(report, path) else {
            continue;
        };
        let excess = total - target;
        let mut removed = 0;
        let mut count = 0;
        while count < items.len() && removed < excess {
            removed += size(&items[count]) + 1;
            count += 1;
        }
        if count > 0 {
            items.drain(..count);
            truncated.push(path.join("."));
        }
    }
    for section in DROP_ORDER {
        if size(report) <= target {
            break;
        }
        if let Some(map) = report.as_object_mut() {
            if map.remove(section).is_some() {
                truncated.push(section.to_string());
            }
        }
    }
    truncated
}

fn spawn_group(busy: &Arc<AtomicBool>, root: &Path, work: fn(&Path, &SectionSender)) -> Option<Receiver<Section>> {
    if busy.swap(true, Ordering::SeqCst) {
        return None;
    }
    let (sender, receiver) = mpsc::channel();
    let busy = busy.clone();
    let root = root.to_path_buf();
    thread::spawn(move || {
        work(&root, &sender);
        busy.store(false, Ordering::SeqCst);
    });
    Some(receiver)
}

fn data_group(root: &Path, sender: &SectionSender) {
    let sections: [(&'static [&'static str], Reader); 9] = [
        (DATA_SECTIONS[0], sources::boots),
        (DATA_SECTIONS[1], sources::delivered),
        (DATA_SECTIONS[2], sources::incident_copies),
        (DATA_SECTIONS[3], sources::counters),
        (DATA_SECTIONS[7], sources::data_state),
        (DATA_SECTIONS[5], sources::health_log),
        (DATA_SECTIONS[6], sources::network_log),
        (DATA_SECTIONS[8], data_log_size),
        (DATA_SECTIONS[4], sources::crash_records),
    ];
    for (path, read) in sections {
        if sender.send((path, read(root))).is_err() {
            return;
        }
    }
}

fn data_log_size(root: &Path) -> Value {
    let directory = sources::path(root, "/data/wallview/log");
    let files: Vec<Value> = std::fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| Some(json!({ "name": entry.file_name().to_str()?.to_string(), "bytes": entry.metadata().ok()?.len() })))
        .collect();
    let mut files = files;
    files.sort_by_key(|file| file["name"].as_str().unwrap_or_default().to_string());
    Value::Array(files)
}

fn misc_group(root: &Path, sender: &SectionSender) {
    let _ = sender.send((MISC_SECTIONS[0], sources::misc(root)));
}

fn link_group(root: &Path, sender: &SectionSender) {
    let _ = sender.send((LINK_SECTIONS[0], sources::wifi_signal(root)));
}

fn collect(report: &mut Value, receiver: Option<Receiver<Section>>, expected: &[&'static [&'static str]], deadline: Instant, unavailable: &mut Map<String, Value>) {
    let mut missing: Vec<&'static [&'static str]> = expected.to_vec();
    let reason = if receiver.is_some() { "no answer in time" } else { "an earlier read has not returned" };
    if let Some(receiver) = receiver {
        while !missing.is_empty() {
            let Ok((path, value)) = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
                break;
            };
            missing.retain(|expected| *expected != path);
            set(report, path, value);
        }
    }
    for path in missing {
        set(report, path, json!({ "unavailable": reason }));
        unavailable.insert(path.join("."), Value::String(reason.to_string()));
    }
}

impl Diagnostics {
    pub fn new(incidents: Incidents, logs: LiveLogs) -> Self {
        Diagnostics::with_root(PathBuf::from("/"), incidents, logs, true, CACHE_FOR, COLLECT_LIMIT, data_group)
    }

    fn with_root(root: PathBuf, incidents: Incidents, logs: LiveLogs, need_dictionary: bool, cache_for: Duration, collect_limit: Duration, data_reader: fn(&Path, &SectionSender)) -> Self {
        Diagnostics {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                built: Condvar::new(),
                thermal: Mutex::new(Thermal::default()),
                data_busy: Arc::new(AtomicBool::new(false)),
                misc_busy: Arc::new(AtomicBool::new(false)),
                link_busy: Arc::new(AtomicBool::new(false)),
                data_reader,
                root,
                incidents,
                logs,
                need_dictionary,
                cache_for,
                collect_limit,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn start(&self) {
        let diagnostics = self.clone();
        thread::spawn(move || loop {
            diagnostics.sample();
            thread::sleep(SAMPLE_INTERVAL);
        });
    }

    fn sample(&self) {
        let root = &self.shared.root;
        let (value, throttling) = (temperature(root), throttled(root));
        self.shared.thermal.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).sample(clock::uptime(), value, throttling);
    }

    pub fn reserve(&self) -> Option<Pending> {
        let mut state = self.lock();
        if state.pending >= MAX_PENDING {
            return None;
        }
        state.pending += 1;
        Some(Pending { diagnostics: self.clone() })
    }

    pub fn answer(&self) -> Result<Arc<Vec<u8>>, String> {
        let deadline = Instant::now() + ANSWER_LIMIT;
        let mut state = self.lock();
        loop {
            if let Some((built, bytes)) = &state.cached {
                if built.elapsed() < self.shared.cache_for {
                    return Ok(bytes.clone());
                }
            }
            if !state.building {
                state.building = true;
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("the diagnostics are still being collected".into());
            }
            state = self.shared.built.wait_timeout(state, remaining).map(|(guard, _)| guard).unwrap_or_else(|poisoned| poisoned.into_inner().0);
        }
        drop(state);
        let result = self.build(deadline).map(Arc::new);
        let mut state = self.lock();
        state.building = false;
        if let Ok(bytes) = &result {
            state.cached = Some((Instant::now(), bytes.clone()));
        }
        drop(state);
        self.shared.built.notify_all();
        result
    }

    fn build(&self, deadline: Instant) -> Result<Vec<u8>, String> {
        while self.shared.need_dictionary && !redact::installed() {
            if Instant::now() >= deadline {
                return Err("redaction is not ready yet".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
        let shared = &self.shared;
        let root = &shared.root;
        let collect_deadline = (Instant::now() + shared.collect_limit).min(deadline);
        let data = spawn_group(&shared.data_busy, root, shared.data_reader);
        let misc = spawn_group(&shared.misc_busy, root, misc_group);
        let link = spawn_group(&shared.link_busy, root, link_group);
        let mut report = self.fast_sections();
        let mut unavailable = Map::new();
        collect(&mut report, data, &DATA_SECTIONS, collect_deadline, &mut unavailable);
        collect(&mut report, misc, &MISC_SECTIONS, collect_deadline, &mut unavailable);
        collect(&mut report, link, &LINK_SECTIONS, collect_deadline, &mut unavailable);
        report["unavailable"] = Value::Object(unavailable);
        redact_strings(&mut report);
        let truncated = trim(&mut report, TARGET);
        report["truncated"] = json!(truncated);
        serde_json::to_vec(&report).map_err(|error| error.to_string())
    }

    fn fast_sections(&self) -> Value {
        let shared = &self.shared;
        let root = &shared.root;
        let (source, real) = clock::current();
        let statistics = shared.incidents.statistics();
        let sensors = shared.incidents.sensors();
        let thermal = *shared.thermal.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut system = sources::system(root);
        system["temperature"] = thermal.value();
        json!({
            "format": 1,
            "generated": {
                "uptime": clock::uptime().round(),
                "utc": real.map(clock::format),
                "time": source.label(),
                "boot": clock::boot_id(),
                "boot_seq": sources::read_small(&sources::path(root, "/run/wallview/log-state/seq")),
            },
            "versions": sources::versions(root),
            "system": system,
            "restart": {
                "last_boot": sources::last_boot(root),
                "sensors": {
                    "reason": sensors.restart_reason,
                    "detail": sensors.restart_detail,
                    "time": sensors.restart_time,
                    "fault_restarts": sensors.fault_restarts,
                    "power_cuts": sensors.power_cuts,
                    "last_incident_detail": sensors.incident_detail,
                    "last_incident": sensors.incident_time,
                },
            },
            "incidents": {
                "waiting": sources::waiting_incidents(root),
                "queued_in_agent": statistics.queued,
                "dropped": {
                    "spool": sources::spool_dropped(root),
                    "agent_queue": statistics.dropped,
                    "live_log": shared.logs.dropped(),
                },
            },
            "supervisor": sources::supervisor_state(root),
            "network": { "wifi": sources::wifi(root) },
            "storage": {
                "flags": sources::storage_flags(root),
                "ext4": sources::ext4(root),
                "emmc": sources::emmc(root),
            },
            "time": { "source": source.label(), "steps": statistics.time_steps },
            "log": sources::log_tail(root),
        })
    }
}

#[cfg(test)]
mod tests;
