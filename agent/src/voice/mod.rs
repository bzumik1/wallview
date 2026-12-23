mod aec;
mod announce;
mod badge;
pub(crate) mod audio;
pub mod commands;
mod custom;
mod echo;
pub(crate) mod facts;
pub mod filler_store;
mod fillers;
mod gate;
mod levels;
mod listener;
mod measure;
mod microphone;
mod pipeline;
mod prelude;
mod session;
mod sounds;
mod trouble;
mod wake;

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use prost::Message;

use crate::api::{VoiceAssistantConfigurationResponse, VoiceAssistantSetConfiguration, VoiceAssistantWakeWord};
use crate::clock;
use crate::device::Device;
use crate::storage;
use crate::ui::Link;

use aec::Preset;

use commands::{Input, Ui};
use facts::{Facts, Outcome, Refusal};

use filler_store::Fillers;
use listener::{installed_wake_words, InstalledWakeWord, MAX_ACTIVE_WAKE_WORDS};
use session::Control;
use trouble::Notify;
pub use sounds::SoundSet;
pub use session::Session;

const SETTINGS_FILE: &str = "/data/wallview/voice";
const MUTE_FILE: &str = "/data/wallview/microphone-mute";
const MUTE_WARNING_EVERY: Duration = Duration::from_secs(60);
const TROUBLE_GAP: Duration = Duration::from_millis(100);
const TROUBLE_IDLE: Duration = Duration::from_secs(1);
pub const MINIMUM_GAIN: i32 = 0;
pub const MAXIMUM_GAIN: i32 = 30;
pub const DEFAULT_GAIN: i32 = 12;
const SETTINGS_VERSION: u32 = 2;
const DEFAULT_WAKE_WORD: &str = "okay_nabu";
const DEFAULT_SENSITIVITY: Sensitivity = Sensitivity::Moderately;
const LONGEST_WAKE_WORD_ID: usize = 64;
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
pub const STATUS_NO_PANEL_WAKE_WORD: &str = "No wake word chosen on the panel";
pub const STATUS_NO_SCREEN: &str = "Wake word in Home Assistant needs the panel's screen";
pub const STATUS_DISPLAY_OFF: &str = "Wake word paused while the display is off";
pub const STATUS_BUTTON: &str = "Waiting for the Listen button";
pub const STATUS_MUTED: &str = "Microphone off";
pub const STATUS_MUTE_NOT_SAVED: &str = "Mute not saved";
pub const STATUS_SETTINGS_NOT_SAVED: &str = "Settings not saved";

const FEATURE_VOICE_ASSISTANT: u32 = 1;
const FEATURE_SPEAKER: u32 = 1 << 1;
const FEATURE_API_AUDIO: u32 = 1 << 2;
const FEATURE_TIMERS: u32 = 1 << 3;
const FEATURE_ANNOUNCE: u32 = 1 << 4;
pub const FEATURES: u32 = FEATURE_VOICE_ASSISTANT | FEATURE_SPEAKER | FEATURE_API_AUDIO | FEATURE_TIMERS | FEATURE_ANNOUNCE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    PanelWakeWord,
    WakeWord,
    Button,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Off, Mode::PanelWakeWord, Mode::WakeWord, Mode::Button];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::PanelWakeWord => "Wake word on the panel",
            Mode::WakeWord => "Wake word in Home Assistant",
            Mode::Button => "Button only",
        }
    }

    pub fn listens_continuously(self) -> bool {
        matches!(self, Mode::PanelWakeWord | Mode::WakeWord)
    }

    pub fn from_label(label: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.label() == label)
    }

    pub fn key(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::PanelWakeWord => "panel-wake-word",
            Mode::WakeWord => "wake-word",
            Mode::Button => "button",
        }
    }

    fn from_key(key: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.key() == key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sensitivity {
    Slightly,
    Moderately,
    Very,
}

impl Sensitivity {
    pub const ALL: [Sensitivity; 3] = [Sensitivity::Slightly, Sensitivity::Moderately, Sensitivity::Very];

    pub fn label(self) -> &'static str {
        match self {
            Sensitivity::Slightly => "Slightly sensitive",
            Sensitivity::Moderately => "Moderately sensitive",
            Sensitivity::Very => "Very sensitive",
        }
    }

    pub fn from_label(label: &str) -> Option<Sensitivity> {
        Sensitivity::ALL.into_iter().find(|sensitivity| sensitivity.label() == label)
    }

    fn key(self) -> &'static str {
        match self {
            Sensitivity::Slightly => "slightly",
            Sensitivity::Moderately => "moderately",
            Sensitivity::Very => "very",
        }
    }

    fn from_key(key: &str) -> Option<Sensitivity> {
        Sensitivity::ALL.into_iter().find(|sensitivity| sensitivity.key() == key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowUp {
    Off,
    Questions,
    EveryAnswer,
}

impl FollowUp {
    pub const ALL: [FollowUp; 3] = [FollowUp::Off, FollowUp::Questions, FollowUp::EveryAnswer];

    pub fn label(self) -> &'static str {
        match self {
            FollowUp::Off => "Off",
            FollowUp::Questions => "After questions",
            FollowUp::EveryAnswer => "After every answer",
        }
    }

    pub fn from_label(label: &str) -> Option<FollowUp> {
        FollowUp::ALL.into_iter().find(|choice| choice.label() == label)
    }

    fn key(self) -> &'static str {
        match self {
            FollowUp::Off => "off",
            FollowUp::Questions => "on",
            FollowUp::EveryAnswer => "every-answer",
        }
    }

    fn from_key(key: &str) -> FollowUp {
        FollowUp::ALL.into_iter().find(|choice| choice.key() == key).unwrap_or(FollowUp::Off)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Settings {
    mode: Mode,
    gain: i32,
    wake_sound: bool,
    volume: u32,
    speaker_tuning: bool,
    echo_cancellation: Option<Preset>,
    follow_up: FollowUp,
    wake_words: Vec<String>,
    wake_word_mode: Option<Mode>,
    wake_sensitivity: Sensitivity,
    sound_set: SoundSet,
    thinking_sound: bool,
    filler_words: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::Off,
            gain: DEFAULT_GAIN,
            wake_sound: true,
            volume: DEFAULT_VOLUME,
            speaker_tuning: true,
            echo_cancellation: None,
            follow_up: FollowUp::Off,
            wake_words: vec![DEFAULT_WAKE_WORD.to_string()],
            wake_word_mode: None,
            wake_sensitivity: DEFAULT_SENSITIVITY,
            sound_set: SoundSet::DEFAULT,
            thinking_sound: true,
            filler_words: true,
        }
    }
}

