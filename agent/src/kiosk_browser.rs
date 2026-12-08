use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::kiosk::{self, Running};
use crate::storage;
use crate::update::{self, outcome::Status};

const SETTING_FILE: &str = "/data/wallview/browser";
const WEBKIT_THIS_BOOT: &str = "/run/wallview/kiosk-webkit";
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
}

fn configured_in(text: Option<&str>) -> Browser {
    match text.map(|text| text.trim_end_matches('\n')) {
        Some(kiosk::CHROMIUM) => Browser::Chromium,
        _ => Browser::WebKit,
    }
}

pub fn configured() -> Browser {
    configured_in(fs::read_to_string(SETTING_FILE).ok().as_deref())
}

#[derive(Debug, Default)]
struct State {
    in_flight: Option<Browser>,
    owed: Option<Browser>,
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
    fn begin(&mut self, target: Browser, configured: Browser, webkit_this_boot: bool, now: Instant) -> Start {
        if self.in_flight.is_some() {
            return Start::Refused("another switch is running".into());
        }
        let retry = self.owed == Some(target) || (target == Browser::Chromium && webkit_this_boot);
        if target == configured && !retry {
            return Start::Unchanged;
        }
        if let Some(wait) = self.last_switch.map(|last| SWITCH_INTERVAL.saturating_sub(now.saturating_duration_since(last))).filter(|wait| !wait.is_zero()) {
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

fn gate(boot_complete: bool, storage_ready: bool, cmdline: &str, status: impl FnOnce() -> Option<Status>) -> Result<(), &'static str> {
    if !boot_complete {
        return Err("panel is still starting");
    }
    if !storage_ready {
        return Err("settings storage not ready");
    }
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

fn engine_text(notice: Option<&str>, in_flight: Option<Browser>, owed: Option<Browser>, running: Running, configured: Browser, marker: Option<&str>) -> String {
    if let Some(notice) = notice {
        return notice.into();
    }
    if let Some(target) = in_flight {
        return format!("Switching to {}", target.label());
    }
    if let Some(target) = owed.filter(|target| !runs(running, *target)) {
        return format!("Switch to {} not done, choose it again", target.label());
    }
    match running {
        Running::Chromium(_) => Browser::Chromium.label().into(),
        Running::Neither => "Not running".into(),
        Running::WebKit if configured == Browser::WebKit => "WebKit (selected)".into(),
        Running::WebKit => match marker {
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

    pub fn engine(&self) -> String {
        let (notice, in_flight, owed) = {
            let state = self.state.lock().unwrap();
            (state.notice(Instant::now()).map(str::to_string), state.in_flight, state.owed)
        };
        let marker = fs::read_to_string(WEBKIT_THIS_BOOT).ok();
        engine_text(notice.as_deref(), in_flight, owed, kiosk::running(), configured(), marker.as_deref())
    }

    pub fn select(&self, label: &str) {
        if let Some(target) = Browser::from_label(label) {
            let configured = configured();
            let webkit_this_boot = Path::new(WEBKIT_THIS_BOOT).exists();
            let start = self.state.lock().unwrap().begin(target, configured, webkit_this_boot, Instant::now());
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
        self.changed();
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
                    state.owed = None;
                    state.notice = None;
                }
                Some(false) => {
                    state.owed = Some(target);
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
        let cmdline = fs::read_to_string(CMDLINE).unwrap_or_default();
        gate(Path::new(BOOT_COMPLETE).exists(), storage::ready(), &cmdline, update::read_status)?;
        storage::write_durably(SETTING_FILE, format!("{}\n", target.setting()).as_bytes()).map_err(|error| {
            crate::log_warning!("kiosk browser: cannot store {SETTING_FILE}: {error}");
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
    }

    #[test]
    fn a_switch_needs_a_change_no_switch_in_flight_and_a_minute_since_the_last() {
        let now = Instant::now();
        let mut state = State { notice: Some(("switch refused: panel is still starting".into(), now)), ..State::default() };
        assert_eq!(state.begin(Browser::WebKit, Browser::WebKit, false, now), Start::Unchanged);
        assert_eq!(state.begin(Browser::Chromium, Browser::WebKit, false, now), Start::Begin);
        assert_eq!(state.in_flight, Some(Browser::Chromium));
        assert_eq!(state.notice, None);
        assert_eq!(state.begin(Browser::WebKit, Browser::Chromium, false, now), Start::Refused("another switch is running".into()));
        state.in_flight = None;
        state.last_switch = Some(now);
        assert_eq!(state.begin(Browser::Chromium, Browser::Chromium, false, now), Start::Unchanged);
        assert_eq!(state.begin(Browser::WebKit, Browser::Chromium, false, now + Duration::from_millis(20_500)), Start::Refused("wait 40 s".into()));
        assert_eq!(state.in_flight, None);
        assert_eq!(state.begin(Browser::WebKit, Browser::Chromium, false, now + SWITCH_INTERVAL), Start::Begin);
    }

    #[test]
    fn choosing_chromium_again_retries_it_after_a_webkit_fallback() {
        let now = Instant::now();
        assert_eq!(State::default().begin(Browser::Chromium, Browser::Chromium, true, now), Start::Begin);
        assert_eq!(State::default().begin(Browser::WebKit, Browser::WebKit, true, now), Start::Unchanged);
    }

    #[test]
    fn a_failed_restart_lets_the_same_choice_run_again() {
        let now = Instant::now();
        let mut state = State { owed: Some(Browser::Chromium), ..State::default() };
        assert_eq!(state.begin(Browser::Chromium, Browser::Chromium, false, now), Start::Begin);
        let mut other = State { owed: Some(Browser::Chromium), ..State::default() };
        assert_eq!(other.begin(Browser::WebKit, Browser::WebKit, false, now), Start::Unchanged);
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
        let ab = "console=ttyS2 root=/dev/mmcblk0p5 rauc.slot=A";
        assert_eq!(gate(false, true, "root=/dev/mmcblk0p5", unused), Err("panel is still starting"));
        assert_eq!(gate(true, false, "root=/dev/mmcblk0p5", unused), Err("settings storage not ready"));
        assert_eq!(gate(true, true, "root=/dev/mmcblk0p5 wallview.slot=primary", unused), Ok(()));
        assert_eq!(gate(true, true, ab, status("booted=A\nrecord=valid\nprimary=A\nslot_a_status=good\nslot_b_status=good\n")), Ok(()));
        assert_eq!(gate(true, true, ab, status("booted=A\nrecord=valid\nprimary=B\nslot_a_status=good\nslot_b_status=good\n")), Ok(()));
        assert_eq!(gate(true, true, ab, status("booted=A\nrecord=valid\nprimary=A\nslot_a_status=trial\n")), Err("update on trial"));
        assert_eq!(gate(true, true, ab, status("booted=B\nrecord=valid\nslot_a_status=good\nslot_b_status=bad\n")), Err("A/B state unknown"));
        assert_eq!(gate(true, true, ab, status("booted=A\nrecord=invalid\nslot_a_status=good\n")), Err("A/B state unknown"));
        assert_eq!(gate(true, true, ab, status("booted=none\nrecord=valid\nslot_a_status=good\n")), Err("A/B state unknown"));
        assert_eq!(gate(true, true, ab, || None), Err("A/B state unknown"));
    }

    #[test]
    fn the_engine_sensor_names_the_running_engine_and_why() {
        let text = |notice, in_flight, running, configured, marker| engine_text(notice, in_flight, None, running, configured, marker);
        assert_eq!(text(Some("switch refused: update on trial"), Some(Browser::WebKit), Running::Chromium(7), Browser::Chromium, None), "switch refused: update on trial");
        assert_eq!(text(None, Some(Browser::Chromium), Running::WebKit, Browser::Chromium, None), "Switching to Chromium");
        assert_eq!(text(None, None, Running::Chromium(7), Browser::WebKit, None), "Chromium");
        assert_eq!(text(None, None, Running::Neither, Browser::Chromium, Some("tree\n")), "Not running");
        assert_eq!(text(None, None, Running::WebKit, Browser::WebKit, Some("failing\n")), "WebKit (selected)");
        assert_eq!(text(None, None, Running::WebKit, Browser::Chromium, Some("userdata\n")), "WebKit for this boot: userdata");
        assert_eq!(text(None, None, Running::WebKit, Browser::Chromium, Some("")), "WebKit for this boot: unknown");
        assert_eq!(text(None, None, Running::WebKit, Browser::Chromium, None), "WebKit: Chromium not available");
        let owed = Some(Browser::Chromium);
        assert_eq!(engine_text(None, None, owed, Running::WebKit, Browser::Chromium, None), "Switch to Chromium not done, choose it again");
        assert_eq!(engine_text(None, None, owed, Running::Neither, Browser::Chromium, None), "Switch to Chromium not done, choose it again");
        assert_eq!(engine_text(None, None, owed, Running::Chromium(7), Browser::Chromium, None), "Chromium");
        assert_eq!(engine_text(None, Some(Browser::Chromium), owed, Running::WebKit, Browser::Chromium, None), "Switching to Chromium");
    }

    #[test]
    fn the_marker_reason_is_one_short_printable_line() {
        assert_eq!(marker_reason("display\nmore\n"), "display");
        assert_eq!(marker_reason(" \u{1b}[31m\n"), "[31m");
        assert_eq!(marker_reason(&"x".repeat(300)).len(), REASON_LIMIT);
        assert_eq!(marker_reason("\n"), "unknown");
    }
}
