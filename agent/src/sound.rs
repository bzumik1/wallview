use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::storage;

const SETTINGS_FILE: &str = "/data/wallview/sound";
pub const MINIMUM_THRESHOLD: i32 = -90;
pub const MAXIMUM_THRESHOLD: i32 = -20;
pub const DEFAULT_THRESHOLD: i32 = -60;
pub const MINIMUM_HOLD: u32 = 5;
pub const MAXIMUM_HOLD: u32 = 3600;
pub const DEFAULT_HOLD: u32 = 120;
pub const WINDOW_BLOCKS: usize = 32;
pub const SPEAKER_HOLD_OFF: Duration = Duration::from_millis(500);
pub const PAIR_WITHIN: Duration = Duration::from_secs(5);
const BIG_CHANGE_DB: i32 = 3;
const SMALL_CHANGE_EVERY: Duration = Duration::from_secs(30);
const FULL_SCALE: f64 = 32_768.0;
const LOWEST_DBFS: i32 = -120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub threshold: i32,
    pub hold: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, threshold: DEFAULT_THRESHOLD, hold: DEFAULT_HOLD }
    }
}

fn parse_settings(text: &str) -> Settings {
    let mut settings = Settings::default();
    for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
        let value = value.trim();
        match name.trim() {
            "enabled" => settings.enabled = value == "on",
            "threshold" => settings.threshold = value.parse::<i32>().map_or(DEFAULT_THRESHOLD, clamp_threshold),
            "hold" => settings.hold = value.parse::<u32>().map_or(DEFAULT_HOLD, clamp_hold),
            _ => {}
        }
    }
    settings
}

fn format_settings(settings: &Settings) -> String {
    format!("enabled={}\nthreshold={}\nhold={}\n", if settings.enabled { "on" } else { "off" }, settings.threshold, settings.hold)
}

pub fn clamp_threshold(threshold: i32) -> i32 {
    threshold.clamp(MINIMUM_THRESHOLD, MAXIMUM_THRESHOLD)
}

pub fn clamp_hold(hold: u32) -> u32 {
    hold.clamp(MINIMUM_HOLD, MAXIMUM_HOLD)
}

pub fn dbfs(mean_square: f64) -> i32 {
    if mean_square <= 0.0 {
        return LOWEST_DBFS;
    }
    ((10.0 * (mean_square / (FULL_SCALE * FULL_SCALE)).log10()).round() as i32).max(LOWEST_DBFS)
}

#[derive(Default)]
struct Meter {
    open: bool,
    sum: f64,
    blocks: usize,
    level: Option<i32>,
    published: Option<(i32, Instant)>,
    present: Option<bool>,
    previous_loud: Option<Instant>,
    last_confirmed: Option<Instant>,
}

impl Meter {
    fn reset(&mut self) {
        let open = self.open;
        *self = Meter { open, ..Meter::default() };
    }

    fn restart_window(&mut self) {
        self.sum = 0.0;
        self.blocks = 0;
    }

    fn block(&mut self, now: Instant, mean_square: f64, settings: &Settings) -> bool {
        self.sum += mean_square;
        self.blocks += 1;
        if self.blocks < WINDOW_BLOCKS {
            return false;
        }
        let level = dbfs(self.sum / self.blocks as f64);
        self.restart_window();
        self.level = Some(level);
        let mut changed = false;
        if self.confirm(now, level, settings) {
            self.last_confirmed = Some(now);
            changed |= self.present != Some(true);
            self.present = Some(true);
        } else if self.present.is_none() {
            self.present = Some(false);
            changed = true;
        }
        changed |= self.expire(now, settings);
        let publish = changed
            || match self.published {
                None => true,
                Some((shown, at)) => (level - shown).abs() >= BIG_CHANGE_DB || (level != shown && now.duration_since(at) >= SMALL_CHANGE_EVERY),
            };
        if publish {
            self.published = Some((level, now));
        }
        changed | publish
    }

    fn confirm(&mut self, now: Instant, level: i32, settings: &Settings) -> bool {
        if level < settings.threshold {
            return false;
        }
        let paired = self.previous_loud.is_some_and(|previous| now.duration_since(previous) <= PAIR_WITHIN);
        self.previous_loud = Some(now);
        paired
    }

