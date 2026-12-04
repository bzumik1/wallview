pub mod channel;

use std::fs::{self, File};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::{clock, command, os_release, storage};
use channel::{Channel, Hold, Offer, Verdict};

const SETTINGS_FILE: &str = "/data/wallview/update";
const HOLD_FILE: &str = "/data/wallview/update-hold";
pub const DEFAULT_SOURCE: &str = "https://github.com/bzumik1/wallview/releases/download/channels";
const DEFAULT_TITLE: &str = "WallView OS";
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 3600);
const CHECK_JITTER: Duration = Duration::from_secs(30 * 60);
const RETRY_INTERVAL: Duration = Duration::from_secs(30 * 60);
const START_JITTER: Duration = Duration::from_secs(5 * 60);
const CLOCK_WAIT: Duration = Duration::from_secs(60);
const FETCH_LIMIT: Duration = Duration::from_secs(60);
const CHANNEL_FILE_LIMIT: &str = "65536";

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub channel: Channel,
    pub source: String,
    pub automatic: bool,
}

impl Settings {
    fn defaults(development: bool) -> Settings {
        Settings { channel: if development { Channel::Dev } else { Channel::Stable }, source: DEFAULT_SOURCE.into(), automatic: true }
    }

    fn parse(text: &str, development: bool) -> Settings {
        let mut settings = Settings::defaults(development);
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            match name.trim() {
                "channel" => {
                    if let Some(channel) = Channel::from_name(value.trim()).filter(|channel| Channel::offered(development).contains(channel)) {
                        settings.channel = channel;
                    }
                }
                "source" => {
                    if let Ok(source) = channel::normalize_source(value) {
                        settings.source = source;
                    }
                }
                "automatic" => settings.automatic = value.trim() != "0",
                _ => {}
            }
        }
        settings
    }

    fn format(&self) -> String {
        format!("channel={}\nsource={}\nautomatic={}\n", self.channel.name(), self.source, u8::from(self.automatic))
    }
}

#[derive(Debug, PartialEq)]
pub struct Report {
    pub current: String,
    pub latest: String,
    pub title: String,
    pub summary: String,
    pub url: String,
}

fn compose(current: Option<&str>, offer: Option<&Offer>, hold: Option<&Hold>, channel: Channel) -> Report {
    let running = current.unwrap_or(os_release::UNKNOWN).to_string();
    let quiet = Report { current: running.clone(), latest: running, title: DEFAULT_TITLE.into(), summary: String::new(), url: String::new() };
    let Some(offer) = offer else {
        return quiet;
    };
    let title = if offer.title.is_empty() { format!("{DEFAULT_TITLE} {}", offer.version) } else { offer.title.clone() };
    match channel::judge(current, offer, hold, channel) {
        Verdict::Offered => Report { latest: offer.version.clone(), title, summary: offer.notes.clone(), url: offer.release_url.clone(), ..quiet },
        Verdict::UpToDate => Report { title, summary: offer.notes.clone(), url: offer.release_url.clone(), ..quiet },
        Verdict::Refused(reason) => Report { summary: reason, ..quiet },
    }
}

fn random_fraction() -> f64 {
    let mut bytes = [0u8; 8];
    let read = File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes));
    let value = if read.is_ok() { u64::from_le_bytes(bytes) } else { clock::now() as u64 };
    (value % 1_000_000) as f64 / 1_000_000.0
}

fn jittered(base: Duration, jitter: Duration) -> Duration {
    base.saturating_sub(jitter) + jitter.mul_f64(2.0 * random_fraction())
}

fn read_hold() -> Option<Hold> {
    fs::read_to_string(HOLD_FILE).ok().and_then(|text| channel::parse_hold(&text))
}

struct State {
    settings: Settings,
    hold: Option<Hold>,
    offer: Option<Offer>,
    generation: u64,
    manual: bool,
    next: Option<Instant>,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    store: Mutex<()>,
    changes: AtomicU64,
}

struct Job {
    generation: u64,
    channel: Channel,
    source: String,
}

#[derive(Clone)]
pub struct Update {
    shared: Arc<Shared>,
}