impl Settings {
    fn choose(&mut self, mode: Mode) {
        self.mode = mode;
        if mode.listens_continuously() {
            self.wake_word_mode = Some(mode);
        }
    }
}

fn valid_wake_word_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= LONGEST_WAKE_WORD_ID && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-')
}

fn clean_wake_words<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut cleaned: Vec<String> = Vec::new();
    for id in ids.into_iter().map(str::trim).filter(|id| valid_wake_word_id(id)) {
        if cleaned.len() < MAX_ACTIVE_WAKE_WORDS && !cleaned.iter().any(|known| known == id) {
            cleaned.push(id.to_string());
        }
    }
    cleaned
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
            "follow-up" => settings.follow_up = FollowUp::from_key(value.trim()),
            "wake-words" => settings.wake_words = clean_wake_words(value.split(',')),
            "wake-word-mode" => settings.wake_word_mode = Mode::from_key(value.trim()).filter(|mode| mode.listens_continuously()),
            "wake-sensitivity" => settings.wake_sensitivity = Sensitivity::from_key(value.trim()).unwrap_or(DEFAULT_SENSITIVITY),
            "sound-set" => settings.sound_set = SoundSet::parse(value.trim()).unwrap_or(SoundSet::DEFAULT),
            "thinking-sound" => settings.thinking_sound = value.trim() != "off",
            "filler-words" => settings.filler_words = value.trim() != "off",
            _ => {}
        }
    }
    if settings.wake_word_mode.is_none() && settings.mode.listens_continuously() {
        settings.wake_word_mode = Some(settings.mode);
    }
    if version < SETTINGS_VERSION && settings.gain == DEFAULT_GAIN_BEFORE_VERSION_2 {
        settings.gain = DEFAULT_GAIN;
    }
    settings
}

fn format_settings(settings: &Settings) -> String {
    format!(
        "version={}\nmode={}\ngain={}\nwake-sound={}\nvolume={}\nspeaker-tuning={}\necho-cancellation={}\nfollow-up={}\nwake-words={}\nwake-word-mode={}\nwake-sensitivity={}\nsound-set={}\nthinking-sound={}\nfiller-words={}\n",
        SETTINGS_VERSION,
        settings.mode.key(),
        settings.gain,
        if settings.wake_sound { "on" } else { "off" },
        settings.volume,
        if settings.speaker_tuning { "on" } else { "off" },
        echo_cancellation_key(settings.echo_cancellation),
        settings.follow_up.key(),
        settings.wake_words.join(","),
        settings.wake_word_mode.map_or("", Mode::key),
        settings.wake_sensitivity.key(),
        settings.sound_set.as_str(),
        if settings.thinking_sound { "on" } else { "off" },
        if settings.filler_words { "on" } else { "off" }
    )
}

pub fn sound_set_labels() -> Vec<String> {
    SoundSet::listed(sounds::custom_valid()).into_iter().map(|set| set.label().to_string()).collect()
}

