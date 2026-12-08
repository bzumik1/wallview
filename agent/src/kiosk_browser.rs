use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::clock;
use crate::kiosk::{self, Running};
use crate::storage;
use crate::update::{self, outcome::Status};

const SETTING_FILE: &str = "/data/wallview/browser";
const WEBKIT_THIS_BOOT: &str = "/run/wallview/kiosk-webkit";
const PENDING: &str = "/run/wallview/kiosk-switch";
const BOOT_COMPLETE: &str = "/run/wallview/boot-complete";
const KIOSK_SERVICE: &str = "/etc/init.d/S99wallview-kiosk";
const CMDLINE: &str = "/proc/cmdline";
const SWITCH_INTERVAL: Duration = Duration::from_secs(60);
const NOTICE_SHOWN: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_secs(5);
const REASON_LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browser {
    Chromium,
    WebKit,
}

impl Browser {
    pub const ALL: [Browser; 2] = [Browser::Chromium, Browser::WebKit];

    pub fn label(self) -> &'static str {
        match self {
            Browser::Chromium => "Chromium",
            Browser::WebKit => "WebKit",
        }
    }

    fn setting(self) -> &'static str {
        match self {
            Browser::Chromium => kiosk::CHROMIUM,
            Browser::WebKit => "webkit",
        }
    }

    fn from_label(label: &str) -> Option<Browser> {
        Browser::ALL.into_iter().find(|browser| browser.label() == label)
    }

    fn from_setting(text: &str) -> Option<Browser> {
        Browser::ALL.into_iter().find(|browser| browser.setting() == text.trim_end_matches('\n'))
    }
}

fn configured_in(text: Option<&str>) -> Browser {
    match text.map(|text| text.trim_end_matches('\n')) {
        Some(kiosk::CHROMIUM) => Browser::Chromium,
        _ => Browser::WebKit,
    }
}

fn configured() -> Browser {
    configured_in(fs::read_to_string(SETTING_FILE).ok().as_deref())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    target: Browser,
    age: Option<Duration>,
}

fn pending_record(target: Browser, uptime: f64) -> String {
    format!("{} {}\n", target.setting(), uptime as u64)
}

fn parse_pending(text: &str, uptime: f64) -> Option<Pending> {
    let mut words = text.split_whitespace();
    let target = Browser::from_setting(words.next()?)?;
    let age = words.next().and_then(|at| at.parse::<u64>().ok()).map(|at| uptime - at as f64).filter(|age| *age >= 0.0).map(Duration::from_secs_f64);
    Some(Pending { target, age })
}

fn read_pending() -> Option<Pending> {
    parse_pending(&fs::read_to_string(PENDING).ok()?, clock::uptime())
}

fn restore_pending(previous: Option<Vec<u8>>) {
    match previous {
        Some(record) => {
            if let Err(error) = storage::write_durably(PENDING, &record) {
                crate::log_warning!("kiosk browser: cannot restore {PENDING}: {error}");
            }
        }
        None => clear_pending(),
    }
}

fn clear_pending() {
    match fs::remove_file(PENDING) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => crate::log_warning!("kiosk browser: cannot remove {PENDING}: {error}"),
        _ => {}
    }
}

#[derive(Debug)]
struct Seen {
    running: Running,
    configured: Browser,
    marker: Option<String>,
    pending: Option<Pending>,
}

impl Seen {
    fn now() -> Seen {
        Seen { running: kiosk::running(), configured: configured(), marker: fs::read_to_string(WEBKIT_THIS_BOOT).ok(), pending: read_pending() }
    }
}

#[derive(Debug, Default)]
struct State {
    in_flight: Option<Browser>,
    last_switch: Option<Instant>,
    notice: Option<(String, Instant)>,
}

#[derive(Debug, PartialEq)]
enum Start {
    Unchanged,
    Refused(String),
    Begin,
}

impl State {
    fn settled(&self, mut seen: Seen) -> Seen {
        if self.in_flight.is_none() && seen.pending.is_some_and(|pending| settles(pending, &seen)) {
            clear_pending();
            seen.pending = None;
        }
        seen
    }

    fn owed(&self, seen: &Seen) -> Option<Browser> {
        seen.pending.filter(|_| self.in_flight.is_none()).map(|pending| pending.target)
    }