impl Update {
    pub fn load() -> Self {
        let development = os_release::development();
        let settings = fs::read_to_string(SETTINGS_FILE).map_or_else(|_| Settings::defaults(development), |text| Settings::parse(&text, development));
        let next = settings.automatic.then(|| Instant::now() + START_JITTER.mul_f64(random_fraction()));
        Update {
            shared: Arc::new(Shared {
                state: Mutex::new(State { settings, hold: read_hold(), offer: None, generation: 0, manual: false, next }),
                wake: Condvar::new(),
                store: Mutex::new(()),
                changes: AtomicU64::new(0),
            }),
        }
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }

    pub fn settings(&self) -> Settings {
        self.shared.state.lock().unwrap().settings.clone()
    }

    pub fn channels(&self) -> Vec<Channel> {
        Channel::offered(os_release::development())
    }

    pub fn report(&self) -> Report {
        let state = self.shared.state.lock().unwrap();
        compose(os_release::version(), state.offer.as_ref(), state.hold.as_ref(), state.settings.channel)
    }

    fn changed(&self) {
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
        self.shared.wake.notify_all();
    }

    fn store(&self, change: impl FnOnce(&mut Settings)) {
        let _store = self.shared.store.lock().unwrap();
        let mut settings = self.settings();
        let before = settings.clone();
        change(&mut settings);
        if settings == before {
            self.changed();
            return;
        }
        if !storage::ready() {
            crate::log_warning!("update: cannot store the update settings while /data is not ready");
            self.changed();
            return;
        }
        if let Err(error) = storage::write_durably(SETTINGS_FILE, settings.format().as_bytes()) {
            crate::log_warning!("update: cannot store the update settings: {error}");
            self.changed();
            return;
        }
        let mut state = self.shared.state.lock().unwrap();
        if settings.channel != before.channel || settings.source != before.source {
            state.offer = None;
            state.generation += 1;
            if settings.automatic {
                state.next = Some(Instant::now());
            }
        }
        if settings.automatic != before.automatic {
            state.next = settings.automatic.then(|| Instant::now() + START_JITTER.mul_f64(random_fraction()));
        }
        state.settings = settings;
        drop(state);
        self.changed();
    }

    pub fn set_channel(&self, label: &str) {
        let channel = Channel::from_label(label).filter(|channel| self.channels().contains(channel));
        self.store(|settings| {
            if let Some(channel) = channel {
                settings.channel = channel;
            }
        });
    }

    pub fn set_source(&self, text: &str) {
        let source = if text.trim().is_empty() { Ok(DEFAULT_SOURCE.to_string()) } else { channel::normalize_source(text) };
        if let Err(reason) = &source {
            crate::log_warning!("update: {reason}, keeping the previous source");
        }
        self.store(|settings| {
            if let Ok(source) = source {
                settings.source = source;
            }
        });
    }

    pub fn set_automatic(&self, automatic: bool) {
        self.store(|settings| settings.automatic = automatic);
    }

    pub fn check_now(&self, release_hold: bool) {
        if release_hold {
            let _store = self.shared.store.lock().unwrap();
            if read_hold().is_some() {
                if !storage::ready() {
                    crate::log_warning!("update: cannot release the hold while /data is not ready");
                } else {
                    match storage::remove_durably(HOLD_FILE) {
                        Ok(()) => crate::log_info!("update: the hold is released"),
                        Err(error) => crate::log_warning!("update: cannot release the hold: {error}"),
                    }
                }
            }
        }
        let mut state = self.shared.state.lock().unwrap();
        state.manual = true;
        state.hold = read_hold();
        drop(state);
        self.changed();
    }

    fn next_job(&self) -> Job {
        let mut state = self.shared.state.lock().unwrap();
        loop {
            let now = Instant::now();
            let due = state.next.is_some_and(|next| next <= now);
            if due && !state.manual && !clock::system_known() {
                state.next = Some(now + CLOCK_WAIT);
                continue;
            }
            if state.manual || due {
                state.manual = false;
                state.next = None;
                return Job { generation: state.generation, channel: state.settings.channel, source: state.settings.source.clone() };
            }
            state = match state.next {
                Some(next) => self.shared.wake.wait_timeout(state, next - now).unwrap().0,
                None => self.shared.wake.wait(state).unwrap(),
            };
        }
    }