fn parse_mute(read: io::Result<String>) -> bool {
    match read {
        Ok(text) => text.trim() != "off",
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MuteFile {
    Unread,
    Chosen,
    Read,
}

#[derive(Default)]
struct Presses {
    count: u64,
    last: Option<Instant>,
    sessions: u32,
}

struct Shared {
    settings: Mutex<Settings>,
    stored: Mutex<Settings>,
    mixer: Mutex<()>,
    muted: AtomicBool,
    mutings: AtomicU64,
    mute_gate: Mutex<MuteFile>,
    mute_store: Mutex<Option<Instant>>,
    mute_unsaved: AtomicBool,
    settings_unsaved: AtomicBool,
    outside_choices: Mutex<u64>,
    panel_wake_word: OnceLock<bool>,
    status: Mutex<&'static str>,
    changes: AtomicU64,
    previews: AtomicU64,
    presses: Mutex<Presses>,
    session: Mutex<Option<Arc<Control>>>,
    fillers: Fillers,
    facts: Mutex<Slot>,
    trouble_changed: Condvar,
    trouble_thread: OnceLock<bool>,
    link: OnceLock<Link>,
    ui: Mutex<Ui>,
    levels: Arc<AtomicBool>,
}

#[derive(Default)]
struct Slot {
    facts: Facts,
    published: Option<(Facts, Mode, bool)>,
    trouble: u64,
}

#[derive(Clone)]
pub struct Voice {
    shared: Arc<Shared>,
}

impl Voice {
    pub fn load() -> Self {
        let voice = Voice::open();
        voice.follow_sounds();
        voice.fillers().start();
        voice
    }

    pub fn fillers(&self) -> &Fillers {
        &self.shared.fillers
    }

    fn follow_sounds(&self) {
        let wanting = self.clone();
        let notifying = self.clone();
        let restored = self.stored_sound_set();
        let spawned = thread::Builder::new()
            .name("voice-sounds".into())
            .spawn(move || sounds::follow_custom_directory(restored, move || wanting.stored_sound_set() == SoundSet::Custom, move || notifying.changed()));
        if let Err(error) = spawned {
            crate::log_warning!("voice: cannot prepare the sound sets, the Classic sounds play: {error}");
        }
    }

    fn open() -> Self {
        let settings = fs::read_to_string(SETTINGS_FILE).map_or_else(|_| Settings::default(), |text| parse_settings(&text));
        if !storage::ready() {
            crate::log_notice!("voice: the microphone counts as muted until storage is ready");
            let voice = Voice::new(settings, true, MuteFile::Unread);
            let waiting = voice.clone();
            let spawned = thread::Builder::new().name("voice-mute".into()).spawn(move || {
                storage::wait_until_ready("voice: the microphone mute");
                waiting.storage_ready(fs::read_to_string(MUTE_FILE));
            });
            if let Err(error) = spawned {
                crate::log_warning!("voice: cannot wait for storage, the microphone stays muted: {error}");
            }
            return voice;
        }
        let muted = parse_mute(fs::read_to_string(MUTE_FILE));
        if muted {
            crate::log_info!("voice: the microphone is muted");
        }
        Voice::new(settings, muted, MuteFile::Read)
    }

    #[cfg(test)]
    pub(crate) fn unmuted() -> Self {
        Voice::new(Settings::default(), false, MuteFile::Read)
    }

    fn new(settings: Settings, muted: bool, file: MuteFile) -> Self {
        Voice {
            shared: Arc::new(Shared {
                settings: Mutex::new(settings.clone()),
                stored: Mutex::new(settings),
                mixer: Mutex::new(()),
                muted: AtomicBool::new(muted),
                mutings: AtomicU64::new(0),
                mute_gate: Mutex::new(file),
                mute_store: Mutex::new(None),
                mute_unsaved: AtomicBool::new(false),
                settings_unsaved: AtomicBool::new(false),
                outside_choices: Mutex::new(0),
                panel_wake_word: OnceLock::new(),
                status: Mutex::new(STATUS_DISCONNECTED),
                changes: AtomicU64::new(0),
                previews: AtomicU64::new(0),
                presses: Mutex::new(Presses::default()),
                session: Mutex::new(None),
                fillers: Fillers::default(),
                facts: Mutex::new(Slot::default()),
                trouble_changed: Condvar::new(),
                trouble_thread: OnceLock::new(),
                link: OnceLock::new(),
                ui: Mutex::new(Ui::default()),
                levels: Arc::new(AtomicBool::new(false)),
            }),
        }
    }

    pub fn mode(&self) -> Mode {
        self.shared.settings.lock().unwrap().mode
    }

    #[cfg(test)]
    pub fn active_mode(&self) -> Mode {
        if self.muted() {
            Mode::Off
        } else {
            self.mode()
        }
    }

    pub fn wake_word_mode(&self) -> Option<Mode> {
        let remembered = self.shared.settings.lock().unwrap().wake_word_mode;
        remembered.or_else(|| self.panel_wake_word_installed().then_some(Mode::PanelWakeWord))
    }

    fn panel_wake_word_installed(&self) -> bool {
        *self.shared.panel_wake_word.get_or_init(|| !installed_wake_words(Path::new(listener::MODEL_DIRECTORY)).is_empty())
    }

    pub fn muted(&self) -> bool {
        self.shared.muted.load(Ordering::SeqCst)
    }

    pub fn outside_choices(&self) -> u64 {
        *self.shared.outside_choices.lock().unwrap()
    }

    pub fn choose_unless_overtaken<T>(&self, seen: u64, choose: impl FnOnce(&Voice) -> T) -> Option<T> {
        let choices = self.shared.outside_choices.lock().unwrap();
        (*choices == seen).then(|| choose(self))
    }

    fn choose_from_outside<T>(&self, choose: impl FnOnce(&Voice) -> T) -> T {
        let mut choices = self.shared.outside_choices.lock().unwrap();
        *choices += 1;
        choose(self)
    }

    pub fn mutings(&self) -> u64 {
        self.shared.mutings.load(Ordering::SeqCst)
    }

    pub fn set_muted(&self, muted: bool) {
        if self.choose_from_outside(|voice| voice.choose_mute(muted)) {
            self.store_mute();
        }
        self.changed();
    }

    pub fn choose_mute(&self, muted: bool) -> bool {
        let mut gate = self.shared.mute_gate.lock().unwrap();
        let changed = self.shared.muted.swap(muted, Ordering::SeqCst) != muted;
        if changed && muted {
            self.shared.mutings.fetch_add(1, Ordering::SeqCst);
        }
        let chosen_first = *gate == MuteFile::Unread;
        if chosen_first {
            *gate = MuteFile::Chosen;
        }
        drop(gate);
        if changed {
            crate::log_info!("voice: microphone {}", if muted { "muted" } else { "unmuted" });
            self.changed();
        }
        changed || chosen_first || self.shared.mute_unsaved.load(Ordering::SeqCst)
    }

    pub fn store_mute(&self) {
        let mut store = self.shared.mute_store.lock().unwrap();
        let unsaved = if *self.shared.mute_gate.lock().unwrap() == MuteFile::Read {
            let stored = storage::write_durably(MUTE_FILE, if self.muted() { b"on\n" } else { b"off\n" });
            if let Err(error) = &stored {
                let now = Instant::now();
                if store.is_none_or(|warned_at| now.duration_since(warned_at) >= MUTE_WARNING_EVERY) {
                    *store = Some(now);
                    crate::log_warning!("voice: cannot store the microphone mute: {error}");
                }
            }
            stored.is_err()
        } else {
            true
        };
        let was_unsaved = self.shared.mute_unsaved.swap(unsaved, Ordering::SeqCst);
        drop(store);
        if was_unsaved != unsaved {
            self.changed();
        }
    }

    fn storage_ready(&self, read: io::Result<String>) {
        let mut gate = self.shared.mute_gate.lock().unwrap();
        let file = std::mem::replace(&mut *gate, MuteFile::Read);
        if file == MuteFile::Unread {
            let muted = parse_mute(read);
            self.shared.muted.store(muted, Ordering::SeqCst);
            crate::log_info!("voice: storage is ready, the microphone is {}", if muted { "muted" } else { "unmuted" });
        }
        drop(gate);
        if file == MuteFile::Chosen {
            self.store_mute();
        }
        self.changed();
    }

    pub fn unless_muted<T>(&self, open: impl FnOnce() -> T) -> Option<T> {
        let _gate = self.shared.mute_gate.lock().unwrap();
        (!self.muted()).then(open)
    }

    pub fn gain(&self) -> i32 {
        self.shared.settings.lock().unwrap().gain
    }

    pub fn wake_sound(&self) -> bool {
        self.shared.settings.lock().unwrap().wake_sound
    }

    pub fn thinking_sound(&self) -> bool {
        self.shared.settings.lock().unwrap().thinking_sound
    }

    pub fn follow_up(&self) -> FollowUp {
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

    pub fn wake_words(&self) -> Vec<String> {
        self.shared.settings.lock().unwrap().wake_words.clone()
    }

    pub fn wake_sensitivity(&self) -> Sensitivity {
        self.shared.settings.lock().unwrap().wake_sensitivity
    }

    fn stored_sound_set(&self) -> SoundSet {
        self.shared.settings.lock().unwrap().sound_set
    }

    pub fn sound_set(&self) -> SoundSet {
        self.stored_sound_set().resolved(sounds::custom_valid())
    }

    pub fn custom_sound_set_valid(&self) -> bool {
        sounds::custom_valid()
    }

    pub fn choose_sound_set(&self, set: SoundSet) {
        let listed = sounds::custom_valid();
        sounds::prepare(set);
        if sounds::custom_valid() != listed {
            self.changed();
        }
        if set == SoundSet::Custom && !sounds::custom_valid() {
            crate::log_notice!("voice: the Custom sound set was not chosen, it has no valid files");
            return;
        }
        self.update(|settings| settings.sound_set = set);
        self.shared.previews.fetch_add(1, Ordering::SeqCst);
    }

    pub fn preview_requests(&self) -> u64 {
        self.shared.previews.load(Ordering::SeqCst)
    }

    pub fn set_wake_sensitivity(&self, sensitivity: Sensitivity) {
        self.update(|settings| settings.wake_sensitivity = sensitivity);
    }

    pub fn set_wake_words<'a>(&self, ids: impl IntoIterator<Item = &'a str>) {
        let wake_words = clean_wake_words(ids);
        self.update(|settings| settings.wake_words = wake_words.clone());
    }

    pub fn attach(&self, link: Link) {
        let mut slot = self.shared.facts.lock().unwrap();
        if self.shared.link.set(link).is_ok() {
            self.publish(&mut slot);
        }
    }

    fn publish(&self, slot: &mut Slot) {
        let Some(link) = self.shared.link.get() else {
            return;
        };
        let current = (slot.facts, self.mode(), self.muted());
        if slot.published != Some(current) {
            link.publish_voice(slot.facts.line(current.1, current.2));
            slot.published = Some(current);
        }
    }

    fn event(&self, line: String) {
        self.push(line, false);
    }

    fn push(&self, line: String, level: bool) {
        if let Some(link) = self.shared.link.get() {
            link.push_event(line, level);
        }
    }

    pub(crate) fn trouble(&self) -> Notify {
        let voice = self.clone();
        Arc::new(move || voice.count_audio_trouble())
    }

    fn count_audio_trouble(&self) {
        let mut slot = self.shared.facts.lock().unwrap();
        slot.trouble += 1;
        if *self.shared.trouble_thread.get_or_init(|| self.start_trouble_publisher()) {
            self.shared.trouble_changed.notify_one();
        } else {
            slot.facts.audio_trouble = slot.trouble;
            self.publish(&mut slot);
        }
    }

    fn start_trouble_publisher(&self) -> bool {
        let shared = Arc::downgrade(&self.shared);
        let spawned = thread::Builder::new().name("voice-trouble".into()).spawn(move || {
            while let Some(shared) = shared.upgrade() {
                let voice = Voice { shared };
                voice.publish_audio_trouble();
                thread::sleep(TROUBLE_GAP);
            }
        });
        match spawned {
            Ok(_) => true,
            Err(error) => {
                crate::log_warning!("voice: cannot start the audio trouble publisher, every count is published at once: {error}");
                false
            }
        }
    }

    fn publish_audio_trouble(&self) {
        let mut slot = self.shared.facts.lock().unwrap();
        while slot.facts.audio_trouble == slot.trouble {
            let (waited, _) = self.shared.trouble_changed.wait_timeout(slot, TROUBLE_IDLE).unwrap();
            slot = waited;
            if Arc::strong_count(&self.shared) == 1 {
                return;
            }
        }
        slot.facts.audio_trouble = slot.trouble;
        self.publish(&mut slot);
    }

    pub(crate) fn facts(&self) -> Facts {
        self.shared.facts.lock().unwrap().facts
    }

    pub(crate) fn levels_flag(&self) -> Arc<AtomicBool> {
        self.shared.levels.clone()
    }

    pub(crate) fn levels_wanted(&self) -> bool {
        self.shared.levels.load(Ordering::SeqCst)
    }

    pub(crate) fn report_in_level(&self, level: u8) {
        self.push(levels::level_line(self.facts().run, Some(level), None, clock::monotonic_ms()), true);
    }

    pub(crate) fn report_out_level(&self, level: u8, at: Instant) {
        self.push(levels::level_line(self.facts().run, None, Some(level), levels::monotonic_ms(at)), true);
    }

    pub(crate) fn report_filler(&self, at: Instant, until: Instant, envelope: Vec<u8>) {
        self.event(levels::filler_line(self.facts().run, levels::monotonic_ms(at), levels::monotonic_ms(until), &envelope));
    }

    pub(crate) fn report_heard(&self, run: u64, text: &str) {
        if self.shared.ui.lock().unwrap().screen {
            self.event(levels::heard_line(run, text));
        }
    }

    pub(crate) fn update_facts<T>(&self, change: impl FnOnce(&mut Facts) -> T) -> T {
        let mut slot = self.shared.facts.lock().unwrap();
        let changed = change(&mut slot.facts);
        self.publish(&mut slot);
        changed
    }

    fn reset_facts(&self, control: &Arc<Control>) {
        let current = self.shared.session.lock().unwrap();
        if current.as_ref().is_none_or(|current| Arc::ptr_eq(current, control)) {
            self.update_facts(|facts| *facts = facts.resting());
        }
    }

    pub(crate) fn report_outcome(&self, outcome: Outcome) {
        self.update_facts(|facts| facts.outcome = Some(outcome));
        self.event(outcome.event());
    }

    pub(crate) fn refuse(&self, refusal: Refusal) {
        self.event(refusal.event());
    }

    pub(crate) fn indicator(&self, run: u64) -> (Option<Instant>, u64) {
        let ui = self.shared.ui.lock().unwrap();
        (ui.confirmed(run), ui.left)
    }

    pub(crate) fn wake_badge(&self) -> (Option<(Instant, u64)>, Option<Instant>, u64, u64) {
        let ui = self.shared.ui.lock().unwrap();
        (ui.wake_confirmed(), ui.connected_at(), ui.left, ui.screens)
    }

    pub(crate) fn take_stops(&self) -> Vec<(u64, Option<u64>)> {
        self.shared.ui.lock().unwrap().take_stops()
    }

    pub fn command(&self, input: Input) {
        let mut ui = self.shared.ui.lock().unwrap();
        ui.apply(input);
        self.shared.levels.store(ui.levels, Ordering::SeqCst);
    }

    pub fn status(&self) -> &'static str {
        match (self.muted(), self.shared.mute_unsaved.load(Ordering::SeqCst)) {
            (true, true) => STATUS_MUTE_NOT_SAVED,
            (true, false) => STATUS_MUTED,
            (false, _) if self.settings_unsaved() => STATUS_SETTINGS_NOT_SAVED,
            (false, _) => *self.shared.status.lock().unwrap(),
        }
    }

    fn set_status(&self, status: &'static str) {
        let mut current = self.shared.status.lock().unwrap();
        if *current != status {
            *current = status;
            drop(current);
            self.changed();
        }
    }

    fn changed(&self) {
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
        crate::push::notify();
        self.publish(&mut self.shared.facts.lock().unwrap());
    }

    pub fn set_wake_sound(&self, on: bool) {
        self.update(|settings| settings.wake_sound = on);
    }

    pub fn set_thinking_sound(&self, on: bool) {
        self.update(|settings| settings.thinking_sound = on);
    }

    pub fn filler_words(&self) -> bool {
        self.shared.settings.lock().unwrap().filler_words
    }

    pub fn set_filler_words(&self, on: bool) {
        self.update(|settings| settings.filler_words = on);
    }

    pub fn set_follow_up(&self, choice: FollowUp) {
        self.update(|settings| settings.follow_up = choice);
    }

    pub fn set_speaker_tuning(&self, on: bool) {
        self.update(|settings| settings.speaker_tuning = on);
    }

    pub fn set_volume(&self, volume: u32) {
        self.drag_volume(volume);
        self.store_settings();
    }

    pub fn drag_volume(&self, volume: u32) {
        self.shared.settings.lock().unwrap().volume = volume.min(MAXIMUM_VOLUME);
        self.changed();
        self.apply_volume();
    }

    pub fn apply_volume(&self) {
        let _mixer = self.shared.mixer.lock().unwrap();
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

    fn replace_session(&self, control: Arc<Control>) -> Option<Arc<Control>> {
        self.shared.session.lock().unwrap().replace(control)
    }

    fn end_session(&self, control: &Arc<Control>) {
        let mut current = self.shared.session.lock().unwrap();
        if current.as_ref().is_some_and(|current| Arc::ptr_eq(current, control)) {
            *current = None;
        }
    }

    fn report_session(&self, control: &Arc<Control>, status: &'static str) {
        let current = self.shared.session.lock().unwrap();
        if current.as_ref().is_some_and(|current| Arc::ptr_eq(current, control)) {
            self.set_status(status);
        }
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
        self.choose_from_outside(|voice| voice.choose_mode(mode));
        self.store_settings();
    }

    pub fn choose_mode(&self, mode: Mode) {
        self.shared.settings.lock().unwrap().choose(mode);
        self.changed();
    }

    pub fn store_settings(&self) {
        self.update(|_| {});
    }

    pub fn settings_unsaved(&self) -> bool {
        self.shared.settings_unsaved.load(Ordering::SeqCst)
    }

    pub fn set_gain(&self, gain: i32) {
        self.update(|settings| settings.gain = gain.clamp(MINIMUM_GAIN, MAXIMUM_GAIN));
    }

    fn update(&self, change: impl Fn(&mut Settings)) {
        let mut stored = self.shared.stored.lock().unwrap();
        let mut next = self.shared.settings.lock().unwrap().clone();
        change(&mut next);
        let written = match next != *stored {
            false => true,
            true => match storage::write_durably(SETTINGS_FILE, format_settings(&next).as_bytes()) {
                Ok(()) => {
                    *stored = next;
                    true
                }
                Err(error) => {
                    if !self.settings_unsaved() {
                        crate::log_warning!("voice: cannot store the settings: {error}");
                    }
                    false
                }
            },
        };
        if written {
            change(&mut self.shared.settings.lock().unwrap());
        }
        let unsaved = !written && *self.shared.settings.lock().unwrap() != *stored;
        self.shared.settings_unsaved.store(unsaved, Ordering::SeqCst);
        drop(stored);
        self.changed();
    }
}

pub fn listen(device: &Device) {
    if device.voice.request_listen() {
        return;
    }
    if device.voice.muted() {
        crate::log_notice!("voice: Listen refused while muted");
        device.voice.refuse(Refusal::Muted);
        session::play_error_tone(device);
    } else if device.voice.mode() == Mode::Off {
        device.voice.refuse(Refusal::Off);
    } else {
        crate::log_notice!("voice: Listen while Home Assistant has no voice session, playing the error tone");
        device.voice.refuse(Refusal::NoSession);
        session::play_error_tone(device);
    }
}

pub fn play_volume_tick(device: &Device) {
    let media_playing = matches!(device.media.state(), crate::media::State::Playing | crate::media::State::Announcing);
    if !media_playing && !device.media.speaker().voice_active() {
        session::play_aside(device, sounds::pcm(device.voice.sound_set(), sounds::Sound::Tick));
    }
}

pub fn wake_word_configuration(voice: &Voice) -> VoiceAssistantConfigurationResponse {
    configuration_for(&installed_wake_words(Path::new(listener::MODEL_DIRECTORY)), &voice.wake_words())
}

pub fn set_wake_word_configuration(voice: &Voice, data: &[u8]) {
    let Ok(request) = VoiceAssistantSetConfiguration::decode(data) else {
        return;
    };
    let installed = installed_wake_words(Path::new(listener::MODEL_DIRECTORY));
    voice.set_wake_words(chosen(&installed, &request.active_wake_words));
}

fn chosen<'a>(installed: &[InstalledWakeWord], ids: &'a [String]) -> Vec<&'a str> {
    ids.iter().map(String::as_str).filter(|id| installed.iter().any(|word| word.id == *id)).collect()
}