    fn since_last(&self, pending: Option<Pending>, now: Instant) -> Option<Duration> {
        self.last_switch.map(|last| now.saturating_duration_since(last)).into_iter().chain(pending.and_then(|pending| pending.age)).min()
    }

    fn begin(&mut self, target: Browser, configured: Browser, retry: bool, since_last: Option<Duration>) -> Start {
        if self.in_flight.is_some() {
            return Start::Refused("another switch is running".into());
        }
        if target == configured && !retry {
            return Start::Unchanged;
        }
        if let Some(wait) = since_last.map(|since| SWITCH_INTERVAL.saturating_sub(since)).filter(|wait| !wait.is_zero()) {
            return Start::Refused(format!("wait {} s", wait.as_secs_f64().ceil() as u64));
        }
        self.in_flight = Some(target);
        self.notice = None;
        Start::Begin
    }

    fn notice(&self, now: Instant) -> Option<&str> {
        self.notice.as_ref().filter(|(_, since)| now.saturating_duration_since(*since) < NOTICE_SHOWN).map(|(text, _)| text.as_str())
    }
}

fn gate(boot_complete: bool, storage_ready: bool, cmdline: Option<&str>, status: impl FnOnce() -> Option<Status>) -> Result<(), &'static str> {
    if !boot_complete {
        return Err("panel is still starting");
    }
    if !storage_ready {
        return Err("settings storage not ready");
    }
    let cmdline = cmdline.ok_or("A/B state unknown")?;
    if !cmdline.split_whitespace().any(|word| word.starts_with("rauc.slot=")) {
        return Ok(());
    }
    let status = status().ok_or("A/B state unknown")?;
    let booted = status.booted.filter(|_| status.valid).ok_or("A/B state unknown")?;
    match status.slot(booted).status.as_str() {
        "good" => Ok(()),
        "trial" => Err("update on trial"),
        _ => Err("A/B state unknown"),
    }
}

fn marker_reason(text: &str) -> String {
    let reason: String = text.lines().next().unwrap_or("").chars().filter(|char| !char.is_control()).take(REASON_LIMIT).collect();
    if reason.trim().is_empty() {
        "unknown".into()
    } else {
        reason.trim().into()
    }
}

fn runs(running: Running, browser: Browser) -> bool {
    match running {
        Running::Chromium(_) => browser == Browser::Chromium,
        Running::WebKit => browser == Browser::WebKit,
        Running::Neither => false,
    }
}

fn settles(pending: Pending, seen: &Seen) -> bool {
    runs(seen.running, pending.target) || pending.target != seen.configured
}

fn retry_possible(owed: Option<Browser>, seen: &Seen) -> bool {
    !runs(seen.running, seen.configured) && (owed == Some(seen.configured) || (seen.configured == Browser::Chromium && seen.marker.is_some()))
}

fn select_state(notice: Option<&str>, owed: Option<Browser>, seen: &Seen) -> Option<Browser> {
    (notice.is_some() || !retry_possible(owed, seen)).then_some(seen.configured)
}

fn engine_text(notice: Option<&str>, in_flight: Option<Browser>, owed: Option<Browser>, seen: &Seen) -> String {
    if let Some(notice) = notice {
        return notice.into();
    }
    if let Some(target) = in_flight {
        return format!("Switching to {}", target.label());
    }
    if owed == Some(seen.configured) && seen.marker.is_none() && !runs(seen.running, seen.configured) {
        return format!("Switch to {} not done, choose it again", seen.configured.label());
    }
    match seen.running {
        Running::Chromium(_) => Browser::Chromium.label().into(),
        Running::Neither => "Not running".into(),
        Running::WebKit if seen.configured == Browser::WebKit => "WebKit (selected)".into(),
        Running::WebKit => match seen.marker.as_deref() {
            Some(text) => format!("WebKit for this boot: {}", marker_reason(text)),
            None => "WebKit: Chromium not available".into(),
        },
    }
}

#[derive(Clone, Default)]
pub struct KioskBrowser {
    state: Arc<Mutex<State>>,
    changes: Arc<AtomicU64>,
}

impl KioskBrowser {
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    fn changed(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
    }

