use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::clock;
use crate::redact;

pub const LEVEL_NONE: i32 = 0;
pub const LEVEL_ERROR: i32 = 1;
pub const LEVEL_WARN: i32 = 2;
pub const LEVEL_INFO: i32 = 3;
pub const LEVEL_CONFIG: i32 = 4;
pub const LEVEL_DEBUG: i32 = 5;
pub const LEVEL_VERY_VERBOSE: i32 = 7;

pub const RATE: f64 = 16_384.0;
pub const QUEUE_BYTES: usize = 32_768;
pub const MAX_SUBSCRIBERS: usize = 2;
const BURST: f64 = RATE;
const FRAME_COST: usize = 32;
const MINIMUM_REDACTION: usize = 8 * 1024;
const LINE_LIMIT: usize = 1024;
const READ_LIMIT: u64 = 4 << 20;
const FOLLOW_INTERVAL: Duration = Duration::from_millis(250);
const IDLE_WAIT: Duration = Duration::from_secs(1);
const PROBE: &str = "wallview-log: probe";

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub level: i32,
    pub text: String,
}

impl Line {
    fn cost(&self) -> usize {
        self.text.len() + FRAME_COST
    }
}

#[derive(Debug, PartialEq)]
pub enum Refusal {
    Unencrypted,
    Full,
}

pub fn level_name(level: i32) -> &'static str {
    match level {
        LEVEL_NONE => "NONE",
        LEVEL_ERROR => "ERROR",
        LEVEL_WARN => "WARN",
        LEVEL_INFO => "INFO",
        LEVEL_CONFIG => "CONFIG",
        LEVEL_DEBUG => "DEBUG",
        6 => "VERBOSE",
        _ => "VERY_VERBOSE",
    }
}

fn priority_level(priority: &str) -> i32 {
    match priority {
        "emerg" | "panic" | "alert" | "crit" | "err" | "error" => LEVEL_ERROR,
        "warn" | "warning" => LEVEL_WARN,
        "debug" => LEVEL_DEBUG,
        _ => LEVEL_INFO,
    }
}

fn split_stamp(line: &str) -> Option<(&str, &str, &str)> {
    let bytes = line.as_bytes();
    if bytes.len() < 17 {
        return None;
    }
    let month = bytes[0].is_ascii_uppercase() && bytes[1].is_ascii_lowercase() && bytes[2].is_ascii_lowercase() && bytes[3] == b' ';
    let day = (bytes[4] == b' ' || bytes[4].is_ascii_digit()) && bytes[5].is_ascii_digit() && bytes[6] == b' ';
    let time = bytes[7..15].iter().all(|byte| byte.is_ascii_digit() || *byte == b':') && bytes[15] == b' ';
    if !(month && day && time) {
        return None;
    }
    let (host, rest) = line[16..].split_once(' ')?;
    let (selector, message) = rest.split_once(' ')?;
    let (facility, priority) = selector.split_once('.')?;
    let lower = |text: &str, digits: bool| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_lowercase() || (digits && byte.is_ascii_digit()));
    if host.is_empty() || !lower(facility, true) || !lower(priority, false) {
        return None;
    }
    Some((facility, priority, message))
}

pub fn parse(line: &str) -> Option<(i32, &str)> {
    match split_stamp(line) {
        Some((_, _, message)) if message == PROBE => None,
        Some((_, priority, message)) => Some((priority_level(priority), message)),
        None if line.trim().is_empty() => None,
        None => Some((LEVEL_INFO, line)),
    }
}

pub fn without_host(line: &str) -> Option<String> {
    match split_stamp(line) {
        Some((_, _, message)) if message == PROBE => None,
        Some((facility, priority, message)) => Some(format!("{} {facility}.{priority} {message}", &line[..15])),
        None if line.trim().is_empty() => None,
        None => Some(line.to_string()),
    }
}

struct Follower {
    current: PathBuf,
    rotated: PathBuf,
    position: Option<(u64, u64)>,
}