fn configuration_for(installed: &[InstalledWakeWord], active: &[String]) -> VoiceAssistantConfigurationResponse {
    VoiceAssistantConfigurationResponse {
        available_wake_words: installed
            .iter()
            .map(|word| VoiceAssistantWakeWord { id: word.id.clone(), wake_word: word.phrase.clone(), trained_languages: word.languages.clone() })
            .collect(),
        active_wake_words: chosen(installed, active).into_iter().map(str::to_string).collect(),
        max_active_wake_words: MAX_ACTIVE_WAKE_WORDS as u32,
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
    use std::thread;

    #[test]
    fn the_audio_trouble_count_never_falls_while_readers_count_at_once_and_ends_complete() {
        let voice = Voice::unmuted();
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let notify = voice.trouble();
                thread::spawn(move || (0..500).for_each(|_| notify()))
            })
            .collect();
        let mut last = 0;
        while readers.iter().any(|reader| !reader.is_finished()) {
            let seen = voice.facts().audio_trouble;
            assert!(seen >= last, "{seen} after {last}");
            last = seen;
        }
        readers.into_iter().for_each(|reader| reader.join().unwrap());
        let deadline = Instant::now() + Duration::from_secs(3);
        while voice.facts().audio_trouble != 2000 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(voice.facts().audio_trouble, 2000);
    }

    #[test]
    fn ui_commands_and_closes_are_applied_without_a_session() {
        use super::commands::Command;
        let voice = Voice::unmuted();
        for connection in 0..200 {
            voice.command(Input::Command(connection, Command::Levels(true)));
            voice.command(Input::Closed(connection));
        }
        assert_eq!(voice.shared.ui.lock().unwrap().connection, None);
    }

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
        assert_eq!(
            parse_settings(""),
            Settings {
                mode: Mode::Off,
                gain: DEFAULT_GAIN,
                wake_sound: true,
                volume: 85,
                speaker_tuning: true,
                echo_cancellation: None,
                follow_up: FollowUp::Off,
                wake_words: vec!["okay_nabu".to_string()],
                wake_word_mode: None,
                wake_sensitivity: Sensitivity::Moderately,
                sound_set: SoundSet::Classic,
                thinking_sound: true,
                filler_words: true,
            }
        );
        assert_eq!(parse_settings("mode=wake-word\ngain=12\n"), Settings { mode: Mode::WakeWord, gain: 12, wake_word_mode: Some(Mode::WakeWord), ..defaults.clone() });
        assert_eq!(parse_settings("mode=button\ngain=99\nvolume=150\n"), Settings { mode: Mode::Button, gain: MAXIMUM_GAIN, volume: 100, ..defaults.clone() });
        assert_eq!(parse_settings("mode=loud\ngain=x\nwake-sound=off\n"), Settings { mode: Mode::Off, gain: DEFAULT_GAIN, wake_sound: false, ..defaults.clone() });
        assert_eq!(parse_settings("speaker-tuning=off\n"), Settings { speaker_tuning: false, ..defaults.clone() });
        assert_eq!(parse_settings("thinking-sound=off\n"), Settings { thinking_sound: false, ..defaults.clone() });
        assert_eq!(parse_settings("thinking-sound=maybe\n"), defaults);
        assert_eq!(parse_settings("filler-words=off\n"), Settings { filler_words: false, ..defaults.clone() });
    }

    #[test]
    fn a_stored_reduce_motion_line_is_ignored() {
        let settings = Settings { mode: Mode::Button, gain: 7, ..Settings::default() };
        let stored = format!("{}reduce-motion=on\n", format_settings(&settings));
        assert_eq!(parse_settings(&stored), settings);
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
        assert_eq!(parse_settings(&format_settings(&silent)), silent);
    }

    #[test]
    fn settings_round_trip() {
        for mode in Mode::ALL {
            for wake_word_mode in [Some(Mode::WakeWord), Some(Mode::PanelWakeWord)] {
                let wake_words = vec!["hey_jarvis".into(), "okay_nabu".into()];
                let settings = Settings { mode, gain: 7, wake_sound: false, volume: 40, speaker_tuning: false, echo_cancellation: None, follow_up: FollowUp::EveryAnswer, wake_words, wake_word_mode, wake_sensitivity: Sensitivity::Very, sound_set: SoundSet::Glass, thinking_sound: false, filler_words: false };
                assert_eq!(parse_settings(&format_settings(&settings)), settings);
            }
        }
        for (preset, _) in ECHO_CANCELLATION {
            let settings = Settings { echo_cancellation: preset, ..Settings::default() };
            assert_eq!(parse_settings(&format_settings(&settings)), settings);
        }
        for wake_sensitivity in Sensitivity::ALL {
            let settings = Settings { wake_sensitivity, ..Settings::default() };
            assert_eq!(parse_settings(&format_settings(&settings)), settings);
        }
    }

    #[test]
    fn the_wake_word_sensitivity_defaults_to_moderately_sensitive() {
        assert_eq!(parse_settings("version=2\nmode=panel-wake-word\n").wake_sensitivity, Sensitivity::Moderately);
        assert_eq!(parse_settings("wake-sensitivity=slightly\n").wake_sensitivity, Sensitivity::Slightly);
        assert_eq!(parse_settings("wake-sensitivity=very\n").wake_sensitivity, Sensitivity::Very);
        assert_eq!(parse_settings("wake-sensitivity=loud\n").wake_sensitivity, DEFAULT_SENSITIVITY);
        assert_eq!(Sensitivity::from_label("Moderately sensitive"), Some(Sensitivity::Moderately));
        assert_eq!(Sensitivity::from_label("moderately"), None);
    }

    #[test]
    fn the_wake_word_mode_is_the_last_one_chosen_and_comes_from_an_older_file() {
        assert_eq!(parse_settings("").wake_word_mode, None);
        assert_eq!(parse_settings("mode=button\n").wake_word_mode, None);
        assert_eq!(parse_settings("mode=panel-wake-word\n").wake_word_mode, Some(Mode::PanelWakeWord));
        assert_eq!(parse_settings("mode=button\nwake-word-mode=wake-word\n").wake_word_mode, Some(Mode::WakeWord));
        assert_eq!(parse_settings("mode=off\nwake-word-mode=button\n").wake_word_mode, None);
        assert_eq!(parse_settings("mode=wake-word\nwake-word-mode=panel-wake-word\n").wake_word_mode, Some(Mode::PanelWakeWord));
        let mut settings = Settings::default();
        for (mode, remembered) in [(Mode::WakeWord, Mode::WakeWord), (Mode::Off, Mode::WakeWord), (Mode::PanelWakeWord, Mode::PanelWakeWord), (Mode::Button, Mode::PanelWakeWord)] {
            settings.choose(mode);
            assert_eq!((settings.mode, settings.wake_word_mode), (mode, Some(remembered)));
        }
        assert!(format_settings(&Settings::default()).contains("\nwake-word-mode=\n"));
    }

    #[test]
    fn no_mute_file_is_unmuted_and_anything_but_off_is_muted() {
        let missing = || Err(io::Error::from(io::ErrorKind::NotFound));
        assert!(!parse_mute(missing()));
        assert!(!parse_mute(Ok("off\n".into())));
        assert!(!parse_mute(Ok("off".into())));
        for text in ["on\n", "", "\n", "of", "OFF", "yes", "off\noff"] {
            assert!(parse_mute(Ok(text.into())), "{text:?}");
        }
        for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidData, io::ErrorKind::Other] {
            assert!(parse_mute(Err(io::Error::from(kind))), "{kind:?}");
        }
    }

    #[test]
    fn the_microphone_counts_as_muted_until_storage_is_ready_and_then_follows_the_file() {
        let after_storage = |read: io::Result<String>| {
            let voice = Voice::new(Settings::default(), true, MuteFile::Unread);
            assert!(voice.muted());
            assert_eq!(voice.status(), STATUS_MUTED);
            voice.storage_ready(read);
            voice.muted()
        };
        assert!(!after_storage(Err(io::Error::from(io::ErrorKind::NotFound))));
        assert!(!after_storage(Ok("off\n".into())));
        assert!(after_storage(Ok("on\n".into())));
        assert!(after_storage(Err(io::Error::from(io::ErrorKind::PermissionDenied))));
    }

    #[test]
    fn a_mode_from_home_assistant_is_in_memory_before_its_write_so_a_later_panel_choice_wins() {
        let voice = Voice::unmuted();
        let writing = voice.shared.stored.lock().unwrap();
        let home_assistant = {
            let voice = voice.clone();
            thread::spawn(move || voice.set_mode(Mode::WakeWord))
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while voice.mode() != Mode::WakeWord && Instant::now() < deadline {
            thread::yield_now();
        }
        assert_eq!(voice.mode(), Mode::WakeWord);
        voice.choose_mode(Mode::Off);
        drop(writing);
        home_assistant.join().unwrap();
        assert_eq!(voice.mode(), Mode::Off);
    }

    #[test]
    fn a_stored_custom_set_without_files_reads_as_classic_and_stays_stored() {
        let voice = Voice::new(Settings { sound_set: SoundSet::Custom, ..Settings::default() }, false, MuteFile::Read);
        assert_eq!(voice.stored_sound_set(), SoundSet::Custom);
        assert_eq!(voice.sound_set(), SoundSet::Classic);
        assert!(format_settings(&voice.shared.settings.lock().unwrap()).contains("\nsound-set=custom\n"));
        assert!(!sound_set_labels().contains(&"Custom".to_string()));
    }

    #[test]
    fn choosing_custom_without_files_changes_nothing() {
        let voice = Voice::new(Settings { sound_set: SoundSet::Wood, ..Settings::default() }, false, MuteFile::Read);
        let previews = voice.preview_requests();
        voice.choose_sound_set(SoundSet::Custom);
        assert_eq!(voice.sound_set(), SoundSet::Wood);
        assert_eq!(voice.preview_requests(), previews);
    }

    #[test]
    fn unsaved_settings_show_in_the_status_after_the_mute() {
        let voice = Voice::unmuted();
        voice.shared.settings_unsaved.store(true, Ordering::SeqCst);
        assert_eq!(voice.status(), STATUS_SETTINGS_NOT_SAVED);
        voice.choose_mute(true);
        assert_eq!(voice.status(), STATUS_MUTED);
    }

    #[test]
    fn a_mute_chosen_before_storage_is_ready_wins_over_the_file() {
        for (chosen, file) in [(true, "off\n"), (false, "on\n")] {
            let voice = Voice::new(Settings::default(), true, MuteFile::Unread);
            let changes = voice.changes();
            voice.set_muted(chosen);
            assert_eq!(voice.muted(), chosen);
            assert!(voice.shared.mute_unsaved.load(Ordering::SeqCst));
            voice.storage_ready(Ok(file.into()));
            assert_eq!(voice.muted(), chosen);
            assert!(voice.changes() > changes);
        }
    }

    #[test]
    fn the_sound_set_defaults_to_classic_and_unknown_values_fall_back_to_it() {
        assert_eq!(Settings::default().sound_set, SoundSet::Classic);
        assert_eq!(parse_settings("").sound_set, SoundSet::Classic);
        assert_eq!(parse_settings("sound-set=bell\n").sound_set, SoundSet::Classic);
        assert_eq!(parse_settings("sound-set=Wood\n").sound_set, SoundSet::Classic);
        assert_eq!(parse_settings("sound-set=\n").sound_set, SoundSet::Classic);
        assert!(format_settings(&Settings::default()).contains("\nsound-set=classic\n"));
        for set in SoundSet::ALL {
            let settings = Settings { sound_set: set, ..Settings::default() };
            assert_eq!(parse_settings(&format_settings(&settings)).sound_set, set);
            assert_eq!(parse_settings(&format!("sound-set={}\n", set.as_str())).sound_set, set);
        }
        assert_eq!(parse_settings("sound-set=custom\n").sound_set, SoundSet::Custom);
        assert!(format_settings(&Settings { sound_set: SoundSet::Custom, ..Settings::default() }).contains("\nsound-set=custom\n"));
    }

    #[test]
    fn follow_up_defaults_to_off_and_an_earlier_on_stays_after_questions() {
        for text in ["", "version=3\nmode=button\nwake-sound=on\n", "follow-up=yes\n", "follow-up=off\n"] {
            assert_eq!(parse_settings(text).follow_up, FollowUp::Off, "{text}");
        }
        assert_eq!(parse_settings("follow-up=on\n").follow_up, FollowUp::Questions);
        assert_eq!(parse_settings("follow-up=every-answer\n").follow_up, FollowUp::EveryAnswer);
        assert!(format_settings(&Settings::default()).contains("\nfollow-up=off\n"));
        for choice in FollowUp::ALL {
            assert_eq!(FollowUp::from_label(choice.label()), Some(choice));
        }
    }

    #[test]
    fn echo_cancellation_defaults_to_off() {
        assert_eq!(Settings::default().echo_cancellation, None);
        assert_eq!(parse_settings("mode=wake-word\n").echo_cancellation, None);
        assert_eq!(parse_settings("echo-cancellation=balanced\n").echo_cancellation, Some(Preset::Balanced));
        assert_eq!(parse_settings("echo-cancellation=near\n").echo_cancellation, Some(Preset::Near));
        assert_eq!(parse_settings("echo-cancellation=strong\n").echo_cancellation, Some(Preset::Strong));
        assert_eq!(parse_settings("echo-cancellation=on\n").echo_cancellation, None);
        assert!(format_settings(&Settings::default()).contains("\necho-cancellation=off\n"));
    }

    #[test]
    fn wake_words_default_to_okay_nabu_and_keep_two_clean_ids() {
        assert_eq!(parse_settings("mode=panel-wake-word\n").mode, Mode::PanelWakeWord);
        assert_eq!(parse_settings("").wake_words, vec!["okay_nabu"]);
        assert_eq!(parse_settings("wake-words=\n").wake_words, Vec::<String>::new());
        assert_eq!(parse_settings("wake-words= hey_jarvis ,okay_nabu,alexa\n").wake_words, vec!["hey_jarvis", "okay_nabu"]);
        assert_eq!(parse_settings("wake-words=okay_nabu,okay_nabu,alexa\n").wake_words, vec!["okay_nabu", "alexa"]);
        assert_eq!(parse_settings("wake-words=../x,Okay,a b,okay_nabu\n").wake_words, vec!["okay_nabu"]);
        assert_eq!(clean_wake_words(["x".repeat(65).as_str(), "y".repeat(64).as_str()]), vec!["y".repeat(64)]);
        let none = Settings { wake_words: Vec::new(), ..Settings::default() };
        assert_eq!(parse_settings(&format_settings(&none)), none);
    }

    #[test]
    fn only_the_two_wake_word_modes_listen_all_the_time() {
        assert_eq!(Mode::ALL.iter().filter(|mode| mode.listens_continuously()).count(), 2);
        assert!(Mode::PanelWakeWord.listens_continuously() && Mode::WakeWord.listens_continuously());
        assert_eq!(Mode::ALL[0], Mode::Off);
    }

    #[test]
    fn offers_the_installed_wake_words_and_reports_only_installed_active_ones() {
        let installed = vec![
            InstalledWakeWord { id: "hey_jarvis".into(), phrase: "Hey Jarvis".into(), languages: vec!["en".into()] },
            InstalledWakeWord { id: "okay_nabu".into(), phrase: "Okay Nabu".into(), languages: vec!["en".into(), "de".into()] },
        ];
        let configuration = configuration_for(&installed, &["alexa".to_string(), "okay_nabu".to_string()]);
        assert_eq!(configuration.max_active_wake_words, 2);
        assert_eq!(configuration.active_wake_words, vec!["okay_nabu"]);
        assert_eq!(configuration.available_wake_words.len(), 2);
        assert_eq!(configuration.available_wake_words[1].wake_word, "Okay Nabu");
        assert_eq!(configuration.available_wake_words[1].trained_languages, vec!["en", "de"]);
        assert!(configuration_for(&[], &["okay_nabu".to_string()]).active_wake_words.is_empty());
        assert_eq!(chosen(&installed, &["x".into(), "hey_jarvis".into(), "okay_nabu".into()]), vec!["hey_jarvis", "okay_nabu"]);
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
        let voice = Voice::unmuted();
        assert!(!voice.request_listen());
        let seen = voice.open_session();
        assert_eq!(seen, 1);
        assert!(voice.request_listen());
        assert!(voice.last_listen().is_some());
        assert_ne!(voice.close_session(), seen);
        assert!(!voice.request_listen());
    }

    #[test]
    fn announces_voice_speaker_api_audio_timers_and_announcements() {
        assert_eq!(FEATURES, 0b1_1111);
    }
}