    fn finish(&self, job: Job, result: Result<Offer, String>) {
        let mut state = self.shared.state.lock().unwrap();
        state.hold = read_hold();
        if job.generation != state.generation {
            return;
        }
        let interval = match result {
            Ok(offer) => {
                crate::log_info!("update: the {} channel offers {}", job.channel.label(), offer.version);
                state.offer = Some(offer);
                jittered(CHECK_INTERVAL, CHECK_JITTER)
            }
            Err(reason) => {
                crate::log_warning!("update: the check failed, keeping the last result: {reason}");
                jittered(RETRY_INTERVAL, RETRY_INTERVAL / 6)
            }
        };
        if state.settings.automatic && state.next.is_none() {
            state.next = Some(Instant::now() + interval);
        }
        drop(state);
        self.changed();
    }
}

fn fetch(source: &str, channel: Channel) -> Result<Offer, String> {
    let url = format!("{source}/{}.json", channel.name());
    let protocol = format!("={}", channel::scheme(source));
    let arguments = [
        "-q",
        "--silent",
        "--globoff",
        "--fail",
        "--location",
        "--max-redirs",
        "5",
        "--proto",
        &protocol,
        "--proto-redir",
        &protocol,
        "--max-filesize",
        CHANNEL_FILE_LIMIT,
        "--connect-timeout",
        "15",
        "--max-time",
        "45",
        &url,
    ];
    let body = command::output("curl", &arguments, FETCH_LIMIT).ok_or_else(|| format!("cannot fetch {url}"))?;
    channel::parse(&body, channel)
}

pub fn run(update: Update) {
    loop {
        let job = update.next_job();
        let result = fetch(&job.source, job.channel);
        update.finish(job, result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(version: &str) -> Offer {
        Offer {
            version: version.into(),
            min_version: None,
            bundle: "wallview.raucb".into(),
            size: 1,
            sha256: "0".repeat(64),
            title: String::new(),
            release_url: "https://example.com/release".into(),
            notes: "Notes.".into(),
        }
    }

    #[test]
    fn settings_fall_back_to_the_variant_defaults() {
        assert_eq!(Settings::parse("", true), Settings { channel: Channel::Dev, source: DEFAULT_SOURCE.into(), automatic: true });
        assert_eq!(Settings::parse("channel=dev\n", false).channel, Channel::Stable);
        let stored = Settings { channel: Channel::Beta, source: "http://192.0.2.10:8080".into(), automatic: false };
        assert_eq!(Settings::parse(&stored.format(), false), stored);
        assert_eq!(Settings::parse("source=http://nas.local\n", false).source, DEFAULT_SOURCE);
    }

    #[test]
    fn the_entity_reports_the_running_version_unless_an_update_is_offered() {
        let quiet = compose(Some("2026.12.0"), None, None, Channel::Stable);
        assert_eq!((quiet.current.as_str(), quiet.latest.as_str(), quiet.title.as_str()), ("2026.12.0", "2026.12.0", "WallView OS"));
        let offered = compose(Some("2026.12.0"), Some(&offer("2026.12.1")), None, Channel::Stable);
        assert_eq!(offered.latest, "2026.12.1");
        assert_eq!(offered.title, "WallView OS 2026.12.1");
        assert_eq!(offered.summary, "Notes.");
        assert_eq!(offered.url, "https://example.com/release");
        let current = compose(Some("2026.12.1"), Some(&offer("2026.12.1")), None, Channel::Stable);
        assert_eq!((current.latest.as_str(), current.summary.as_str()), ("2026.12.1", "Notes."));
        let held = Hold { version: "2026.12.1".into(), reason: "it failed its trial on this panel".into() };
        let refused = compose(Some("2026.12.0"), Some(&offer("2026.12.1")), Some(&held), Channel::Stable);
        assert_eq!(refused.latest, "2026.12.0");
        assert!(refused.summary.contains("held"));
        assert_eq!(refused.url, "");
        let unknown = compose(None, Some(&offer("2026.12.1")), None, Channel::Stable);
        assert_eq!((unknown.current.as_str(), unknown.latest.as_str()), ("unknown", "unknown"));
    }

    #[test]
    fn jitter_stays_around_the_interval() {
        for _ in 0..100 {
            let interval = jittered(CHECK_INTERVAL, CHECK_JITTER);
            assert!(interval >= CHECK_INTERVAL - CHECK_JITTER && interval <= CHECK_INTERVAL + CHECK_JITTER);
        }
    }
}