    fn expire(&mut self, now: Instant, settings: &Settings) -> bool {
        let quiet_long = self.last_confirmed.is_none_or(|loud| now.duration_since(loud) >= Duration::from_secs(settings.hold as u64));
        if self.present == Some(true) && quiet_long {
            self.present = Some(false);
            return true;
        }
        false
    }
}

struct Shared {
    settings: Mutex<Settings>,
    store: Mutex<()>,
    meter: Mutex<Meter>,
    changes: AtomicU64,
}

#[derive(Clone)]
pub struct Sound {
    shared: Arc<Shared>,
}

impl Sound {
    pub fn load() -> Self {
        let settings = fs::read_to_string(SETTINGS_FILE).map_or_else(|_| Settings::default(), |text| parse_settings(&text));
        Sound::with(settings)
    }

    fn with(settings: Settings) -> Self {
        Sound {
            shared: Arc::new(Shared { settings: Mutex::new(settings), store: Mutex::new(()), meter: Mutex::new(Meter::default()), changes: AtomicU64::new(0) }),
        }
    }

    pub fn settings(&self) -> Settings {
        *self.shared.settings.lock().unwrap()
    }

    pub fn enabled(&self) -> bool {
        self.settings().enabled
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }

    fn changed(&self) {
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
        crate::push::notify();
    }

    pub fn level(&self) -> Option<i32> {
        let meter = self.shared.meter.lock().unwrap();
        meter.published.filter(|_| meter.open).map(|(level, _)| level)
    }

    pub fn present(&self) -> Option<bool> {
        let meter = self.shared.meter.lock().unwrap();
        meter.present.filter(|_| meter.open)
    }

    pub fn set_listening(&self, listening: bool) {
        let mut meter = self.shared.meter.lock().unwrap();
        let open = listening && self.enabled();
        if meter.open == open {
            return;
        }
        meter.open = open;
        meter.reset();
        drop(meter);
        crate::log_info!("sound: sensor {}", if open { "listening" } else { "stopped" });
        self.changed();
    }

    pub fn block(&self, now: Instant, mean_square: f64, speaker_sounding: bool) {
        let settings = self.settings();
        let mut meter = self.shared.meter.lock().unwrap();
        if speaker_sounding {
            meter.restart_window();
        }
        if !meter.open || !settings.enabled || speaker_sounding {
            return;
        }
        let changed = meter.block(now, mean_square, &settings);
        drop(meter);
        if changed {
            self.changed();
        }
    }

