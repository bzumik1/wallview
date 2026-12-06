mod aec;
mod audio;
mod echo;
mod measure;
mod microphone;
mod pipeline;
mod session;

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use crate::device::Device;
use crate::storage;

use aec::Preset;

pub use session::Session;

const SETTINGS_FILE: &str = "/data/wallview/voice";
pub const MINIMUM_GAIN: i32 = 0;
pub const MAXIMUM_GAIN: i32 = 30;
pub const DEFAULT_GAIN: i32 = 12;
const SETTINGS_VERSION: u32 = 2;
const DEFAULT_GAIN_BEFORE_VERSION_2: i32 = 0;
pub const MAXIMUM_VOLUME: u32 = 100;
pub const DEFAULT_VOLUME: u32 = 85;
const MASTER_TOP: u32 = 240;
const MASTER_STEP_MILLIBEL: f32 = 37.5;
const VOLUME_CURVE: [(i32, i32); 4] = [(1, -4650), (33, -2650), (86, -700), (100, 0)];

pub const STATUS_DISCONNECTED: &str = "Not used by Home Assistant";
pub const STATUS_OFF: &str = "Off";
pub const STATUS_MICROPHONE: &str = "Microphone unavailable";
pub const STATUS_CONVERSATION: &str = "In conversation";
pub const STATUS_NO_WAKE_WORD: &str = "Wake word not working in Home Assistant";
pub const STATUS_WAKE_WORD: &str = "Listening for the wake word";
pub const STATUS_BUTTON: &str = "Waiting for the Listen button";

const FEATURE_VOICE_ASSISTANT: u32 = 1;
const FEATURE_SPEAKER: u32 = 1 << 1;
const FEATURE_API_AUDIO: u32 = 1 << 2;
const FEATURE_TIMERS: u32 = 1 << 3;
pub const FEATURES: u32 = FEATURE_VOICE_ASSISTANT | FEATURE_SPEAKER | FEATURE_API_AUDIO | FEATURE_TIMERS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    WakeWord,
    Button,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Off, Mode::WakeWord, Mode::Button];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::WakeWord => "Wake word in Home Assistant",
            Mode::Button => "Button only",
        }
    }

    pub fn from_label(label: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.label() == label)
    }

    fn key(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::WakeWord => "wake-word",
            Mode::Button => "button",
        }
    }

    fn from_key(key: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.key() == key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settings {
    mode: Mode,
    gain: i32,
    wake_sound: bool,
    volume: u32,
    speaker_tuning: bool,
    echo_cancellation: Option<Preset>,
    follow_up: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { mode: Mode::Off, gain: DEFAULT_GAIN, wake_sound: true, volume: DEFAULT_VOLUME, speaker_tuning: true, echo_cancellation: None, follow_up: false }
    }
}

const ECHO_CANCELLATION: [(Option<Preset>, &str); 4] = [(None, "off"), (Some(Preset::Balanced), "balanced"), (Some(Preset::Near), "near"), (Some(Preset::Strong), "strong")];

fn echo_cancellation_key(preset: Option<Preset>) -> &'static str {
    ECHO_CANCELLATION.iter().find(|(value, _)| *value == preset).map_or("off", |(_, key)| key)
}

fn echo_cancellation_from_key(key: &str) -> Option<Preset> {
    ECHO_CANCELLATION.iter().find(|(_, name)| *name == key).and_then(|(value, _)| *value)
}

