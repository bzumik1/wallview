mod checks;
mod merge;
mod replay;
mod restart;
mod spool;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::clock;
use crate::redact;

use checks::{OomCheck, StorageCheck};
use merge::{Incident, Merger, Occurrence};
use restart::LastBoot;
use spool::{Event, Severity};

pub const KINDS: [&str; 15] = [
    "kernel_crash",
    "overheating",
    "pmic_fault",
    "hung_shutdown",
    "supervisor_restart",
    "watchdog_reset",
    "power_loss",
    "rescue_boot",
    "unknown_restart",
    "network_recovery",
    "browser_recovery",
    "out_of_memory",
    "storage_problem",
    "update_failed",
    "update_rolled_back",
];
const RESTART_KINDS: usize = 9;
pub const BUS_EVENT: &str = "esphome.wallview_incident";

const SCAN_INTERVAL: Duration = Duration::from_secs(2);
const REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const STORAGE_EVERY: u64 = 5;
const GRACE: Duration = Duration::from_secs(120);
const LOST_WINDOW: Duration = Duration::from_secs(300);
const IDLE_PING: Duration = Duration::from_secs(20);
const TIMEOUT: Duration = Duration::from_secs(60);
const SENSOR_LIMIT: usize = 250;
const DATA_LIMIT: Duration = Duration::from_secs(5);
const MAX_QUEUE: usize = 200;
const BOOT_TIME_TOLERANCE: i64 = 2;
const REPLAY_INTERVAL: Duration = Duration::from_secs(600);
const REPLAY_AFTER_STOP: Duration = Duration::from_secs(60);
const HISTORY_LIMIT: u64 = 256 * 1024;
const TIME_STEPS: usize = 10;
const TIME_STEP_KIND: &str = "time_step";
const DICTIONARY_WAIT: Duration = Duration::from_secs(30);
const TIME_WAIT: Duration = Duration::from_secs(3);

pub struct Paths {
    pub spool: PathBuf,
    pub last_boot: PathBuf,
    pub state: PathBuf,
    pub fault_restarts: PathBuf,
    pub power_cuts: PathBuf,
    pub history: PathBuf,
    pub wlan: PathBuf,
}