fn read_range(path: &Path, from: u64, to: u64, whole: bool) -> (Vec<u8>, u64) {
    let Ok(mut file) = crate::incidents::open_regular(path) else {
        return (Vec::new(), 0);
    };
    let start = from.max(to.saturating_sub(READ_LIMIT));
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.take(to.saturating_sub(start)).read_to_end(&mut bytes).is_err() {
        return (Vec::new(), 0);
    }
    let skip = if start > from { bytes.iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |position| position + 1) } else { 0 };
    bytes.drain(..skip);
    let end = if whole { bytes.len() } else { bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |position| position + 1) };
    bytes.truncate(end);
    (bytes, start - from + (skip + end) as u64)
}

impl Follower {
    fn new(current: PathBuf, rotated: PathBuf) -> Self {
        Follower { current, rotated, position: None }
    }

    fn reset(&mut self) {
        self.position = None;
    }

    fn read(&mut self) -> Vec<String> {
        let Ok(metadata) = fs::metadata(&self.current) else {
            return Vec::new();
        };
        let (inode, size) = (metadata.ino(), metadata.len());
        let Some((known, offset)) = self.position else {
            self.position = Some((inode, size));
            return Vec::new();
        };
        let mut bytes = Vec::new();
        if known == inode {
            let offset = if size < offset { 0 } else { offset };
            let (new, consumed) = read_range(&self.current, offset, size, false);
            bytes.extend(new);
            self.position = Some((inode, offset + consumed));
        } else {
            if let Ok(old) = fs::metadata(&self.rotated) {
                if old.ino() == known && old.len() > offset {
                    let (rest, _) = read_range(&self.rotated, offset, old.len(), true);
                    bytes.extend(rest);
                    if bytes.last().is_some_and(|byte| *byte != b'\n') {
                        bytes.push(b'\n');
                    }
                }
            }
            let (new, consumed) = read_range(&self.current, 0, size, false);
            bytes.extend(new);
            self.position = Some((inode, consumed));
        }
        String::from_utf8_lossy(&bytes).lines().map(str::to_string).collect()
    }
}

struct Subscriber {
    level: i32,
    queue: VecDeque<Line>,
    bytes: usize,
    dropped: u64,
    unreported: u64,
    tokens: f64,
    refilled: Instant,
}

impl Subscriber {
    fn push(&mut self, line: Line, total: &AtomicU64) {
        self.bytes += line.cost();
        self.queue.push_back(line);
        while self.bytes > QUEUE_BYTES {
            let Some(oldest) = self.queue.pop_front() else {
                break;
            };
            self.bytes -= oldest.cost();
            self.drop_lines(1, total);
        }
    }