fn parse_settings(text: &str) -> Settings {
    let mut settings = Settings::default();
    let mut version = 1;
    for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
        match name.trim() {
            "version" => version = value.trim().parse::<u32>().unwrap_or(1),
            "mode" => settings.mode = Mode::from_key(value.trim()).unwrap_or(Mode::Off),
            "gain" => settings.gain = value.trim().parse::<i32>().unwrap_or(DEFAULT_GAIN).clamp(MINIMUM_GAIN, MAXIMUM_GAIN),
            "wake-sound" => settings.wake_sound = value.trim() != "off",
            "speaker-tuning" => settings.speaker_tuning = value.trim() != "off",
            "volume" => settings.volume = value.trim().parse::<u32>().unwrap_or(DEFAULT_VOLUME).min(MAXIMUM_VOLUME),
            "echo-cancellation" => settings.echo_cancellation = echo_cancellation_from_key(value.trim()),
            "follow-up" => settings.follow_up = value.trim() == "on",
            _ => {}
        }
    }
    if version < SETTINGS_VERSION && settings.gain == DEFAULT_GAIN_BEFORE_VERSION_2 {
        settings.gain = DEFAULT_GAIN;
    }
    settings
}

fn format_settings(settings: Settings) -> String {
    format!(
        "version={}\nmode={}\ngain={}\nwake-sound={}\nvolume={}\nspeaker-tuning={}\necho-cancellation={}\nfollow-up={}\n",
        SETTINGS_VERSION,
        settings.mode.key(),
        settings.gain,
        if settings.wake_sound { "on" } else { "off" },
        settings.volume,
        if settings.speaker_tuning { "on" } else { "off" },
        echo_cancellation_key(settings.echo_cancellation),
        if settings.follow_up { "on" } else { "off" }
    )
}

#[derive(Default)]
struct Presses {
    count: u64,
    last: Option<Instant>,
    sessions: u32,
}

struct Shared {
    settings: Mutex<Settings>,
    store: Mutex<()>,
    status: Mutex<&'static str>,
    changes: AtomicU64,
    presses: Mutex<Presses>,
}

#[derive(Clone)]
pub struct Voice {
    shared: Arc<Shared>,
}

impl Voice {
    pub fn load() -> Self {
        let settings = fs::read_to_string(SETTINGS_FILE).map_or_else(|_| Settings::default(), |text| parse_settings(&text));
        Voice {
            shared: Arc::new(Shared {
                settings: Mutex::new(settings),
                store: Mutex::new(()),
                status: Mutex::new(STATUS_DISCONNECTED),
                changes: AtomicU64::new(0),
                presses: Mutex::new(Presses::default()),
            }),
        }
    }

    pub fn mode(&self) -> Mode {
        self.shared.settings.lock().unwrap().mode
    }

    pub fn gain(&self) -> i32 {
        self.shared.settings.lock().unwrap().gain
    }

    pub fn wake_sound(&self) -> bool {
        self.shared.settings.lock().unwrap().wake_sound
    }

    pub fn follow_up(&self) -> bool {
        self.shared.settings.lock().unwrap().follow_up
    }

    pub fn speaker_tuning(&self) -> bool {
        self.shared.settings.lock().unwrap().speaker_tuning
    }

    pub fn echo_cancellation(&self) -> Option<Preset> {
        self.shared.settings.lock().unwrap().echo_cancellation
    }

    pub fn volume(&self) -> u32 {
        self.shared.settings.lock().unwrap().volume
    }