impl Paths {
    fn system() -> Self {
        Paths {
            spool: "/run/wallview/events".into(),
            last_boot: "/run/wallview/last-boot".into(),
            state: "/run/wallview/agent".into(),
            fault_restarts: "/data/wallview/log/fault-restarts".into(),
            power_cuts: "/data/wallview/log/power-cuts".into(),
            history: "/data/wallview/log/delivered".into(),
            wlan: "/sys/class/net/wlan0".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sensor {
    RestartReason,
    RestartDetail,
    RestartTime,
    FaultRestarts,
    IncidentDetail,
    IncidentTime,
    PowerCuts,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    Text(Option<String>),
    Count(Option<u64>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sensors {
    pub restart_reason: Option<String>,
    pub restart_detail: Option<String>,
    pub restart_time: Option<String>,
    pub fault_restarts: Option<u64>,
    pub incident_detail: Option<String>,
    pub incident_time: Option<String>,
    pub power_cuts: Option<u64>,
}

impl Sensors {
    pub fn readings(&self) -> [(Sensor, Reading); 7] {
        [
            (Sensor::RestartReason, Reading::Text(self.restart_reason.clone())),
            (Sensor::RestartDetail, Reading::Text(self.restart_detail.clone())),
            (Sensor::RestartTime, Reading::Text(self.restart_time.clone())),
            (Sensor::FaultRestarts, Reading::Count(self.fault_restarts)),
            (Sensor::IncidentDetail, Reading::Text(self.incident_detail.clone())),
            (Sensor::IncidentTime, Reading::Text(self.incident_time.clone())),
            (Sensor::PowerCuts, Reading::Count(self.power_cuts)),
        ]
    }
}

#[derive(Debug, PartialEq)]
pub enum Message {
    Ping,
    Event(String),
    BusEvent(Vec<(&'static str, String)>),
    Reading(Sensor, Reading),
}

#[derive(Debug, PartialEq)]
enum Ping {
    Idle,
    Barrier,
    Confirm(Vec<u64>),
}

struct Queued {
    number: u64,
    incident: Incident,
    sent_on: HashSet<u64>,
    sent: Vec<(&'static str, String)>,
}

struct Open {
    peer: IpAddr,
    epoch: Arc<AtomicU64>,
    counted_lost: bool,
}

struct Lost {
    at: Instant,
    by_timeout: bool,
    epoch: u64,
}

#[derive(Default)]
struct State {
    queue: Vec<Queued>,
    next_number: u64,
    next_session: u64,
    open: HashMap<u64, Open>,
    lost: HashMap<IpAddr, Lost>,
    sensors: Sensors,
    last_incident: u64,
    last_boot: Option<LastBoot>,
    last_boot_text: Option<String>,
    last_generation: u64,
    boot_time: Option<i64>,
    current_boot: String,
    last_replay: Option<Instant>,
    replay_after_stop: bool,
    dropped: u64,
    time_steps: VecDeque<String>,
}

struct Shared {
    state: Mutex<State>,
    epoch: AtomicU64,
    reading_counters: AtomicBool,
    reading_history: Arc<AtomicBool>,
    need_dictionary: bool,
    paths: Paths,
}

#[derive(Clone)]
pub struct Incidents {
    shared: Arc<Shared>,
}

pub struct Session {
    id: u64,
    peer: IpAddr,
    started: Instant,
    last_incoming: Instant,
    last_ping: Option<Instant>,
    pings: VecDeque<Ping>,
    states: bool,
    actions: bool,
    grace_until: Option<Instant>,
    held_until: Option<Instant>,
    disconnect_requested: bool,
    epoch: Arc<AtomicU64>,
    published: Option<Sensors>,
    replay_requested: bool,
    replayed: Arc<AtomicBool>,
}

pub struct ReplayClaim {
    at: Instant,
    connection: Arc<AtomicBool>,
}

impl Session {
    pub fn peer(&self) -> IpAddr {
        self.peer
    }

    fn subscribed(&self) -> bool {
        self.states && self.actions
    }
}

pub struct Step {
    pub messages: Vec<Message>,
    pub close: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Statistics {
    pub queued: usize,
    pub dropped: u64,
    pub time_steps: Vec<String>,
}

struct Now {
    boot: String,
    real: i64,
    up: f64,
    known: bool,
}

impl Now {
    fn take(boot: &str) -> Self {
        let up = clock::uptime();
        let real = clock::real_now();
        Now { boot: boot.to_string(), real: real.unwrap_or(0), up, known: real.is_some() }
    }

    fn occurred(&self, occurrence: &Occurrence) -> Option<i64> {
        occurrence.utc.or_else(|| {
            let up = occurrence.up?;
            (self.known && occurrence.boot == self.boot && up <= self.up).then(|| self.real - (self.up - up).round() as i64)
        })
    }
}

fn time_text(seconds: Option<i64>) -> String {
    seconds.map(clock::format).unwrap_or_default()
}

fn uptime_text(up: Option<f64>) -> String {
    up.map(|up| format!("{up:.2}")).unwrap_or_default()
}

fn event_data(incident: &Incident, detail: &str, now: &Now) -> Vec<(&'static str, String)> {
    vec![
        ("incident_id", incident.id.clone()),
        ("kind", incident.kind.clone()),
        ("severity", incident.severity.label().to_string()),
        ("detail", detail.to_string()),
        ("occurred_utc", time_text(now.occurred(&incident.last))),
        ("occurred_uptime", uptime_text(incident.last.up)),
        ("first_utc", time_text(now.occurred(&incident.first))),
        ("first_uptime", uptime_text(incident.first.up)),
        ("boot_seq", incident.seq.clone()),
        ("count", incident.count.to_string()),
        ("repeat", "false".to_string()),
    ]
}

fn sent_fields(incident: &Incident, data: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    let value = |wanted: &str| data.iter().find(|(key, _)| *key == wanted).map(|(_, value)| value.clone()).unwrap_or_default();
    vec![
        ("id", incident.id.clone()),
        ("count", incident.count.to_string()),
        ("severity", incident.severity.label().to_string()),
        ("utc", value("occurred_utc")),
        ("first_boot", incident.first.boot.clone()),
        ("first_up", value("first_uptime")),
        ("first_utc", value("first_utc")),
    ]
}

pub fn record_update(kind: &str, detail: &str) {
    match spool::write(&Paths::system().spool, kind, Severity::Warning, detail) {
        Ok(name) => crate::log_notice!("update: incident {name}"),
        Err(error) => crate::log_warning!("update: cannot record the incident {kind}: {error}"),
    }
}

pub fn open_regular(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(file)
}

pub fn read_regular(path: &Path, limit: u64) -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    open_regular(path)?.take(limit).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_limited(path: &Path, limit: u64) -> Option<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    open_regular(path).ok()?.take(limit).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn incident_time(incident: &Incident, last_boot: Option<&LastBoot>, now: &Now) -> Option<i64> {
    let restart = KINDS[..RESTART_KINDS].contains(&incident.kind.as_str());
    let alive = last_boot.filter(|record| restart && !record.boot.is_empty() && record.boot == incident.first.boot).and_then(|record| record.alive_utc);
    alive.or_else(|| now.occurred(&incident.last))
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

#[derive(Default)]
struct LinkMonitor {
    present: Option<bool>,
    ifindex: Option<u64>,
    carrier_changes: Option<u64>,
}

fn read_number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

impl LinkMonitor {
    fn changed(&mut self, interface: &Path) -> bool {
        let ifindex = read_number(&interface.join("ifindex"));
        let carrier_changes = read_number(&interface.join("carrier_changes"));
        let present = ifindex.is_some();
        let changed = match self.present {
            None => false,
            Some(was) => {
                (was && !present)
                    || (present && ifindex != self.ifindex)
                    || (present && matches!((carrier_changes, self.carrier_changes), (Some(now), Some(before)) if now > before))
            }
        };
        self.present = Some(present);
        if present {
            self.ifindex = ifindex;
            self.carrier_changes = carrier_changes;
        }
        changed
    }
}

struct Monitor {
    known: HashSet<String>,
    merger: Merger,
    link: LinkMonitor,
    oom: OomCheck,
    storage: StorageCheck,
    cycle: u64,
}

impl Monitor {
    fn new(paths: &Paths) -> Self {
        Monitor {
            known: HashSet::new(),
            merger: Merger::default(),
            link: LinkMonitor::default(),
            oom: OomCheck::new("/proc/vmstat".into(), "/dev/kmsg".into(), paths.state.join("oom"), paths.spool.clone()),
            storage: StorageCheck::new("/proc/self/mountinfo".into(), "/sys/fs/ext4".into(), "/data", paths.state.join("storage"), paths.spool.clone()),
            cycle: 0,
        }
    }
}

fn load_last_incident(path: &Path) -> (Option<String>, Option<String>) {
    let saved = checks::load_state(path);
    let detail = saved.get("detail").cloned().filter(|detail| !detail.is_empty());
    let time = saved.get("time").and_then(|time| clock::parse(time)).map(clock::format);
    (detail, time)
}

impl Incidents {
    pub fn new() -> Self {
        Incidents::with_paths(Paths::system(), true)
    }

    fn with_paths(paths: Paths, need_dictionary: bool) -> Self {
        let (incident_detail, incident_time) = load_last_incident(&paths.state.join("last-incident"));
        let state = State {
            current_boot: clock::boot_id().unwrap_or_default(),
            sensors: Sensors { incident_detail, incident_time, ..Sensors::default() },
            ..State::default()
        };
        Incidents {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                epoch: AtomicU64::new(0),
                reading_counters: AtomicBool::new(false),
                reading_history: Arc::new(AtomicBool::new(false)),
                need_dictionary,
                paths,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn start(&self, device_mac: String, extra_macs: impl Fn() -> Vec<String> + Send + 'static) {
        let refresher = self.clone();
        thread::spawn(move || loop {
            redact::refresh(&extra_macs(), Some(&device_mac));
            refresher.read_counters();
            thread::sleep(REFRESH_INTERVAL);
        });
        let monitor = self.clone();
        thread::spawn(move || {
            while !redact::installed() {
                thread::sleep(Duration::from_millis(100));
            }
            let mut state = Monitor::new(&monitor.shared.paths);
            loop {
                monitor.scan(&mut state, clock::uptime());
                state.oom.run();
                if state.cycle % STORAGE_EVERY == 0 {
                    state.storage.run();
                }
                state.cycle += 1;
                thread::sleep(SCAN_INTERVAL);
            }
        });
    }

    fn read_counters(&self) {
        if self.shared.reading_counters.swap(true, Ordering::SeqCst) {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let reader = self.clone();
        thread::spawn(move || {
            let paths = &reader.shared.paths;
            let counters = (restart::read_counter(&paths.fault_restarts), restart::read_counter(&paths.power_cuts));
            reader.shared.reading_counters.store(false, Ordering::SeqCst);
            let _ = sender.send(counters);
        });
        if let Ok((fault_restarts, power_cuts)) = receiver.recv_timeout(DATA_LIMIT) {
            let mut state = self.lock();
            state.sensors.fault_restarts = fault_restarts;
            state.sensors.power_cuts = power_cuts;
        }
    }

    fn read_restart(&self) {
        let text = fs::read_to_string(&self.shared.paths.last_boot).ok();
        let boot_time = clock::real_now().map(|real| real - clock::uptime().floor() as i64);
        let mut state = self.lock();
        if let Some(boot_time) = boot_time.filter(|boot_time| state.boot_time.is_none_or(|cached| (cached - boot_time).abs() > BOOT_TIME_TOLERANCE)) {
            state.boot_time = Some(boot_time);
            state.sensors.restart_time = Some(clock::format(boot_time));
        }
        let generation = redact::generation();
        if state.last_boot_text == text && state.last_generation == generation {
            return;
        }
        state.last_generation = generation;
        let record = text.as_deref().map(restart::parse);
        state.sensors.restart_reason = record.as_ref().and_then(|record| non_empty(redact::outgoing(&record.reason, SENSOR_LIMIT)));
        state.sensors.restart_detail = record.as_ref().and_then(|record| non_empty(redact::outgoing(&record.detail, SENSOR_LIMIT)));
        state.last_boot = record;
        state.last_boot_text = text;
    }

    fn queue(&self, incident: Incident) {
        let mut state = self.lock();
        state.next_number += 1;
        let number = state.next_number;
        state.queue.push(Queued { number, incident, sent_on: HashSet::new(), sent: Vec::new() });
        if state.queue.len() > MAX_QUEUE {
            let dropped = state.queue.remove(0);
            state.dropped += 1;
            crate::log_warning!("incident {} dropped, more than {MAX_QUEUE} waiting", dropped.incident.id);
        }
    }

    fn scan(&self, monitor: &mut Monitor, now_up: f64) {
        let paths = &self.shared.paths;
        if monitor.link.changed(&paths.wlan) {
            self.shared.epoch.fetch_add(1, Ordering::SeqCst);
        }
        self.read_restart();
        let boot = self.lock().current_boot.clone();
        let names = spool::list(&paths.spool);
        let mut events: Vec<Event> = names.iter().filter(|name| !monitor.known.contains(*name)).filter_map(|name| spool::read(&paths.spool, name)).collect();
        monitor.known = names.into_iter().collect();
        let at = |event: &Event| if event.boot == boot { event.up.unwrap_or(now_up) } else { now_up };
        events.sort_by(|a, b| (a.boot == boot).cmp(&(b.boot == boot)).then(at(a).total_cmp(&at(b))).then_with(|| a.name.cmp(&b.name)));
        for event in events {
            if event.severity == Severity::Info {
                crate::log_info!("event {} (info): {}", event.kind, event.detail);
                if event.kind == TIME_STEP_KIND {
                    let mut state = self.lock();
                    let when = event.utc.map(clock::format).unwrap_or_else(|| format!("boot {} uptime {}", event.boot, uptime_text(event.up)));
                    state.time_steps.push_back(format!("{when}: {}", event.detail));
                    while state.time_steps.len() > TIME_STEPS {
                        state.time_steps.pop_front();
                    }
                }
                if let Err(error) = spool::deliver(&paths.spool, &event.name) {
                    crate::log_notice!("cannot move event {}: {error}", event.name);
                }
                continue;
            }
            let detail = event.detail.clone();
            let moment = at(&event);
            if let Some(incident) = monitor.merger.add(event, detail, moment) {
                self.queue(incident);
            }
        }
        for summary in monitor.merger.expire(now_up) {
            self.queue(summary);
        }
    }

    pub fn session(&self, peer: IpAddr, now: Instant) -> Session {
        let mut state = self.lock();
        state.next_session += 1;
        Session {
            id: state.next_session,
            peer,
            started: now,
            last_incoming: now,
            last_ping: None,
            pings: VecDeque::new(),
            states: false,
            actions: false,
            grace_until: None,
            held_until: None,
            disconnect_requested: false,
            epoch: Arc::new(AtomicU64::new(self.shared.epoch.load(Ordering::SeqCst))),
            published: None,
            replay_requested: false,
            replayed: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn received(&self, session: &mut Session, now: Instant) {
        session.last_incoming = now;
        session.epoch.store(self.shared.epoch.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    pub fn sensor_dump(&self, session: &mut Session) -> Vec<Message> {
        let sensors = self.lock().sensors.clone();
        let messages = sensors.readings().into_iter().map(|(sensor, reading)| Message::Reading(sensor, reading)).collect();
        session.published = Some(sensors);
        messages
    }

    pub fn subscribe(&self, session: &mut Session, states: bool, actions: bool, now: Instant) {
        let before = session.subscribed();
        session.states |= states;
        session.actions |= actions;
        if before || !session.subscribed() {
            return;
        }
        let epoch = self.shared.epoch.load(Ordering::SeqCst);
        let mut state = self.lock();
        let mut replaced = Vec::new();
        for open in state.open.values_mut().filter(|open| open.peer == session.peer && !open.counted_lost) {
            open.counted_lost = true;
            replaced.push(open.epoch.load(Ordering::SeqCst));
        }
        if let Some(older_epoch) = replaced.into_iter().min() {
            state.lost.insert(session.peer, Lost { at: now, by_timeout: true, epoch: older_epoch });
        }
        let exception = state
            .lost
            .get(&session.peer)
            .is_some_and(|lost| now.saturating_duration_since(lost.at) < LOST_WINDOW && (lost.by_timeout || lost.epoch != epoch));
        session.grace_until = Some(if exception || session.replay_requested { now } else { session.started + GRACE });
        state.open.insert(session.id, Open { peer: session.peer, epoch: session.epoch.clone(), counted_lost: false });
    }

    pub fn hold(&self, session: &mut Session, until: Option<Instant>) {
        session.held_until = until;
    }

    pub fn end_grace(&self, session: &mut Session, now: Instant) {
        session.replay_requested = true;
        if session.subscribed() {
            session.grace_until = Some(now);
        }
    }

    pub fn replay(&self, session: &mut Session, now: Instant) -> Option<ReplayClaim> {
        self.end_grace(session, now);
        if session.replayed.load(Ordering::SeqCst) {
            return None;
        }
        let mut state = self.lock();
        let interval = if state.replay_after_stop { REPLAY_AFTER_STOP } else { REPLAY_INTERVAL };
        if state.last_replay.is_some_and(|at| now.saturating_duration_since(at) < interval) {
            return None;
        }
        state.last_replay = Some(now);
        state.replay_after_stop = false;
        session.replayed.store(true, Ordering::SeqCst);
        Some(ReplayClaim { at: now, connection: session.replayed.clone() })
    }

    pub fn release_replay(&self, claim: &ReplayClaim) {
        claim.connection.store(false, Ordering::SeqCst);
        let mut state = self.lock();
        if state.last_replay == Some(claim.at) {
            state.last_replay = None;
        }
    }

    fn wait_for_dictionary(&self) -> bool {
        let deadline = Instant::now() + DICTIONARY_WAIT;
        while self.shared.need_dictionary && !redact::installed() {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(100));
        }
        true
    }

    fn read_history(&self) -> Option<String> {
        let busy = self.shared.reading_history.clone();
        if busy.swap(true, Ordering::SeqCst) {
            crate::log_notice!("replay: an earlier read of the delivery history has not returned");
            return None;
        }
        let path = self.shared.paths.history.clone();
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let text = read_limited(&path, HISTORY_LIMIT);
            busy.store(false, Ordering::SeqCst);
            let _ = sender.send(text);
        });
        match receiver.recv_timeout(DATA_LIMIT) {
            Ok(text) => text,
            Err(RecvTimeoutError::Timeout) => {
                crate::log_notice!("replay: the delivery history on /data did not answer within {} s", DATA_LIMIT.as_secs());
                None
            }
            Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    pub fn replay_messages(&self) -> Option<Vec<Message>> {
        if !self.wait_for_dictionary() {
            crate::log_notice!("replay: the redaction dictionary is not in place, nothing re-sent");
            return None;
        }
        let time_deadline = Instant::now() + TIME_WAIT;
        while self.shared.need_dictionary && clock::real_now().is_none() && Instant::now() < time_deadline {
            thread::sleep(Duration::from_millis(100));
        }
        let directory = self.shared.paths.spool.join("delivered");
        let mut names = spool::list(&directory);
        names.sort();
        let delivered = names.iter().filter_map(|name| replay::parse_file(name, &read_limited(&directory.join(name), 4096)?)).collect();
        let history = self.read_history();
        let boot = self.lock().current_boot.clone();
        let now = Now::take(&boot);
        Some(replay::events(history.as_deref(), delivered, &now).into_iter().map(Message::BusEvent).collect())
    }

    pub fn statistics(&self) -> Statistics {
        let state = self.lock();
        Statistics { queued: state.queue.len(), dropped: state.dropped, time_steps: state.time_steps.iter().cloned().collect() }
    }

    pub fn sensors(&self) -> Sensors {
        self.lock().sensors.clone()
    }

    pub fn disconnect_requested(&self, session: &mut Session) {
        session.disconnect_requested = true;
    }

    pub fn ping_response(&self, session: &mut Session) {
        if let Some(Ping::Confirm(numbers)) = session.pings.pop_front() {
            self.confirm(&numbers);
        }
    }

    fn confirm(&self, numbers: &[u64]) {
        let confirmed: Vec<Queued> = {
            let mut state = self.lock();
            let (confirmed, waiting): (Vec<Queued>, Vec<Queued>) = std::mem::take(&mut state.queue).into_iter().partition(|queued| numbers.contains(&queued.number));
            state.queue = waiting;
            confirmed
        };
        for queued in confirmed {
            crate::log_info!("incident {} delivered", queued.incident.id);
            for name in &queued.incident.files {
                let note = if *name == queued.incident.id { queued.sent.clone() } else { vec![("id", queued.incident.id.clone())] };
                if let Err(error) = spool::deliver_sent(&self.shared.paths.spool, name, &note) {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        crate::log_notice!("cannot move incident {name}: {error}");
                    }
                }
            }
        }
    }

    fn remember_incident(&self, sensors: &Sensors, time: Option<i64>) {
        let pairs = [("detail", sensors.incident_detail.clone().unwrap_or_default()), ("time", time.map(clock::format).unwrap_or_default())];
        if let Err(error) = checks::save_state(&self.shared.paths.state.join("last-incident"), &pairs) {
            crate::log_notice!("cannot keep the last incident: {error}");
        }
    }

    pub fn poll(&self, session: &mut Session, now: Instant) -> Step {
        let mut messages = Vec::new();
        let silent = now.saturating_duration_since(session.last_incoming);
        if silent >= TIMEOUT {
            return Step { messages, close: true };
        }
        if silent >= IDLE_PING && session.last_ping.is_none_or(|at| at < session.last_incoming || now.saturating_duration_since(at) >= IDLE_PING) {
            session.last_ping = Some(now);
            session.pings.push_back(Ping::Idle);
            messages.push(Message::Ping);
        }
        let (batch, clock_now) = {
            let mut state = self.lock();
            let ready = session.subscribed() && session.grace_until.is_some_and(|until| now >= until) && session.held_until.is_none_or(|until| now >= until);
            let mut batch = Vec::new();
            if ready {
                for queued in state.queue.iter_mut().filter(|queued| !queued.sent_on.contains(&session.id)) {
                    queued.sent_on.insert(session.id);
                    batch.push((queued.number, queued.incident.clone()));
                }
            }
            let clock_now = (!batch.is_empty()).then(|| Now::take(&state.current_boot));
            (batch, clock_now)
        };
        let mut confirm = Vec::new();
        let mut frames = Vec::new();
        let mut notes = Vec::new();
        let mut newest = None;
        if let Some(clock_now) = &clock_now {
            for (number, incident) in &batch {
                let detail = redact::outgoing(&incident.detail, spool::DETAIL_LIMIT);
                confirm.push(*number);
                if KINDS.contains(&incident.kind.as_str()) {
                    frames.push(Message::Event(incident.kind.clone()));
                }
                let data = event_data(incident, &detail, clock_now);
                notes.push((*number, sent_fields(incident, &data)));
                frames.push(Message::BusEvent(data));
                newest = Some((*number, incident, detail));
            }
        }
        let mut state = self.lock();
        for (number, sent) in notes {
            if let Some(queued) = state.queue.iter_mut().find(|queued| queued.number == number) {
                queued.sent = sent;
            }
        }
        if let (Some((number, incident, detail)), Some(clock_now)) = (newest, &clock_now) {
            if number > state.last_incident {
                state.last_incident = number;
                let time = incident_time(incident, state.last_boot.as_ref(), clock_now);
                state.sensors.incident_detail = non_empty(redact::clean(&detail, SENSOR_LIMIT));
                state.sensors.incident_time = time.map(clock::format);
                self.remember_incident(&state.sensors, time);
            }
        }
        if session.states {
            let published = session.published.get_or_insert_with(Sensors::default);
            if *published != state.sensors {
                for ((sensor, reading), (_, before)) in state.sensors.readings().into_iter().zip(published.readings()) {
                    if reading != before {
                        messages.push(Message::Reading(sensor, reading));
                    }
                }
                *published = state.sensors.clone();
            }
        }
        drop(state);
        messages.extend(frames);
        if !confirm.is_empty() {
            messages.push(Message::Ping);
            session.pings.push_back(Ping::Barrier);
            messages.push(Message::Ping);
            session.pings.push_back(Ping::Confirm(confirm));
        }
        Step { messages, close: false }
    }

    pub fn end(&self, session: Session, timed_out: bool, now: Instant) {
        let mut state = self.lock();
        for queued in state.queue.iter_mut() {
            queued.sent_on.remove(&session.id);
        }
        let Some(open) = state.open.remove(&session.id) else {
            return;
        };
        if session.disconnect_requested {
            state.lost.remove(&session.peer);
            if session.actions {
                state.replay_after_stop = true;
            }
        } else if !open.counted_lost {
            state.lost.insert(session.peer, Lost { at: now, by_timeout: timed_out, epoch: open.epoch.load(Ordering::SeqCst) });
        }
    }
}

#[cfg(test)]
impl Incidents {
    pub(crate) fn for_tests(root: &Path) -> Self {
        Incidents::with_paths(
            Paths {
            spool: root.join("run/wallview/events"),
            last_boot: root.join("run/wallview/last-boot"),
            state: root.join("run/wallview/agent"),
            fault_restarts: root.join("data/wallview/log/fault-restarts"),
            power_cuts: root.join("data/wallview/log/power-cuts"),
            history: root.join("data/wallview/log/delivered"),
            wlan: root.join("sys/class/net/wlan0"),
            },
            false,
        )
    }
}

#[cfg(test)]
pub(crate) fn temporary_directory(label: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("wallview-{label}-{}-{:?}", std::process::id(), thread::current().id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    directory
}

#[cfg(test)]
mod tests;
