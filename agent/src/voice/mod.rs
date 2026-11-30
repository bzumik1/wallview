mod audio;
mod pipeline;
mod session;

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub use session::Session;

const SETTINGS_FILE: &str = "/data/wallview/voice";
pub const MINIMUM_GAIN: i32 = 0;
pub const MAXIMUM_GAIN: i32 = 30;
pub const DEFAULT_GAIN: i32 = 0;
pub const MAXIMUM_VOLUME: u32 = 100;
pub const DEFAULT_VOLUME: u32 = 92;
const MASTER_LIMIT: u32 = 240;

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
}

impl Default for Settings {
    fn default() -> Self {
        Settings { mode: Mode::Off, gain: DEFAULT_GAIN, wake_sound: true, volume: DEFAULT_VOLUME }
    }
}

fn parse_settings(text: &str) -> Settings {
    let mut settings = Settings::default();
    for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
        match name.trim() {
            "mode" => settings.mode = Mode::from_key(value.trim()).unwrap_or(Mode::Off),
            "gain" => settings.gain = value.trim().parse::<i32>().unwrap_or(DEFAULT_GAIN).clamp(MINIMUM_GAIN, MAXIMUM_GAIN),
            "wake-sound" => settings.wake_sound = value.trim() != "off",
            "volume" => settings.volume = value.trim().parse::<u32>().unwrap_or(DEFAULT_VOLUME).min(MAXIMUM_VOLUME),
            _ => {}
        }
    }
    settings
}

fn format_settings(settings: Settings) -> String {
    format!(
        "mode={}\ngain={}\nwake-sound={}\nvolume={}\n",
        settings.mode.key(),
        settings.gain,
        if settings.wake_sound { "on" } else { "off" },
        settings.volume
    )
}

struct Shared {
    settings: Mutex<Settings>,
    store: Mutex<()>,
    status: Mutex<&'static str>,
    changes: AtomicU64,
    listen_requests: AtomicU64,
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
                listen_requests: AtomicU64::new(0),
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

    pub fn set_volume(&self, volume: u32) {
        self.update(|settings| settings.volume = volume.min(MAXIMUM_VOLUME));
        self.apply_volume();
    }

    pub fn apply_volume(&self) {
        let level = (self.volume() * MASTER_LIMIT / MAXIMUM_VOLUME).to_string();
        match Command::new("amixer").args(["-q", "-c", "0", "sset", "Master", "playback", &level]).status() {
            Ok(status) if status.success() => {}
            Ok(status) => eprintln!("wallview-agent: voice: amixer failed: {status}"),
            Err(error) => eprintln!("wallview-agent: voice: cannot run amixer: {error}"),
        }
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }

    pub fn listen_requests(&self) -> u64 {
        self.shared.listen_requests.load(Ordering::SeqCst)
    }

    pub fn request_listen(&self) {
        self.shared.listen_requests.fetch_add(1, Ordering::SeqCst);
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
            let temporary = format!("{SETTINGS_FILE}.new");
            let stored = File::create(&temporary)
                .and_then(|mut file| {
                    file.write_all(format_settings(next).as_bytes())?;
                    file.sync_all()
                })
                .and_then(|_| fs::rename(&temporary, SETTINGS_FILE))
                .and_then(|_| match Path::new(SETTINGS_FILE).parent() {
                    Some(directory) => File::open(directory)?.sync_all(),
                    None => Ok(()),
                });
            match stored {
                Ok(()) => *self.shared.settings.lock().unwrap() = next,
                Err(error) => {
                    let _ = fs::remove_file(&temporary);
                    eprintln!("wallview-agent: voice: cannot store the settings: {error}");
                }
            }
        }
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_to_off_and_clamp_the_gain() {
        let defaults = Settings::default();
        assert_eq!(parse_settings(""), Settings { mode: Mode::Off, gain: 0, wake_sound: true, volume: 92 });
        assert_eq!(parse_settings("mode=wake-word\ngain=12\n"), Settings { mode: Mode::WakeWord, gain: 12, ..defaults });
        assert_eq!(parse_settings("mode=button\ngain=99\nvolume=150\n"), Settings { mode: Mode::Button, gain: MAXIMUM_GAIN, volume: 100, ..defaults });
        assert_eq!(parse_settings("mode=loud\ngain=x\nwake-sound=off\n"), Settings { mode: Mode::Off, gain: DEFAULT_GAIN, wake_sound: false, ..defaults });
    }

    #[test]
    fn settings_round_trip() {
        for mode in Mode::ALL {
            let settings = Settings { mode, gain: 7, wake_sound: false, volume: 40 };
            assert_eq!(parse_settings(&format_settings(settings)), settings);
        }
    }

    #[test]
    fn labels_round_trip() {
        for mode in Mode::ALL {
            assert_eq!(Mode::from_label(mode.label()), Some(mode));
        }
        assert_eq!(Mode::from_label("Loud"), None);
    }

    #[test]
    fn announces_voice_speaker_api_audio_and_timers() {
        assert_eq!(FEATURES, 0b1111);
    }
}