    pub fn tick(&self, now: Instant) {
        let settings = self.settings();
        let expired = self.shared.meter.lock().unwrap().expire(now, &settings);
        if expired {
            self.changed();
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.change(|settings| settings.enabled = enabled);
    }

    pub fn set_threshold(&self, threshold: i32) {
        self.change(|settings| settings.threshold = clamp_threshold(threshold));
    }

    pub fn set_hold(&self, hold: u32) {
        self.change(|settings| settings.hold = clamp_hold(hold));
    }

    fn change(&self, change: impl FnOnce(&mut Settings)) {
        let _store = self.shared.store.lock().unwrap();
        let mut next = self.settings();
        change(&mut next);
        if next != self.settings() {
            match storage::write_durably(SETTINGS_FILE, format_settings(&next).as_bytes()) {
                Ok(()) => {
                    *self.shared.settings.lock().unwrap() = next;
                    if !next.enabled {
                        self.set_listening(false);
                    }
                }
                Err(error) => crate::log_warning!("sound: cannot store the settings: {error}"),
            }
        }
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mean_square_at(dbfs: f64) -> f64 {
        FULL_SCALE * FULL_SCALE * 10f64.powf(dbfs / 10.0)
    }

    fn enabled() -> Sound {
        let sound = Sound::with(Settings { enabled: true, threshold: -60, hold: 10 });
        sound.set_listening(true);
        sound
    }

    fn window(sound: &Sound, at: Instant, dbfs: f64) {
        for _ in 0..WINDOW_BLOCKS {
            sound.block(at, mean_square_at(dbfs), false);
        }
    }

    fn seconds(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn settings_default_to_off_and_are_clamped() {
        assert_eq!(parse_settings(""), Settings { enabled: false, threshold: DEFAULT_THRESHOLD, hold: DEFAULT_HOLD });
        assert_eq!(parse_settings("enabled=on\nthreshold=-70\nhold=30\n"), Settings { enabled: true, threshold: -70, hold: 30 });
        assert_eq!(parse_settings("enabled=yes\nthreshold=-200\nhold=1\n"), Settings { enabled: false, threshold: MINIMUM_THRESHOLD, hold: MINIMUM_HOLD });
        assert_eq!(parse_settings("threshold=0\nhold=99999\n"), Settings { threshold: MAXIMUM_THRESHOLD, hold: MAXIMUM_HOLD, ..Settings::default() });
        assert_eq!(parse_settings("threshold=x\nhold=-3\n"), Settings::default());
        let settings = Settings { enabled: true, threshold: -55, hold: 600 };
        assert_eq!(parse_settings(&format_settings(&settings)), settings);
    }

    #[test]
    fn dbfs_is_relative_to_a_square_wave_at_full_scale() {
        assert_eq!(dbfs(FULL_SCALE * FULL_SCALE), 0);
        assert_eq!(dbfs(FULL_SCALE * FULL_SCALE / 2.0), -3);
        assert_eq!(dbfs(mean_square_at(-61.4)), -61);
        assert_eq!(dbfs(0.0), LOWEST_DBFS);
        assert_eq!(dbfs(1e-30), LOWEST_DBFS);
    }

    #[test]
    fn nothing_is_known_until_the_first_window() {
        let sound = enabled();
        let start = Instant::now();
        for _ in 0..WINDOW_BLOCKS - 1 {
            sound.block(start, mean_square_at(-40.0), false);
        }
        assert_eq!((sound.level(), sound.present()), (None, None));
        sound.block(start, mean_square_at(-40.0), false);
        assert_eq!((sound.level(), sound.present()), (Some(-40), Some(false)));
    }

    #[test]
    fn a_quiet_first_window_is_absent() {
        let sound = enabled();
        window(&sound, Instant::now(), -80.0);
        assert_eq!((sound.level(), sound.present()), (Some(-80), Some(false)));
    }

    #[test]
    fn presence_holds_after_the_last_confirmed_window_and_then_ends() {
        let sound = enabled();
        let start = Instant::now();
        window(&sound, start, -50.0);
        window(&sound, seconds(start, 1), -50.0);
        window(&sound, seconds(start, 2), -80.0);
        sound.tick(seconds(start, 10));
        assert_eq!(sound.present(), Some(true));
        let changes = sound.changes();
        sound.tick(seconds(start, 11));
        assert_eq!(sound.present(), Some(false));
        assert!(sound.changes() > changes);
    }

    #[test]
    fn a_single_loud_window_is_not_presence() {
        let sound = enabled();
        let start = Instant::now();
        window(&sound, start, -80.0);
        window(&sound, seconds(start, 1), -40.0);
        for second in 2..8 {
            window(&sound, seconds(start, second), -80.0);
        }
        assert_eq!((sound.level(), sound.present()), (Some(-80), Some(false)));
    }

    #[test]
    fn two_loud_windows_within_five_seconds_are_presence() {
        let sound = enabled();
        let start = Instant::now();
        window(&sound, start, -50.0);
        for second in 1..5 {
            window(&sound, seconds(start, second), -80.0);
        }
        assert_eq!(sound.present(), Some(false));
        window(&sound, seconds(start, 5), -50.0);
        assert_eq!(sound.present(), Some(true));
    }

    #[test]
    fn two_loud_windows_six_seconds_apart_are_not_presence() {
        let sound = enabled();
        let start = Instant::now();
        window(&sound, start, -50.0);
        for second in 1..6 {
            window(&sound, seconds(start, second), -80.0);
        }
        window(&sound, seconds(start, 6), -50.0);
        assert_eq!(sound.present(), Some(false));
    }

    #[test]
    fn the_hold_restarts_only_at_confirmed_windows() {
        let sound = enabled();
        let start = Instant::now();
        window(&sound, start, -50.0);
        window(&sound, seconds(start, 1), -50.0);
        window(&sound, seconds(start, 8), -50.0);
        sound.tick(seconds(start, 11));
        assert_eq!(sound.present(), Some(false));
        window(&sound, seconds(start, 12), -50.0);
        assert_eq!(sound.present(), Some(true));
        window(&sound, seconds(start, 16), -50.0);
        sound.tick(seconds(start, 25));
        assert_eq!(sound.present(), Some(true));
        sound.tick(seconds(start, 26));
        assert_eq!(sound.present(), Some(false));
    }

    #[test]
    fn loud_windows_pair_across_the_speaker_within_five_seconds() {
        let sound = enabled();
        let start = Instant::now();
        window(&sound, start, -50.0);
        for second in 1..4 {
            for _ in 0..WINDOW_BLOCKS {
                sound.block(seconds(start, second), mean_square_at(-20.0), true);
            }
        }
        assert_eq!((sound.level(), sound.present()), (Some(-50), Some(false)));
        window(&sound, seconds(start, 4), -50.0);
        assert_eq!(sound.present(), Some(true));
    }

    #[test]
    fn the_threshold_compares_the_rounded_level() {
        let start = Instant::now();
        let sound = enabled();
        window(&sound, start, -60.4);
        window(&sound, seconds(start, 1), -60.4);
        assert_eq!((sound.level(), sound.present()), (Some(-60), Some(true)));
        let sound = enabled();
        window(&sound, start, -60.6);
        window(&sound, seconds(start, 1), -60.6);
        assert_eq!((sound.level(), sound.present()), (Some(-61), Some(false)));
    }

    #[test]
    fn small_changes_are_published_at_most_every_thirty_seconds_and_big_ones_at_once() {
        let sound = enabled();
        let start = Instant::now();
        window(&sound, start, -80.0);
        window(&sound, start + Duration::from_secs(1), -78.0);
        assert_eq!(sound.level(), Some(-80));
        window(&sound, start + Duration::from_secs(2), -77.0);
        assert_eq!(sound.level(), Some(-77));
        window(&sound, start + Duration::from_secs(20), -76.0);
        assert_eq!(sound.level(), Some(-77));
        window(&sound, start + Duration::from_secs(32), -76.0);
        assert_eq!(sound.level(), Some(-76));
        let changes = sound.changes();
        window(&sound, start + Duration::from_secs(33), -76.0);
        assert_eq!(sound.changes(), changes);
    }

    #[test]
    fn a_presence_change_publishes_the_level_that_caused_it() {
        let sound = enabled();
        let start = Instant::now();
        window(&sound, start, -58.0);
        window(&sound, seconds(start, 1), -60.0);
        assert_eq!((sound.level(), sound.present()), (Some(-60), Some(true)));
        window(&sound, seconds(start, 12), -61.0);
        assert_eq!((sound.level(), sound.present()), (Some(-61), Some(false)));
    }

    #[test]
    fn a_window_cut_by_the_speaker_starts_again_after_it() {
        let sound = enabled();
        let start = Instant::now();
        for _ in 1..WINDOW_BLOCKS {
            sound.block(start, mean_square_at(-20.0), false);
        }
        sound.block(start, mean_square_at(-20.0), true);
        window(&sound, start, -80.0);
        assert_eq!((sound.level(), sound.present()), (Some(-80), Some(false)));
    }

    #[test]
    fn blocks_while_the_speaker_sounds_are_ignored() {
        let sound = enabled();
        let start = Instant::now();
        for _ in 0..WINDOW_BLOCKS {
            sound.block(start, mean_square_at(-20.0), true);
        }
        assert_eq!(sound.level(), None);
        window(&sound, start, -80.0);
        assert_eq!((sound.level(), sound.present()), (Some(-80), Some(false)));
    }

    #[test]
    fn closing_the_microphone_or_switching_off_forgets_everything() {
        let sound = enabled();
        window(&sound, Instant::now(), -40.0);
        sound.set_listening(false);
        assert_eq!((sound.level(), sound.present()), (None, None));
        sound.set_listening(true);
        assert_eq!((sound.level(), sound.present()), (None, None));
        let start = Instant::now();
        let sound = enabled();
        window(&sound, start, -40.0);
        sound.set_listening(false);
        sound.set_listening(true);
        window(&sound, seconds(start, 1), -40.0);
        assert_eq!((sound.level(), sound.present()), (Some(-40), Some(false)));
        let off = Sound::with(Settings::default());
        off.set_listening(true);
        window(&off, Instant::now(), -40.0);
        assert_eq!((off.level(), off.present()), (None, None));
    }
}