    pub fn status(&self) -> &'static str {
        *self.shared.status.lock().unwrap()
    }

    pub fn set_status(&self, status: &'static str) {
        let mut current = self.shared.status.lock().unwrap();
        if *current != status {
            *current = status;
            self.shared.changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn set_wake_sound(&self, on: bool) {
        self.update(|settings| settings.wake_sound = on);
    }

    pub fn set_follow_up(&self, on: bool) {
        self.update(|settings| settings.follow_up = on);
    }

    pub fn set_speaker_tuning(&self, on: bool) {
        self.update(|settings| settings.speaker_tuning = on);
    }

    pub fn set_volume(&self, volume: u32) {
        self.update(|settings| settings.volume = volume.min(MAXIMUM_VOLUME));
        self.apply_volume();
    }

    pub fn apply_volume(&self) {
        let level = master_level(self.volume()).to_string();
        match Command::new("amixer").args(["-q", "-c", "Pro", "sset", "Master", "playback", &level]).status() {
            Ok(status) if status.success() => {}
            Ok(status) => crate::log_warning!("voice: amixer failed: {status}"),
            Err(error) => crate::log_warning!("voice: cannot run amixer: {error}"),
        }
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }

    pub fn listen_requests(&self) -> u64 {
        self.shared.presses.lock().unwrap().count
    }

    fn request_listen(&self) -> bool {
        let mut presses = self.shared.presses.lock().unwrap();
        presses.count += 1;
        presses.last = Some(Instant::now());
        presses.sessions > 0
    }

    pub fn last_listen(&self) -> Option<Instant> {
        self.shared.presses.lock().unwrap().last
    }

    fn open_session(&self) -> u64 {
        let mut presses = self.shared.presses.lock().unwrap();
        presses.sessions += 1;
        presses.count
    }

    fn close_session(&self) -> u64 {
        let mut presses = self.shared.presses.lock().unwrap();
        presses.sessions = presses.sessions.saturating_sub(1);
        presses.count
    }

    pub fn set_mode(&self, mode: Mode) {
        self.update(|settings| settings.mode = mode);
    }

    pub fn set_gain(&self, gain: i32) {
        self.update(|settings| settings.gain = gain.clamp(MINIMUM_GAIN, MAXIMUM_GAIN));
    }

    fn update(&self, change: impl FnOnce(&mut Settings)) {
        let _store = self.shared.store.lock().unwrap();
        let current = *self.shared.settings.lock().unwrap();
        let mut next = current;
        change(&mut next);
        if next != current {
            let stored = storage::write_durably(SETTINGS_FILE, format_settings(next).as_bytes());
            match stored {
                Ok(()) => *self.shared.settings.lock().unwrap() = next,
                Err(error) => {
                    crate::log_warning!("voice: cannot store the settings: {error}");
                }
            }
        }
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
    }
}

pub fn listen(device: &Device) {
    if !device.voice.request_listen() && device.voice.mode() != Mode::Off {
        crate::log_notice!("voice: Listen while Home Assistant has no voice session, playing the error tone");
        session::play_error_tone(device);
    }
}

fn master_level(volume: u32) -> u32 {
    let volume = volume.min(MAXIMUM_VOLUME) as i32;
    if volume == 0 {
        return 0;
    }
    let segment = VOLUME_CURVE.windows(2).find(|points| volume <= points[1].0).unwrap_or(&VOLUME_CURVE[2..]);
    let ((low, low_gain), (high, high_gain)) = (segment[0], segment[1]);
    let gain = low_gain + (volume.max(low) - low) * (high_gain - low_gain) / (high - low);
    let steps = (-gain as f32 / MASTER_STEP_MILLIBEL).round() as u32;
    MASTER_TOP - steps.min(MASTER_TOP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_follows_the_vendor_speaker_curve() {
        assert_eq!(master_level(0), 0);
        assert_eq!(master_level(1), 116);
        assert_eq!(master_level(25), 156);
        assert_eq!(master_level(33), 169);
        assert_eq!(master_level(DEFAULT_VOLUME), 220);
        assert_eq!(master_level(86), 221);
        assert_eq!(master_level(100), 240);
        assert_eq!(master_level(150), 240);
        assert!((1..=MAXIMUM_VOLUME).all(|volume| master_level(volume) >= master_level(volume - 1)));
    }

    #[test]
    fn settings_default_to_off_and_clamp_the_gain() {
        let defaults = Settings::default();
        assert_eq!(parse_settings(""), Settings { mode: Mode::Off, gain: DEFAULT_GAIN, wake_sound: true, volume: 85, speaker_tuning: true, echo_cancellation: None, follow_up: false });
        assert_eq!(parse_settings("mode=wake-word\ngain=12\n"), Settings { mode: Mode::WakeWord, gain: 12, ..defaults });
        assert_eq!(parse_settings("mode=button\ngain=99\nvolume=150\n"), Settings { mode: Mode::Button, gain: MAXIMUM_GAIN, volume: 100, ..defaults });
        assert_eq!(parse_settings("mode=loud\ngain=x\nwake-sound=off\n"), Settings { mode: Mode::Off, gain: DEFAULT_GAIN, wake_sound: false, ..defaults });
        assert_eq!(parse_settings("speaker-tuning=off\n"), Settings { speaker_tuning: false, ..defaults });
    }

    #[test]
    fn old_default_gain_moves_to_the_new_default() {
        assert_eq!(parse_settings("mode=off\ngain=0\nvolume=32\n").gain, DEFAULT_GAIN);
        assert_eq!(parse_settings("gain=5\n").gain, 5);
        assert_eq!(parse_settings("version=2\ngain=0\n").gain, 0);
        assert_eq!(parse_settings("gain=0\nversion=2\n").gain, 0);
        assert_eq!(parse_settings("version=3\ngain=0\n").gain, 0);
        assert_eq!(parse_settings("version=x\ngain=0\n").gain, DEFAULT_GAIN);
        assert_eq!(parse_settings("version=2\nmode=off\n").gain, DEFAULT_GAIN);
        let silent = Settings { gain: 0, ..Settings::default() };
        assert_eq!(parse_settings(&format_settings(silent)), silent);
    }

    #[test]
    fn settings_round_trip() {
        for mode in Mode::ALL {
            let settings = Settings { mode, gain: 7, wake_sound: false, volume: 40, speaker_tuning: false, echo_cancellation: None, follow_up: true };
            assert_eq!(parse_settings(&format_settings(settings)), settings);
        }
        for (preset, _) in ECHO_CANCELLATION {
            let settings = Settings { echo_cancellation: preset, ..Settings::default() };
            assert_eq!(parse_settings(&format_settings(settings)), settings);
        }
    }

    #[test]
    fn follow_up_defaults_to_off() {
        assert!(!Settings::default().follow_up);
        assert!(!parse_settings("version=3\nmode=button\nwake-sound=on\n").follow_up);
        assert!(!parse_settings("follow-up=yes\n").follow_up);
        assert!(!parse_settings("follow-up=off\n").follow_up);
        assert!(parse_settings("follow-up=on\n").follow_up);
        assert!(format_settings(Settings::default()).ends_with("follow-up=off\n"));
    }

    #[test]
    fn echo_cancellation_defaults_to_off() {
        assert_eq!(Settings::default().echo_cancellation, None);
        assert_eq!(parse_settings("mode=wake-word\n").echo_cancellation, None);
        assert_eq!(parse_settings("echo-cancellation=balanced\n").echo_cancellation, Some(Preset::Balanced));
        assert_eq!(parse_settings("echo-cancellation=near\n").echo_cancellation, Some(Preset::Near));
        assert_eq!(parse_settings("echo-cancellation=strong\n").echo_cancellation, Some(Preset::Strong));
        assert_eq!(parse_settings("echo-cancellation=on\n").echo_cancellation, None);
        assert!(format_settings(Settings::default()).contains("\necho-cancellation=off\n"));
    }

    #[test]
    fn labels_round_trip() {
        for mode in Mode::ALL {
            assert_eq!(Mode::from_label(mode.label()), Some(mode));
        }
        assert_eq!(Mode::from_label("Loud"), None);
    }

    #[test]
    fn a_press_without_a_session_is_refused_and_one_after_the_last_look_is_seen_at_close() {
        let voice = Voice::load();
        assert!(!voice.request_listen());
        let seen = voice.open_session();
        assert_eq!(seen, 1);
        assert!(voice.request_listen());
        assert!(voice.last_listen().is_some());
        assert_ne!(voice.close_session(), seen);
        assert!(!voice.request_listen());
    }

    #[test]
    fn announces_voice_speaker_api_audio_and_timers() {
        assert_eq!(FEATURES, 0b1111);
    }
}
