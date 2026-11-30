mod audio;
mod pipeline;
mod session;

use std::fs::{self, File};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub use session::Session;

const SETTINGS_FILE: &str = "/data/wallview/voice";
pub const MINIMUM_GAIN: i32 = 0;
pub const MAXIMUM_GAIN: i32 = 30;
pub const DEFAULT_GAIN: i32 = 0;

pub const FEATURE_VOICE_ASSISTANT: u32 = 1;
pub const FEATURE_SPEAKER: u32 = 1 << 1;
pub const FEATURE_API_AUDIO: u32 = 1 << 2;
pub const FEATURE_TIMERS: u32 = 1 << 3;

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

pub fn feature_flags(mode: Mode) -> u32 {
    match mode {
        Mode::Off => 0,
        Mode::WakeWord | Mode::Button => FEATURE_VOICE_ASSISTANT | FEATURE_SPEAKER | FEATURE_API_AUDIO | FEATURE_TIMERS,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settings {
    mode: Mode,
    gain: i32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { mode: Mode::Off, gain: DEFAULT_GAIN }
    }
}

fn parse_settings(text: &str) -> Settings {
    let mut settings = Settings::default();
    for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
        match name.trim() {
            "mode" => settings.mode = Mode::from_key(value.trim()).unwrap_or(Mode::Off),
            "gain" => settings.gain = value.trim().parse::<i32>().unwrap_or(DEFAULT_GAIN).clamp(MINIMUM_GAIN, MAXIMUM_GAIN),
            _ => {}
        }
    }
    settings
}

fn format_settings(settings: Settings) -> String {
    format!("mode={}\ngain={}\n", settings.mode.key(), settings.gain)
}

struct Shared {
    settings: Mutex<Settings>,
    store: Mutex<()>,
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
                .and_then(|_| fs::rename(&temporary, SETTINGS_FILE));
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
        assert_eq!(parse_settings(""), Settings { mode: Mode::Off, gain: 0 });
        assert_eq!(parse_settings("mode=wake-word\ngain=12\n"), Settings { mode: Mode::WakeWord, gain: 12 });
        assert_eq!(parse_settings("mode=button\ngain=99\n"), Settings { mode: Mode::Button, gain: MAXIMUM_GAIN });
        assert_eq!(parse_settings("mode=loud\ngain=x\n"), Settings { mode: Mode::Off, gain: DEFAULT_GAIN });
    }

    #[test]
    fn settings_round_trip() {
        for mode in Mode::ALL {
            let settings = Settings { mode, gain: 7 };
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
    fn announces_the_satellite_only_when_on() {
        assert_eq!(feature_flags(Mode::Off), 0);
        assert_eq!(feature_flags(Mode::WakeWord), 0b1111);
        assert_eq!(feature_flags(Mode::Button), 0b1111);
    }
}