    pub fn view(&self) -> (Option<Browser>, String) {
        let state = self.state.lock().unwrap();
        let seen = state.settled(Seen::now());
        let owed = state.owed(&seen);
        let notice = state.notice(Instant::now());
        (select_state(notice, owed, &seen), engine_text(notice, state.in_flight, owed, &seen))
    }

    pub fn select(&self, label: &str, keyed: bool) {
        match Browser::from_label(label) {
            Some(_) if !keyed => self.refuse("panel not adopted"),
            Some(target) => self.start(target),
            None => {}
        }
        self.changed();
    }

    fn start(&self, target: Browser) {
        let start = {
            let mut state = self.state.lock().unwrap();
            let seen = state.settled(Seen::now());
            let retry = retry_possible(state.owed(&seen), &seen);
            let since_last = state.since_last(seen.pending, Instant::now());
            state.begin(target, seen.configured, retry, since_last)
        };
        match start {
            Start::Unchanged => {}
            Start::Refused(reason) => self.refuse(&reason),
            Start::Begin => {
                let browser = self.clone();
                if let Err(error) = thread::Builder::new().name("kiosk-browser".into()).spawn(move || browser.switch(target)) {
                    crate::log_warning!("kiosk browser: cannot start the switch: {error}");
                    self.state.lock().unwrap().in_flight = None;
                    self.refuse("cannot start the switch");
                }
            }
        }
    }

    fn refuse(&self, reason: &str) {
        crate::log_notice!("kiosk browser: switch refused: {reason}");
        let mut state = self.state.lock().unwrap();
        state.notice = Some((format!("switch refused: {reason}"), Instant::now()));
    }

    fn switch(&self, target: Browser) {
        let restarted = match self.store(target) {
            Ok(()) => Some(restart_kiosk()),
            Err(reason) => {
                self.refuse(&reason);
                None
            }
        };
        {
            let mut state = self.state.lock().unwrap();
            state.in_flight = None;
            match restarted {
                Some(true) => {
                    clear_pending();
                    state.notice = None;
                }
                Some(false) => {
                    state.notice = Some(("switch failed: kiosk restart failed".into(), Instant::now()));
                }
                None => {}
            }
        }
        self.changed();
        if restarted.is_some() {
            thread::sleep(SETTLE);
            self.changed();
        }
    }

    fn store(&self, target: Browser) -> Result<(), String> {
        let cmdline = fs::read_to_string(CMDLINE).map_err(|error| crate::log_warning!("kiosk browser: cannot read {CMDLINE}: {error}")).ok();
        gate(Path::new(BOOT_COMPLETE).exists(), storage::ready(), cmdline.as_deref(), update::read_status)?;
        let previous = fs::read(PENDING).ok();
        storage::write_durably(PENDING, pending_record(target, clock::uptime()).as_bytes()).map_err(|error| {
            crate::log_warning!("kiosk browser: cannot write {PENDING}: {error}");
            "cannot record the switch".to_string()
        })?;
        storage::write_durably(SETTING_FILE, format!("{}\n", target.setting()).as_bytes()).map_err(|error| {
            crate::log_warning!("kiosk browser: cannot store {SETTING_FILE}: {error}");
            restore_pending(previous);
            "cannot store the setting".to_string()
        })?;
        self.state.lock().unwrap().last_switch = Some(Instant::now());
        if target == Browser::Chromium {
            match fs::remove_file(WEBKIT_THIS_BOOT) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => crate::log_warning!("kiosk browser: cannot remove {WEBKIT_THIS_BOOT}: {error}"),
                _ => {}
            }
        }
        crate::log_notice!("kiosk browser: switching to {}", target.label());
        Ok(())
    }
}