    fn drop_lines(&mut self, count: u64, total: &AtomicU64) {
        self.dropped += count;
        self.unreported += count;
        total.fetch_add(count, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct State {
    subscribers: HashMap<u64, Subscriber>,
    next_id: u64,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    dropped: AtomicU64,
    current: PathBuf,
    rotated: PathBuf,
    need_dictionary: bool,
}

#[derive(Clone)]
pub struct LiveLogs {
    shared: Arc<Shared>,
}

pub struct Subscription {
    id: u64,
    logs: LiveLogs,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.logs.lock().subscribers.remove(&self.id);
    }
}

impl LiveLogs {
    pub fn new() -> Self {
        LiveLogs::with_paths("/run/wallview/log/messages".into(), "/run/wallview/log/messages.0".into(), true)
    }

    fn with_paths(current: PathBuf, rotated: PathBuf, need_dictionary: bool) -> Self {
        LiveLogs {
            shared: Arc::new(Shared { state: Mutex::new(State::default()), wake: Condvar::new(), dropped: AtomicU64::new(0), current, rotated, need_dictionary }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn start(&self) {
        let logs = self.clone();
        thread::spawn(move || {
            let mut follower = Follower::new(logs.shared.current.clone(), logs.shared.rotated.clone());
            loop {
                if logs.follow_once(&mut follower) {
                    thread::sleep(FOLLOW_INTERVAL);
                } else {
                    let state = logs.lock();
                    if state.subscribers.is_empty() {
                        let _ = logs.shared.wake.wait_timeout(state, IDLE_WAIT);
                    } else {
                        drop(state);
                        thread::sleep(FOLLOW_INTERVAL);
                    }
                }
            }
        });
    }

    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    pub fn subscribe(&self, level: i32, encrypted: bool, now: Instant) -> Result<Subscription, Refusal> {
        if !encrypted {
            return Err(Refusal::Unencrypted);
        }
        let mut state = self.lock();
        if state.subscribers.len() >= MAX_SUBSCRIBERS {
            return Err(Refusal::Full);
        }
        state.next_id += 1;
        let id = state.next_id;
        state.subscribers.insert(
            id,
            Subscriber { level: level.clamp(LEVEL_ERROR, LEVEL_VERY_VERBOSE), queue: VecDeque::new(), bytes: 0, dropped: 0, unreported: 0, tokens: BURST, refilled: now },
        );
        drop(state);
        self.shared.wake.notify_all();
        Ok(Subscription { id, logs: self.clone() })
    }

    pub fn set_level(&self, subscription: &Subscription, level: i32) {
        if let Some(subscriber) = self.lock().subscribers.get_mut(&subscription.id) {
            subscriber.level = level.clamp(LEVEL_ERROR, LEVEL_VERY_VERBOSE);
        }
    }

    pub fn dump_config(&self, subscription: &Subscription) {
        let mut state = self.lock();
        let Some(subscriber) = state.subscribers.get_mut(&subscription.id) else {
            return;
        };
        if subscriber.level < LEVEL_CONFIG {
            return;
        }
        let summary = [
            format!("WallView agent {}: live log of the panel's system log, redacted", env!("CARGO_PKG_VERSION")),
            format!(
                "Live log: level {}, at most {} bytes a second per connection, at most {MAX_SUBSCRIBERS} connections with the API key, {} lines dropped on this connection",
                level_name(subscriber.level),
                RATE as u64,
                subscriber.dropped
            ),
            format!("Time: {}", clock::current().0.label()),
        ];
        for text in summary {
            subscriber.push(Line { level: LEVEL_CONFIG, text: redact::outgoing(&text, LINE_LIMIT) }, &self.shared.dropped);
        }
    }

    pub fn take(&self, subscription: &Subscription, now: Instant) -> Vec<Line> {
        let mut state = self.lock();
        let Some(subscriber) = state.subscribers.get_mut(&subscription.id) else {
            return Vec::new();
        };
        let elapsed = now.saturating_duration_since(subscriber.refilled).as_secs_f64();
        subscriber.tokens = (subscriber.tokens + elapsed * RATE).min(BURST);
        subscriber.refilled = now;
        let mut lines = Vec::new();
        if subscriber.unreported > 0 && subscriber.level >= LEVEL_WARN {
            let note = Line { level: LEVEL_WARN, text: format!("wallview-agent: {} live log lines dropped, more than {} bytes a second", subscriber.unreported, RATE as u64) };
            if subscriber.tokens >= note.cost() as f64 {
                subscriber.tokens -= note.cost() as f64;
                subscriber.unreported = 0;
                lines.push(note);
            }
        }
        while let Some(line) = subscriber.queue.front() {
            if subscriber.tokens < line.cost() as f64 {
                break;
            }
            subscriber.tokens -= line.cost() as f64;
            subscriber.bytes -= line.cost();
            lines.extend(subscriber.queue.pop_front());
        }
        lines
    }

    fn follow_once(&self, follower: &mut Follower) -> bool {
        let (levels, free): (Vec<i32>, Vec<usize>) = self.lock().subscribers.values().map(|subscriber| (subscriber.level, QUEUE_BYTES.saturating_sub(subscriber.bytes))).unzip();
        let budget = free.iter().copied().max().unwrap_or(0).max(MINIMUM_REDACTION);
        let Some(highest) = levels.iter().copied().max() else {
            follower.reset();
            return false;
        };
        if self.shared.need_dictionary && !redact::installed() {
            follower.reset();
            return false;
        }
        let raw = follower.read();
        let wanted: Vec<(i32, &str)> = raw.iter().filter_map(|line| parse(line)).filter(|(level, _)| *level <= highest).collect();
        let mut first = wanted.len();
        let mut size = 0;
        while first > 0 && size + wanted[first - 1].1.len().min(LINE_LIMIT) + FRAME_COST <= budget {
            first -= 1;
            size += wanted[first].1.len().min(LINE_LIMIT) + FRAME_COST;
        }
        let skipped: Vec<i32> = wanted[..first].iter().map(|(level, _)| *level).collect();
        let lines: Vec<Line> = wanted[first..].iter().map(|(level, text)| Line { level: *level, text: redact::outgoing(text, LINE_LIMIT) }).collect();
        let mut state = self.lock();
        for subscriber in state.subscribers.values_mut() {
            let missed = skipped.iter().filter(|level| **level <= subscriber.level).count() as u64;
            if missed > 0 {
                subscriber.drop_lines(missed, &self.shared.dropped);
            }
            let level = subscriber.level;
            for line in lines.iter().filter(|line| line.level <= level) {
                subscriber.push(line.clone(), &self.shared.dropped);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        directory: PathBuf,
        logs: LiveLogs,
        follower: Follower,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let directory = crate::incidents::temporary_directory(label);
            let logs = LiveLogs::with_paths(directory.join("messages"), directory.join("messages.0"), false);
            let follower = Follower::new(directory.join("messages"), directory.join("messages.0"));
            fs::write(directory.join("messages"), "Dec  2 03:00:00 wallview-panel user.err old: before the subscription\n").unwrap();
            Fixture { directory, logs, follower }
        }

        fn append(&self, text: &str) {
            use std::io::Write;
            fs::OpenOptions::new().append(true).open(self.directory.join("messages")).unwrap().write_all(text.as_bytes()).unwrap();
        }

        fn rotate(&self) {
            fs::rename(self.directory.join("messages"), self.directory.join("messages.0")).unwrap();
            fs::write(self.directory.join("messages"), "").unwrap();
        }

        fn follow(&mut self) {
            self.logs.follow_once(&mut self.follower);
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|line| format!("{}:{}", line.level, line.text)).collect()
    }

    #[test]
    fn maps_syslog_priorities_to_esphome_levels() {
        let cases = [
            ("emerg", LEVEL_ERROR),
            ("alert", LEVEL_ERROR),
            ("crit", LEVEL_ERROR),
            ("err", LEVEL_ERROR),
            ("warn", LEVEL_WARN),
            ("notice", LEVEL_INFO),
            ("info", LEVEL_INFO),
            ("debug", LEVEL_DEBUG),
        ];
        for (priority, level) in cases {
            let line = format!("Dec  2 03:52:49 wallview-panel user.{priority} wallview-agent[42]: text");
            assert_eq!(parse(&line), Some((level, "wallview-agent[42]: text")), "{priority}");
        }
        assert_eq!(parse("Dec 12 03:52:49 host kern.warn kernel: [ 12.345678] wlan0: x"), Some((LEVEL_WARN, "kernel: [ 12.345678] wlan0: x")));
        assert_eq!(parse("not a syslog line"), Some((LEVEL_INFO, "not a syslog line")));
        assert_eq!(parse("Dec  2 03:52:49 host User.err x: y"), Some((LEVEL_INFO, "Dec  2 03:52:49 host User.err x: y")));
        assert_eq!(parse(""), None);
        assert_eq!(parse("Ž"), Some((LEVEL_INFO, "Ž")));
        assert_eq!(parse("Dec  2 03:52:49 hostž"), Some((LEVEL_INFO, "Dec  2 03:52:49 hostž")));
    }

    #[test]
    fn skips_only_the_daemons_probe_lines() {
        assert_eq!(parse("Dec  2 03:52:49 wallview-panel user.info wallview-log: probe"), None);
        assert_eq!(parse("Dec  2 03:52:49 wallview-panel user.info wallview-log: probe not logged"), Some((LEVEL_INFO, "wallview-log: probe not logged")));
        assert_eq!(parse("Dec  2 03:52:49 wallview-panel user.info other: wallview-log: probe"), Some((LEVEL_INFO, "other: wallview-log: probe")));
    }

    #[test]
    fn drops_the_host_and_the_probe_lines_for_the_diagnostics() {
        assert_eq!(without_host("Dec  2 03:52:49 wallview-panel user.err tag: text").as_deref(), Some("Dec  2 03:52:49 user.err tag: text"));
        assert_eq!(without_host("Dec  2 03:52:49 wallview-panel user.info wallview-log: probe"), None);
        assert_eq!(without_host("odd line").as_deref(), Some("odd line"));
        assert_eq!(without_host("  "), None);
    }

    #[test]
    fn follows_by_inode_and_offset_from_the_subscription_on() {
        let mut fixture = Fixture::new("logs-follow");
        let subscription = fixture.logs.subscribe(LEVEL_VERY_VERBOSE, true, Instant::now()).unwrap();
        fixture.follow();
        assert!(fixture.logs.take(&subscription, Instant::now()).is_empty());
        fixture.append("Dec  2 03:00:01 wallview-panel user.notice one: first\nDec  2 03:00:02 wallview-panel user.info wallview-log: probe\nDec  2 03:00:03 wallview-panel user.warn two: sec");
        fixture.follow();
        assert_eq!(texts(&fixture.logs.take(&subscription, Instant::now())), vec!["3:one: first"]);
        fixture.append("ond\nDec  2 03:00:04 wallview-panel user.err three: rotated away\n");
        fixture.rotate();
        fixture.append("Dec  2 03:00:05 wallview-panel user.debug four: new file\nDec  2 03:00:06 wallview-panel user.info five: partial");
        fixture.follow();
        assert_eq!(texts(&fixture.logs.take(&subscription, Instant::now())), vec!["2:two: second", "1:three: rotated away", "5:four: new file"]);
        fixture.append("\n");
        fixture.follow();
        assert_eq!(texts(&fixture.logs.take(&subscription, Instant::now())), vec!["3:five: partial"]);
    }

    #[test]
    fn filters_by_the_latest_level_and_stops_with_none() {
        let mut fixture = Fixture::new("logs-level");
        let subscription = fixture.logs.subscribe(LEVEL_WARN, true, Instant::now()).unwrap();
        fixture.follow();
        fixture.append("Dec  2 03:00:01 h user.info a: info\nDec  2 03:00:02 h user.warn b: warn\nDec  2 03:00:03 h kern.crit c: crit\n");
        fixture.follow();
        assert_eq!(texts(&fixture.logs.take(&subscription, Instant::now())), vec!["2:b: warn", "1:c: crit"]);
        fixture.logs.set_level(&subscription, LEVEL_CONFIG);
        fixture.append("Dec  2 03:00:04 h user.info d: info\nDec  2 03:00:05 h user.debug e: debug\n");
        fixture.follow();
        assert_eq!(texts(&fixture.logs.take(&subscription, Instant::now())), vec!["3:d: info"]);
        drop(subscription);
        assert!(fixture.logs.lock().subscribers.is_empty());
        fixture.follow();
        assert_eq!(fixture.follower.position, None);
    }

    #[test]
    fn redacts_every_line() {
        let mut fixture = Fixture::new("logs-redact");
        let subscription = fixture.logs.subscribe(LEVEL_INFO, true, Instant::now()).unwrap();
        fixture.follow();
        fixture.append("Dec  2 03:00:01 h user.notice udhcpc: lease of 192.0.2.77 obtained from 02:00:5e:10:20:30, token=wallviewcanarysecret\n");
        fixture.follow();
        let lines = fixture.logs.take(&subscription, Instant::now());
        assert_eq!(lines.len(), 1);
        for canary in ["192.0.2.77", "02:00:5e:10:20:30", "wallviewcanarysecret"] {
            assert!(!lines[0].text.contains(canary), "{}", lines[0].text);
        }
    }

    #[test]
    fn limits_the_rate_and_drops_the_oldest_lines() {
        let mut fixture = Fixture::new("logs-rate");
        let start = Instant::now();
        let subscription = fixture.logs.subscribe(LEVEL_INFO, true, start).unwrap();
        fixture.follow();
        let body = "x".repeat(200);
        let text: String = (0..1000).map(|number| format!("Dec  2 03:00:01 h user.info tag: {number:04} {body}\n")).collect();
        fixture.append(&text);
        fixture.follow();
        let queued = fixture.logs.lock().subscribers.values().next().unwrap().bytes;
        assert!(queued <= QUEUE_BYTES);
        let first = fixture.logs.take(&subscription, start);
        let sent: usize = first.iter().map(Line::cost).sum();
        assert!(sent <= BURST as usize, "{sent}");
        assert!(first[0].text.contains("live log lines dropped"), "{}", first[0].text);
        let dropped: u64 = first[0].text.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert!(dropped > 800, "{dropped}");
        assert_eq!(fixture.logs.dropped(), dropped);
        assert!(first.last().unwrap().text.contains("tag: "));
        assert!(fixture.logs.take(&subscription, start).is_empty());
        let later = fixture.logs.take(&subscription, start + Duration::from_millis(500));
        let sent: usize = later.iter().map(Line::cost).sum();
        assert!(sent <= (RATE / 2.0) as usize + 300, "{sent}");
        assert!(!later.is_empty());
        let rest = fixture.logs.take(&subscription, start + Duration::from_secs(10));
        assert!(rest.last().unwrap().text.contains("tag: 0999"));
    }

    #[test]
    fn a_full_queue_bounds_the_redaction_per_cycle() {
        let mut fixture = Fixture::new("logs-budget");
        let start = Instant::now();
        let subscription = fixture.logs.subscribe(LEVEL_INFO, true, start).unwrap();
        fixture.follow();
        let body = "y".repeat(200);
        let burst = |from: usize| (from..from + 1000).map(|number| format!("Dec  2 03:00:01 h user.info tag: {number:04} {body}\n")).collect::<String>();
        fixture.append(&burst(0));
        fixture.follow();
        fixture.append(&burst(1000));
        fixture.follow();
        let state = fixture.logs.lock();
        let queue = &state.subscribers.values().next().unwrap().queue;
        let second = queue.iter().filter(|line| line.text.as_bytes()[5] == b'1').count();
        assert!((20..=MINIMUM_REDACTION / 242).contains(&second), "{second}");
        assert!(queue.back().unwrap().text.contains("tag: 1999"));
        drop(state);
        drop(subscription);
    }

    #[test]
    fn a_shrunk_file_is_read_only_as_far_as_it_goes() {
        let directory = crate::incidents::temporary_directory("logs-shrunk");
        let path = directory.join("messages");
        fs::write(&path, "one\ntwo\nthr").unwrap();
        assert_eq!(read_range(&path, 0, 100, false), (b"one\ntwo\n".to_vec(), 8));
        assert_eq!(read_range(&path, 4, 100, true), (b"two\nthr".to_vec(), 7));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn at_most_two_encrypted_subscribers() {
        let logs = LiveLogs::with_paths("/nonexistent/messages".into(), "/nonexistent/messages.0".into(), false);
        let now = Instant::now();
        assert_eq!(logs.subscribe(LEVEL_INFO, false, now).err(), Some(Refusal::Unencrypted));
        let first = logs.subscribe(LEVEL_INFO, true, now).unwrap();
        let _second = logs.subscribe(LEVEL_INFO, true, now).unwrap();
        assert_eq!(logs.subscribe(LEVEL_INFO, true, now).err(), Some(Refusal::Full));
        drop(first);
        assert!(logs.subscribe(LEVEL_INFO, true, now).is_ok());
    }

    #[test]
    fn dump_config_sends_a_short_summary_at_config_level() {
        let logs = LiveLogs::with_paths("/nonexistent/messages".into(), "/nonexistent/messages.0".into(), false);
        let now = Instant::now();
        let quiet = logs.subscribe(LEVEL_WARN, true, now).unwrap();
        logs.dump_config(&quiet);
        assert!(logs.take(&quiet, now).is_empty());
        drop(quiet);
        let verbose = logs.subscribe(LEVEL_VERY_VERBOSE, true, now).unwrap();
        logs.dump_config(&verbose);
        let lines = logs.take(&verbose, now);
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|line| line.level == LEVEL_CONFIG));
        assert!(lines[0].text.starts_with("WallView agent "));
    }
}