fn restart_kiosk() -> bool {
    let status = Command::new(KIOSK_SERVICE)
        .arg("restart")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .process_group(0)
        .status();
    match status {
        Ok(status) if status.success() => true,
        Ok(status) => {
            crate::log_warning!("kiosk browser: {KIOSK_SERVICE} restart failed ({status})");
            false
        }
        Err(error) => {
            crate::log_warning!("kiosk browser: cannot run {KIOSK_SERVICE} restart: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exactly_chromium_selects_chromium_until_the_default_changes() {
        assert_eq!(configured_in(Some("chromium")), Browser::Chromium);
        assert_eq!(configured_in(Some("chromium\n\n")), Browser::Chromium);
        for text in [None, Some(""), Some("webkit\n"), Some("cog\n"), Some(" chromium\n"), Some("chromium \n"), Some("Chromium\n"), Some("chromium\r\n")] {
            assert_eq!(configured_in(text), Browser::WebKit, "{text:?}");
        }
    }

    #[test]
    fn labels_round_trip_and_settings_are_the_kiosk_file_words() {
        for browser in Browser::ALL {
            assert_eq!(Browser::from_label(browser.label()), Some(browser));
            assert_eq!(configured_in(Some(&format!("{}\n", browser.setting()))), browser);
        }
        assert_eq!(Browser::from_label("chromium"), None);
        assert_eq!(Browser::from_setting("chromium\n"), Some(Browser::Chromium));
        assert_eq!(Browser::from_setting("webkit"), Some(Browser::WebKit));
        assert_eq!(Browser::from_setting("cog\n"), None);
        assert_eq!(Browser::from_setting(""), None);
    }

    #[test]
    fn a_switch_needs_a_change_no_switch_in_flight_and_a_minute_since_the_last() {
        let now = Instant::now();
        let mut state = State { notice: Some(("switch refused: panel is still starting".into(), now)), ..State::default() };
        assert_eq!(state.begin(Browser::WebKit, Browser::WebKit, false, None), Start::Unchanged);
        assert_eq!(state.begin(Browser::Chromium, Browser::WebKit, false, None), Start::Begin);
        assert_eq!(state.in_flight, Some(Browser::Chromium));
        assert_eq!(state.notice, None);
        assert_eq!(state.begin(Browser::WebKit, Browser::Chromium, false, None), Start::Refused("another switch is running".into()));
        state.in_flight = None;
        assert_eq!(state.begin(Browser::Chromium, Browser::Chromium, false, Some(Duration::ZERO)), Start::Unchanged);
        assert_eq!(state.begin(Browser::WebKit, Browser::Chromium, false, Some(Duration::from_millis(20_500))), Start::Refused("wait 40 s".into()));
        assert_eq!(state.in_flight, None);
        assert_eq!(state.begin(Browser::WebKit, Browser::Chromium, false, Some(SWITCH_INTERVAL)), Start::Begin);
    }

    #[test]
    fn the_last_switch_is_the_later_of_the_remembered_one_and_the_pending_file() {
        let now = Instant::now();
        let pending = |seconds| Some(Pending { target: Browser::Chromium, age: Some(Duration::from_secs(seconds)) });
        assert_eq!(State::default().since_last(None, now), None);
        assert_eq!(State::default().since_last(pending(25), now), Some(Duration::from_secs(25)));
        let state = State { last_switch: Some(now), ..State::default() };
        assert_eq!(state.since_last(None, now + Duration::from_secs(10)), Some(Duration::from_secs(10)));
        assert_eq!(state.since_last(pending(25), now + Duration::from_secs(10)), Some(Duration::from_secs(10)));
        assert_eq!(state.since_last(pending(5), now + Duration::from_secs(10)), Some(Duration::from_secs(5)));
        assert_eq!(state.since_last(Some(Pending { target: Browser::Chromium, age: None }), now + Duration::from_secs(10)), Some(Duration::from_secs(10)));
    }

    #[test]
    fn the_pending_record_holds_the_engine_and_the_boot_time_of_the_switch() {
        assert_eq!(pending_record(Browser::Chromium, 1234.75), "chromium 1234\n");
        assert_eq!(parse_pending(&pending_record(Browser::WebKit, 100.2), 130.5), Some(Pending { target: Browser::WebKit, age: Some(Duration::from_secs_f64(30.5)) }));
        assert_eq!(parse_pending("chromium 200\n", 100.0), Some(Pending { target: Browser::Chromium, age: None }));
        assert_eq!(parse_pending("chromium\n", 100.0), Some(Pending { target: Browser::Chromium, age: None }));
        assert_eq!(parse_pending("chromium soon\n", 100.0), Some(Pending { target: Browser::Chromium, age: None }));
        assert_eq!(parse_pending("cog 50\n", 100.0), None);
        assert_eq!(parse_pending("", 100.0), None);
    }

    fn seen(running: Running, configured: Browser, marker: Option<&str>) -> Seen {
        Seen { running, configured, marker: marker.map(str::to_string), pending: None }
    }

    #[test]
    fn a_retry_is_possible_while_the_configured_engine_does_not_run_after_a_fallback_or_a_failed_restart() {
        let chromium = Some(Browser::Chromium);
        assert!(retry_possible(None, &seen(Running::WebKit, Browser::Chromium, Some("failing\n"))));
        assert!(retry_possible(None, &seen(Running::Neither, Browser::Chromium, Some("tree\n"))));
        assert!(!retry_possible(None, &seen(Running::Chromium(7), Browser::Chromium, Some("failing\n"))));
        assert!(!retry_possible(None, &seen(Running::WebKit, Browser::WebKit, Some("failing\n"))));
        assert!(!retry_possible(None, &seen(Running::WebKit, Browser::Chromium, None)));
        assert!(retry_possible(chromium, &seen(Running::WebKit, Browser::Chromium, None)));
        assert!(!retry_possible(chromium, &seen(Running::WebKit, Browser::WebKit, None)));
        assert!(retry_possible(Some(Browser::WebKit), &seen(Running::Chromium(7), Browser::WebKit, None)));
    }

    #[test]
    fn a_pending_switch_settles_once_its_engine_runs_or_another_is_configured() {
        let chromium = Pending { target: Browser::Chromium, age: None };
        assert!(!settles(chromium, &seen(Running::WebKit, Browser::Chromium, None)));
        assert!(!settles(chromium, &seen(Running::Neither, Browser::Chromium, None)));
        assert!(settles(chromium, &seen(Running::Chromium(7), Browser::Chromium, None)));
        assert!(settles(chromium, &seen(Running::WebKit, Browser::WebKit, None)));
        assert!(settles(chromium, &seen(Running::Neither, Browser::WebKit, None)));
    }

    #[test]
    fn a_pending_switch_is_owed_unless_a_switch_runs() {
        let pending = Seen { pending: Some(Pending { target: Browser::Chromium, age: Some(Duration::ZERO) }), ..seen(Running::WebKit, Browser::Chromium, None) };
        assert_eq!(State::default().owed(&pending), Some(Browser::Chromium));
        assert_eq!(State { in_flight: Some(Browser::Chromium), ..State::default() }.owed(&pending), None);
        assert_eq!(State::default().owed(&seen(Running::WebKit, Browser::Chromium, None)), None);
    }

    #[test]
    fn the_select_shows_the_stored_engine_unless_a_retry_is_possible_and_no_notice_shows() {
        let chromium = Some(Browser::Chromium);
        let fallback = seen(Running::WebKit, Browser::Chromium, Some("failing\n"));
        assert_eq!(select_state(None, None, &fallback), None);
        assert_eq!(select_state(Some("switch refused: wait 31 s"), None, &fallback), chromium);
        assert_eq!(select_state(None, chromium, &seen(Running::WebKit, Browser::Chromium, None)), None);
        assert_eq!(select_state(Some("switch failed: kiosk restart failed"), chromium, &seen(Running::WebKit, Browser::Chromium, None)), chromium);
        assert_eq!(select_state(None, None, &seen(Running::WebKit, Browser::WebKit, None)), Some(Browser::WebKit));
        assert_eq!(select_state(None, chromium, &seen(Running::Chromium(7), Browser::Chromium, None)), chromium);
    }

    #[test]
    fn a_possible_retry_lets_the_configured_choice_run_again() {
        assert_eq!(State::default().begin(Browser::Chromium, Browser::Chromium, true, None), Start::Begin);
        assert_eq!(State::default().begin(Browser::Chromium, Browser::Chromium, false, None), Start::Unchanged);
    }

    #[test]
    fn notices_show_for_thirty_seconds() {
        let now = Instant::now();
        let state = State { notice: Some(("switch refused: update on trial".into(), now)), ..State::default() };
        assert_eq!(state.notice(now + Duration::from_secs(29)), Some("switch refused: update on trial"));
        assert_eq!(state.notice(now + NOTICE_SHOWN), None);
    }

    fn status(text: &str) -> impl FnOnce() -> Option<Status> + '_ {
        move || Some(Status::parse(text))
    }

    #[test]
    fn a_switch_is_allowed_on_legacy_panels_and_on_a_good_booted_slot_only() {
        let unused = || -> Option<Status> { panic!("the A/B state is not read") };
        let ab = Some("console=ttyS2 root=/dev/mmcblk0p5 rauc.slot=A");
        assert_eq!(gate(false, true, Some("root=/dev/mmcblk0p5"), unused), Err("panel is still starting"));
        assert_eq!(gate(true, false, Some("root=/dev/mmcblk0p5"), unused), Err("settings storage not ready"));
        assert_eq!(gate(true, true, Some("root=/dev/mmcblk0p5 wallview.slot=primary"), unused), Ok(()));
        assert_eq!(gate(true, true, ab, status("booted=A\nrecord=valid\nprimary=A\nslot_a_status=good\nslot_b_status=good\n")), Ok(()));
        assert_eq!(gate(true, true, ab, status("booted=A\nrecord=valid\nprimary=B\nslot_a_status=good\nslot_b_status=good\n")), Ok(()));
        assert_eq!(gate(true, true, ab, status("booted=A\nrecord=valid\nprimary=A\nslot_a_status=trial\n")), Err("update on trial"));
        assert_eq!(gate(true, true, ab, status("booted=B\nrecord=valid\nslot_a_status=good\nslot_b_status=bad\n")), Err("A/B state unknown"));
        assert_eq!(gate(true, true, ab, status("booted=A\nrecord=invalid\nslot_a_status=good\n")), Err("A/B state unknown"));
        assert_eq!(gate(true, true, ab, status("booted=none\nrecord=valid\nslot_a_status=good\n")), Err("A/B state unknown"));
        assert_eq!(gate(true, true, ab, || None), Err("A/B state unknown"));
        assert_eq!(gate(true, true, None, unused), Err("A/B state unknown"));
    }

    #[test]
    fn the_engine_sensor_names_the_running_engine_and_why() {
        let text = |notice, in_flight, running, configured, marker| engine_text(notice, in_flight, None, &seen(running, configured, marker));
        assert_eq!(text(Some("switch refused: update on trial"), Some(Browser::WebKit), Running::Chromium(7), Browser::Chromium, None), "switch refused: update on trial");
        assert_eq!(text(None, Some(Browser::Chromium), Running::WebKit, Browser::Chromium, None), "Switching to Chromium");
        assert_eq!(text(None, None, Running::Chromium(7), Browser::WebKit, None), "Chromium");
        assert_eq!(text(None, None, Running::Neither, Browser::Chromium, Some("tree\n")), "Not running");
        assert_eq!(text(None, None, Running::WebKit, Browser::WebKit, Some("failing\n")), "WebKit (selected)");
        assert_eq!(text(None, None, Running::WebKit, Browser::Chromium, Some("userdata\n")), "WebKit for this boot: userdata");
        assert_eq!(text(None, None, Running::WebKit, Browser::Chromium, Some("")), "WebKit for this boot: unknown");
        assert_eq!(text(None, None, Running::WebKit, Browser::Chromium, None), "WebKit: Chromium not available");
        let owed = Some(Browser::Chromium);
        assert_eq!(engine_text(None, None, owed, &seen(Running::WebKit, Browser::Chromium, None)), "Switch to Chromium not done, choose it again");
        assert_eq!(engine_text(None, None, owed, &seen(Running::Neither, Browser::Chromium, None)), "Switch to Chromium not done, choose it again");
        assert_eq!(engine_text(None, None, owed, &seen(Running::Chromium(7), Browser::Chromium, None)), "Chromium");
        assert_eq!(engine_text(None, None, owed, &seen(Running::WebKit, Browser::Chromium, Some("display\n"))), "WebKit for this boot: display");
        assert_eq!(engine_text(None, None, owed, &seen(Running::WebKit, Browser::WebKit, None)), "WebKit (selected)");
        assert_eq!(engine_text(None, Some(Browser::Chromium), owed, &seen(Running::WebKit, Browser::Chromium, None)), "Switching to Chromium");
    }

    #[test]
    fn the_marker_reason_is_one_short_printable_line() {
        assert_eq!(marker_reason("display\nmore\n"), "display");
        assert_eq!(marker_reason(" \u{1b}[31m\n"), "[31m");
        assert_eq!(marker_reason(&"x".repeat(300)).len(), REASON_LIMIT);
        assert_eq!(marker_reason("\n"), "unknown");
    }
}
