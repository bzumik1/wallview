use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::brightness::Phase;
use crate::clock;
use crate::device::Device;
use crate::settings::{self, LightCommand, Setting};
use crate::storage;

const SETTINGS_FILE: &str = "/data/wallview/screensaver";
const TICK: Duration = Duration::from_millis(100);
const CLOCK_CHECK: Duration = Duration::from_secs(1);
const PRESENCE_REARM: Duration = Duration::from_secs(5);
const UI_GRACE: Duration = Duration::from_secs(10);
const VOICE_RETURN: Duration = Duration::from_secs(10);
pub const MINIMUM_DELAY: u32 = 30;
pub const MAXIMUM_DELAY: u32 = 3600;
pub const DEFAULT_DELAY: u32 = 120;
const TOUCHSCREEN: &str = "WallView touchscreen";
const INPUT_CLASS: &str = "/sys/class/input";
const INPUT_DEVICES: &str = "/dev/input";
const RESCAN: Duration = Duration::from_secs(5);
const REOPEN: Duration = Duration::from_secs(1);
const REPLACED_CHECK: Duration = Duration::from_secs(1);
const EVENTS_PER_READ: usize = 64;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const BTN_TOUCH: u16 = 0x14a;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const ABS_MT_SLOT: usize = 0x2f;
const ABS_MT_POSITION_X: usize = 0x35;
const ABS_MT_POSITION_Y: usize = 0x36;
const INPUT_PROP_DIRECT: usize = 0x01;
const BUS_VIRTUAL: u16 = 0x06;
const HOLDING_SCREENS: [&str; 8] = ["prompt", "update", "restart", "identify", "info", "setup", "control-centre", "voice"];
const WAKING_SCREENS: [&str; 2] = ["prompt", "identify"];
const SLEEP_SCREENS: [&str; 2] = ["screensaver", "display-off"];
const SCREENS: [(&str, &str); 16] = [
    ("boot", "boot"),
    ("setup", "setup"),
    ("offline", "offline"),
    ("info", "info"),
    ("signed-out", "signed out"),
    ("dashboard-problem", "dashboard problem"),
    ("dashboard", "dashboard"),
    ("prompt", "prompt"),
    ("update", "update"),
    ("restart", "restart"),
    ("identify", "identify"),
    ("wifi-changed", "wi-fi changed"),
    ("screensaver", "screensaver"),
    ("display-off", "display off"),
    ("control-centre", "control centre"),
    ("voice", "voice"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Off,
    Black,
    Clock,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Off, Mode::Black, Mode::Clock];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::Black => "Black",
            Mode::Clock => "Clock",
        }
    }

    pub fn from_label(label: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.label() == label)
    }

    fn key(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Black => "black",
            Mode::Clock => "clock",
        }
    }

    fn from_key(key: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.key() == key)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ClockStyle {
    #[default]
    Digits,
    Analog,
}

impl ClockStyle {
    pub const ALL: [ClockStyle; 2] = [ClockStyle::Digits, ClockStyle::Analog];

    pub fn label(self) -> &'static str {
        match self {
            ClockStyle::Digits => "Digits",
            ClockStyle::Analog => "Analog",
        }
    }

    pub fn from_label(label: &str) -> Option<ClockStyle> {
        ClockStyle::ALL.into_iter().find(|style| style.label() == label)
    }

    pub fn key(self) -> &'static str {
        match self {
            ClockStyle::Digits => "digits",
            ClockStyle::Analog => "analog",
        }
    }

    fn from_key(key: &str) -> Option<ClockStyle> {
        ClockStyle::ALL.into_iter().find(|style| style.key() == key)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    Mode(Mode),
    Style(ClockStyle),
    Delay(u32),
    WakeOnPresence(bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    pub mode: Mode,
    pub style: ClockStyle,
    pub delay: u32,
    pub wake_on_presence: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { mode: Mode::Clock, style: ClockStyle::Digits, delay: DEFAULT_DELAY, wake_on_presence: true }
    }
}

impl Settings {
    fn parse(text: &str) -> (Settings, Vec<&'static str>) {
        let mut settings = Settings::default();
        let mut problems = Vec::new();
        for line in text.lines() {
            let Some((name, value)) = line.split_once('=') else { continue };
            match (name.trim(), value.trim()) {
                ("mode", value) => match Mode::from_key(value) {
                    Some(mode) => settings.mode = mode,
                    None => problems.push("an unknown mode"),
                },
                ("style", value) => match ClockStyle::from_key(value) {
                    Some(style) => settings.style = style,
                    None => problems.push("an unknown clock style"),
                },
                ("delay", value) => match value.parse::<u32>().ok().filter(|delay| (MINIMUM_DELAY..=MAXIMUM_DELAY).contains(delay)) {
                    Some(delay) => settings.delay = delay,
                    None => problems.push("a delay that is not 30 to 3600 s"),
                },
                ("wake_on_presence", "on") => settings.wake_on_presence = true,
                ("wake_on_presence", "off") => settings.wake_on_presence = false,
                ("wake_on_presence", _) => problems.push("a wake on presence that is not on or off"),
                _ => {}
            }
        }
        (settings, problems)
    }

    fn render(&self) -> String {
        let wake = if self.wake_on_presence { "on" } else { "off" };
        format!("mode={}\nstyle={}\ndelay={}\nwake_on_presence={wake}\n", self.mode.key(), self.style.key(), self.delay)
    }

    fn with(self, change: Change) -> Settings {
        match change {
            Change::Mode(mode) => Settings { mode, ..self },
            Change::Style(style) => Settings { style, ..self },
            Change::Delay(delay) => Settings { delay: delay.clamp(MINIMUM_DELAY, MAXIMUM_DELAY), ..self },
            Change::WakeOnPresence(wake_on_presence) => Settings { wake_on_presence, ..self },
        }
    }

    fn delay(&self) -> Duration {
        Duration::from_secs(u64::from(self.delay))
    }
}

pub fn delay_from(value: f32) -> Result<u32, &'static str> {
    if !value.is_finite() {
        return Err("a delay that is not a number");
    }
    if value < MINIMUM_DELAY as f32 || value > MAXIMUM_DELAY as f32 {
        return Err("a delay that is not 30 to 3600 s");
    }
    Ok(value.round() as u32)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sleep {
    None,
    Clock,
    Black,
    Off,
}

impl Sleep {
    pub fn key(self) -> &'static str {
        match self {
            Sleep::None => "none",
            Sleep::Clock => "clock",
            Sleep::Black => "black",
            Sleep::Off => "off",
        }
    }

    pub fn lit(self) -> bool {
        matches!(self, Sleep::None | Sleep::Clock)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Situation {
    pub ui: bool,
    pub held: bool,
    pub other_held: bool,
    pub speech: bool,
    pub clock: bool,
}

#[derive(Debug)]
pub struct Saver {
    sleep: Sleep,
    idle_since: Instant,
    near: Option<bool>,
    presence_ignored: bool,
    not_near_since: Option<Instant>,
    black_next: bool,
    dark: Option<bool>,
    voice_from: Option<Sleep>,
    voice_running: bool,
    voice_ended: Option<Instant>,
}

fn asleep(mode: Mode, clock: bool) -> Sleep {
    match mode {
        Mode::Off => Sleep::None,
        Mode::Clock if clock => Sleep::Clock,
        Mode::Clock | Mode::Black => Sleep::Black,
    }
}

impl Saver {
    pub fn new(sleep: Sleep, now: Instant) -> Saver {
        Saver { sleep, idle_since: now, near: None, presence_ignored: false, not_near_since: None, black_next: false, dark: None, voice_from: None, voice_running: false, voice_ended: None }
    }

    pub fn sleep(&self) -> Sleep {
        self.sleep
    }

    pub fn activity(&mut self, now: Instant) {
        if self.sleep == Sleep::None {
            self.idle_since = now;
            self.forget_voice();
        }
    }

    fn forget_voice(&mut self) {
        self.voice_from = None;
        self.voice_running = false;
        self.voice_ended = None;
    }

    pub fn voice_wake(&mut self, now: Instant) {
        let from = if self.sleep == Sleep::None { self.voice_from } else { Some(self.sleep) };
        self.wake(now);
        self.voice_from = from;
        self.voice_running = from.is_some();
        self.voice_ended = None;
        if from == Some(Sleep::Off) {
            self.presence_ignored = true;
        }
    }

    pub fn voice_start(&mut self) {
        if self.voice_from.is_some() {
            self.voice_running = true;
            self.voice_ended = None;
        }
    }

    pub fn voice_end(&mut self, now: Instant) {
        if self.voice_from.is_some() && self.voice_running {
            self.voice_running = false;
            self.voice_ended = Some(now);
        }
    }

    fn return_after_voice(&mut self, settings: &Settings, situation: Situation, now: Instant) {
        let (Some(from), Some(ended)) = (self.voice_from, self.voice_ended) else {
            return;
        };
        if situation.other_held || (from != Sleep::Off && (!situation.ui || settings.mode == Mode::Off)) {
            self.forget_voice();
        } else if !situation.speech && now.duration_since(ended) >= VOICE_RETURN {
            self.forget_voice();
            match from {
                Sleep::Off => self.display_off(now),
                Sleep::Clock if situation.clock && settings.mode == Mode::Clock => self.sleep = Sleep::Clock,
                _ => self.sleep = Sleep::Black,
            }
        }
    }

    pub fn wake(&mut self, now: Instant) {
        self.black_next |= self.sleep == Sleep::Off && self.dark != Some(false);
        self.sleep = Sleep::None;
        self.idle_since = now;
        self.presence_ignored = false;
        self.forget_voice();
    }

    pub fn turn_on(&mut self, now: Instant) {
        self.wake(now);
        self.black_next = false;
    }

    pub fn touch_down(&mut self, ui: bool, now: Instant) {
        if ui || self.sleep != Sleep::Off {
            self.wake(now);
        }
    }

    pub fn forget_black_next(&mut self) {
        self.black_next = false;
    }

    pub fn dark_room(&mut self, dark: Option<bool>) {
        if self.dark == Some(true) && dark == Some(false) {
            self.black_next = false;
        }
        self.dark = dark;
    }

    pub fn black_after_a_restart(&mut self) {
        if self.sleep == Sleep::None {
            self.sleep = Sleep::Black;
        }
    }

    pub fn display_off(&mut self, now: Instant) {
        self.sleep = Sleep::Off;
        self.forget_voice();
        self.presence_ignored = true;
        self.not_near_since = (self.near == Some(false)).then_some(now);
    }

    pub fn presence(&mut self, near: Option<bool>, settings: &Settings, ui: bool, now: Instant) {
        let rising = near == Some(true) && self.near != Some(true);
        self.near = near;
        if near == Some(false) {
            let since = *self.not_near_since.get_or_insert(now);
            if now.duration_since(since) >= PRESENCE_REARM {
                self.presence_ignored = false;
            }
        } else {
            self.not_near_since = None;
        }
        if !settings.wake_on_presence {
            return;
        }
        if rising && self.sleep != Sleep::None && !self.presence_ignored && (ui || self.sleep != Sleep::Off) {
            self.wake(now);
        }
        if near == Some(true) && !(self.voice_from == Some(Sleep::Off) && self.presence_ignored) {
            self.activity(now);
        }
    }

    pub fn tick(&mut self, settings: &Settings, situation: Situation, now: Instant) {
        match self.sleep {
            Sleep::None => {
                self.return_after_voice(settings, situation, now);
                if self.sleep != Sleep::None {
                    return;
                }
                let resting =
                    settings.mode == Mode::Off || !situation.ui || situation.held || self.voice_running || (settings.wake_on_presence && self.near == Some(true));
                if resting {
                    self.idle_since = now;
                } else if now.duration_since(self.idle_since) >= settings.delay() {
                    self.sleep = if self.black_next { Sleep::Black } else { asleep(settings.mode, situation.clock) };
                }
            }
            Sleep::Clock | Sleep::Black => match (self.sleep, asleep(settings.mode, situation.clock)) {
                (_, Sleep::None) => self.wake(now),
                (Sleep::Black, Sleep::Clock) => {}
                (_, sleep) => self.sleep = sleep,
            },
            Sleep::Off => {}
        }
    }
}

fn known_screen(name: &str) -> Option<&'static str> {
    SCREENS.iter().map(|(slug, _)| *slug).find(|slug| *slug == name)
}

pub fn screen_words(slug: &str) -> Option<&'static str> {
    SCREENS.iter().find(|(known, _)| *known == slug).map(|(_, words)| *words)
}

#[derive(Default, Debug)]
pub struct Screens {
    clients: BTreeMap<u64, Option<&'static str>>,
    last_left: Option<Instant>,
}

impl Screens {
    pub fn left(&mut self, client: u64, now: Instant) -> bool {
        let known = self.clients.remove(&client).is_some();
        if known && self.clients.is_empty() {
            self.last_left = Some(now);
        }
        known
    }

    pub fn present(&self, now: Instant) -> bool {
        self.connected() || self.last_left.is_some_and(|left| now.duration_since(left) < UI_GRACE)
    }

    pub fn shown(&mut self, client: u64, name: &str) {
        self.clients.insert(client, known_screen(name));
    }

    pub fn connected(&self) -> bool {
        !self.clients.is_empty()
    }

    pub fn current(&self) -> Option<&'static str> {
        self.clients.values().next_back().copied().flatten()
    }

    pub fn held(&self) -> bool {
        self.current().is_some_and(|screen| HOLDING_SCREENS.contains(&screen))
    }

    fn held_apart_from_voice(&self) -> bool {
        self.held() && self.current() != Some("voice")
    }

    fn waking(&self) -> bool {
        self.current().is_some_and(|screen| WAKING_SCREENS.contains(&screen))
    }
}

pub fn screen_shown(sleep: Sleep, screen: Option<&'static str>) -> Option<&'static str> {
    match sleep {
        Sleep::Clock | Sleep::Black => Some("screensaver"),
        Sleep::Off => Some("display off"),
        Sleep::None => screen.filter(|screen| !SLEEP_SCREENS.contains(screen)).and_then(screen_words),
    }
}

pub fn touch_down(kind: u16, code: u16, value: i32) -> bool {
    match (kind, code) {
        (EV_KEY, BTN_TOUCH) => value == 1,
        (EV_ABS, ABS_MT_TRACKING_ID) => value >= 0,
        _ => false,
    }
}

struct Core {
    settings: Settings,
    saver: Saver,
    screens: Screens,
    speech: bool,
    off_pending: bool,
}

impl Core {
    fn display_off(&mut self, now: Instant) {
        if self.speech {
            self.off_pending = true;
        } else {
            self.saver.display_off(now);
        }
    }

    fn turn_on(&mut self, now: Instant) {
        self.off_pending = false;
        self.saver.turn_on(now);
    }

    fn hold_for_speech(&mut self, on: bool, now: Instant) {
        self.speech = on;
        if !on && std::mem::take(&mut self.off_pending) {
            self.saver.display_off(now);
        }
    }

    fn show(&mut self, client: u64, name: &str, now: Instant) {
        let before = self.screens.current();
        self.screens.shown(client, name);
        if self.screens.current() != before && self.screens.waking() && self.saver.sleep() != Sleep::None {
            self.saver.wake(now);
        }
    }

    fn tick(&mut self, near: Option<bool>, clock_known: bool, dark: Option<bool>, now: Instant) {
        let settings = self.settings;
        self.saver.dark_room(dark);
        self.saver.presence(near, &settings, self.screens.connected(), now);
        let situation = Situation { ui: self.screens.connected(), held: self.screens.held() || self.speech, other_held: self.screens.held_apart_from_voice(), speech: self.speech, clock: clock_known && self.screens.present(now) };
        self.saver.tick(&settings, situation, now);
    }
}

struct Shared {
    core: Mutex<Core>,
    store: Mutex<()>,
    unsaved: AtomicBool,
    changes: AtomicU64,
}

#[derive(Clone)]
pub struct Screensaver {
    shared: Arc<Shared>,
}

fn read_settings() -> Settings {
    match fs::read_to_string(SETTINGS_FILE) {
        Ok(text) => {
            let (settings, problems) = Settings::parse(&text);
            for problem in problems {
                crate::log_warning!("screensaver: {SETTINGS_FILE} holds {problem}, the default is used for it");
            }
            settings
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Settings::default(),
        Err(error) => {
            crate::log_warning!("screensaver: cannot read {SETTINGS_FILE}, using the defaults: {error}");
            Settings::default()
        }
    }
}

fn transition(device: &Device, before: Sleep, after: Sleep) {
    let brightness = &device.brightness_control;
    if before == Sleep::None || after == Sleep::Off {
        brightness.clear_adjustment();
    }
    if !after.lit() {
        device.set_backlight(false);
    }
    if before == Sleep::Clock || after == Sleep::None {
        brightness.restore(device);
    }
    if after == Sleep::Clock {
        brightness.dim(device);
    }
    if after.lit() {
        device.set_backlight(true);
    }
    brightness.backlight_changed();
    crate::log_info!("screensaver: sleep {}", after.key());
}

impl Screensaver {
    pub fn load(backlight_on: bool) -> Self {
        let now = Instant::now();
        let mut saver = Saver::new(Sleep::None, now);
        if !backlight_on {
            saver.display_off(now);
        }
        let core = Core { settings: read_settings(), saver, screens: Screens::default(), speech: false, off_pending: false };
        Screensaver {
            shared: Arc::new(Shared { core: Mutex::new(core), store: Mutex::new(()), unsaved: AtomicBool::new(false), changes: AtomicU64::new(0) }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Core> {
        self.shared.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings
    }

    pub fn sleep(&self) -> Sleep {
        self.lock().saver.sleep()
    }

    pub fn screen(&self) -> Option<&'static str> {
        let core = self.lock();
        screen_shown(core.saver.sleep(), core.screens.current())
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }

    fn changed(&self) {
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
    }

    fn change(&self, device: &Device, change: impl FnOnce(&mut Core, Instant)) {
        self.change_and_enforce(device, change, false);
    }

    fn change_and_enforce(&self, device: &Device, change: impl FnOnce(&mut Core, Instant), enforce: bool) {
        let mut core = self.lock();
        self.change_locked(&mut core, device, change, enforce);
    }

    fn change_locked(&self, core: &mut Core, device: &Device, change: impl FnOnce(&mut Core, Instant), enforce: bool) {
        let before = core.saver.sleep();
        change(core, Instant::now());
        let after = core.saver.sleep();
        if before != after {
            transition(device, before, after);
            self.changed();
        } else if enforce && after.lit() {
            device.set_backlight(true);
        } else if enforce {
            device.turn_display_off();
        }
    }

    pub fn resume_after_the_clock(&self, device: &Device) {
        let Some(duty) = device.brightness_control.take_wake_duty() else {
            return;
        };
        match duty {
            Some(duty) => crate::log_info!("screensaver: the agent restarted during the clock, black until a wake to brightness {duty}"),
            None => crate::log_warning!("screensaver: the agent restarted during the clock, black until a wake; the brightness to wake to was unreadable, it is left alone"),
        }
        let mut core = self.lock();
        let before = core.saver.sleep();
        core.saver.black_after_a_restart();
        let after = core.saver.sleep();
        if before != after {
            transition(device, before, after);
        }
        if let Some(duty) = duty {
            device.write_brightness(duty);
        }
        device.brightness_control.backlight_changed();
        self.changed();
    }

    pub fn refused(&self) {
        self.changed();
    }

    pub fn set(&self, change: Change) {
        let mut core = self.lock();
        let settings = core.settings.with(change);
        if settings == core.settings {
            return;
        }
        if settings.mode != core.settings.mode {
            core.saver.forget_black_next();
        }
        let restyled = settings.style != core.settings.style;
        core.settings = settings;
        drop(core);
        self.changed();
        self.store();
        if restyled {
            crate::push::notify();
        }
    }

    fn store(&self) {
        let _store = self.shared.store.lock().unwrap_or_else(PoisonError::into_inner);
        let stored = storage::write_durably(SETTINGS_FILE, self.settings().render().as_bytes());
        let was_unsaved = self.shared.unsaved.swap(stored.is_err(), Ordering::SeqCst);
        match stored {
            Err(error) if !was_unsaved => crate::log_warning!("screensaver: cannot store the settings, trying again every second: {error}"),
            Ok(()) if was_unsaved => crate::log_info!("screensaver: the settings are stored"),
            _ => {}
        }
    }

    fn store_if_unsaved(&self) {
        if self.shared.unsaved.load(Ordering::SeqCst) {
            self.store();
        }
    }

    pub fn activity(&self) {
        self.lock().saver.activity(Instant::now());
    }

    pub fn touch_down(&self, device: &Device) {
        device.brightness_control.touched();
        self.change(device, |core, now| {
            let ui = core.screens.connected();
            core.saver.touch_down(ui, now)
        });
    }

    pub fn ui_wake(&self, device: &Device) {
        self.change(device, |core, now| core.saver.touch_down(true, now));
    }

    pub fn identify(&self, device: &Device) {
        self.change(device, |core, now| core.saver.wake(now));
    }

    pub fn turn_on(&self, device: &Device) {
        self.change_and_enforce(device, |core, now| core.turn_on(now), true);
    }

    pub fn enforce_backlight(&self, device: &Device) {
        let core = self.lock();
        device.set_backlight(core.saver.sleep().lit());
    }

    pub fn hold_for_speech(&self, device: &Device, on: bool) {
        let mut core = self.lock();
        if core.speech != on {
            self.change_locked(&mut core, device, |core, now| core.hold_for_speech(on, now), false);
        }
    }

    pub fn voice_wake(&self, device: &Device) {
        self.change_and_enforce(device, |core, now| core.saver.voice_wake(now), true);
    }

    pub fn voice_started(&self) {
        self.lock().saver.voice_start();
    }

    pub fn voice_ended(&self) {
        self.lock().saver.voice_end(Instant::now());
    }

    pub fn display_on(&self, device: &Device) {
        self.change_and_enforce(device, |core, now| core.saver.wake(now), true);
    }

    pub fn display_off(&self, device: &Device) {
        self.change_and_enforce(device, |core, now| core.display_off(now), true);
    }

    pub fn apply_light(&self, device: &Device, command: &LightCommand) {
        let mut core = self.lock();
        for setting in command.settings(core.saver.sleep().lit()) {
            match setting {
                Setting::Display(true) => self.change_locked(&mut core, device, |core, now| core.turn_on(now), true),
                Setting::Display(false) => self.change_locked(&mut core, device, |core, now| core.display_off(now), true),
                setting => settings::apply(device, setting, Phase::Set),
            }
        }
    }

    pub fn ui_left(&self, client: u64) {
        let known = self.lock().screens.left(client, Instant::now());
        if known {
            self.changed();
        }
    }

    pub fn ui_screen(&self, device: &Device, client: u64, name: &str) {
        let before = self.screen();
        self.change(device, |core, now| core.show(client, name, now));
        if self.screen() != before {
            self.changed();
        }
    }

    fn tick(&self, device: &Device, near: Option<bool>, clock_known: bool, dark: Option<bool>) {
        self.change(device, |core, now| core.tick(near, clock_known, dark, now));
        let core = self.lock();
        if !core.saver.sleep().lit() && device.backlight_on() {
            crate::log_notice!("screensaver: the backlight came on during sleep {}, turning it off", core.saver.sleep().key());
            device.set_backlight(false);
        }
    }
}

fn find_input(class: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(class)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("event"))
        .find(|entry| fs::read_to_string(entry.path().join("device/name")).is_ok_and(|found| found.trim() == name))
        .map(|entry| Path::new(INPUT_DEVICES).join(entry.file_name()))
}

fn has_bit(bitmap: &str, bit: usize) -> bool {
    bitmap.split_whitespace().rev().nth(bit / 64).and_then(|word| u64::from_str_radix(word, 16).ok()).is_some_and(|word| word & (1 << (bit % 64)) != 0)
}

fn is_raw_touchscreen(input: &Path) -> bool {
    let read = |name: &str| fs::read_to_string(input.join("device").join(name)).unwrap_or_default();
    let virtual_bus = u16::from_str_radix(read("id/bustype").trim(), 16).is_ok_and(|bus| bus == BUS_VIRTUAL);
    let axes = read("capabilities/abs");
    !virtual_bus && has_bit(&read("properties"), INPUT_PROP_DIRECT) && [ABS_MT_SLOT, ABS_MT_POSITION_X, ABS_MT_POSITION_Y].iter().all(|&bit| has_bit(&axes, bit))
}

fn find_raw_touchscreen(class: &Path) -> Option<PathBuf> {
    let mut inputs: Vec<_> = fs::read_dir(class).ok()?.flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with("event")).collect();
    inputs.sort_by_key(|entry| entry.file_name());
    inputs.into_iter().find(|entry| is_raw_touchscreen(&entry.path())).map(|entry| Path::new(INPUT_DEVICES).join(entry.file_name()))
}

fn find_touchscreen(class: &Path) -> Option<(PathBuf, bool)> {
    find_input(class, TOUCHSCREEN).map(|path| (path, false)).or_else(|| find_raw_touchscreen(class).map(|path| (path, true)))
}

fn decode(bytes: &[u8]) -> (u16, u16, i32) {
    let event: libc::input_event = unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) };
    (event.type_, event.code, event.value)
}

fn readable(file: &impl AsRawFd, timeout: Duration) -> io::Result<bool> {
    let mut poll = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let ready = unsafe { libc::poll(&mut poll, 1, timeout.as_millis() as libc::c_int) };
    match ready {
        -1 => {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(error) }
        }
        0 => Ok(false),
        _ => Ok(true),
    }
}

fn read_touches(file: &mut (impl Read + AsRawFd), timeout: Duration, replaced: impl Fn() -> bool, mut touched: impl FnMut(bool)) -> io::Result<()> {
    let size = std::mem::size_of::<libc::input_event>();
    let mut buffer = vec![0u8; size * EVENTS_PER_READ];
    let mut checked = Instant::now();
    loop {
        let ready = readable(file, timeout)?;
        if checked.elapsed() >= timeout {
            if replaced() {
                return Ok(());
            }
            checked = Instant::now();
        }
        if !ready {
            continue;
        }
        let count = match file.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count < size {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the touchscreen went away"));
        }
        touched(buffer[..count].chunks_exact(size).map(decode).any(|(kind, code, value)| touch_down(kind, code, value)));
    }
}

fn watch_touches(device: Device) {
    let mut missing_reported = false;
    let mut raw_reported = false;
    let mut open_failure_reported = false;
    loop {
        let Some((path, raw)) = find_touchscreen(Path::new(INPUT_CLASS)) else {
            if !missing_reported {
                crate::log_notice!("screensaver: no \"{TOUCHSCREEN}\" input device, looking again every {} s", RESCAN.as_secs());
                missing_reported = true;
            }
            thread::sleep(RESCAN);
            continue;
        };
        missing_reported = false;
        if raw && !raw_reported {
            crate::log_warning!("screensaver: no \"{TOUCHSCREEN}\" input device, reading touches from the touchscreen itself at {} instead", path.display());
            raw_reported = true;
        }
        match File::open(&path) {
            Ok(mut file) => {
                open_failure_reported = false;
                crate::log_info!("screensaver: reading touches from {}", path.display());
                let replaced = || raw && find_input(Path::new(INPUT_CLASS), TOUCHSCREEN).is_some();
                let touched = |down| if down { device.screensaver.touch_down(&device) } else { device.screensaver.activity() };
                if let Err(error) = read_touches(&mut file, REPLACED_CHECK, replaced, touched) {
                    crate::log_notice!("screensaver: {}: {error}", path.display());
                }
            }
            Err(error) if !open_failure_reported => {
                crate::log_notice!("screensaver: cannot open {}: {error}, trying again every {} s", path.display(), REOPEN.as_secs());
                open_failure_reported = true;
            }
            Err(_) => {}
        }
        thread::sleep(REOPEN);
    }
}

pub fn run(device: Device) {
    let touch_device = device.clone();
    if let Err(error) = thread::Builder::new().name("touch-activity".into()).spawn(move || watch_touches(touch_device)) {
        crate::log_warning!("screensaver: cannot start a thread: {error}");
    }
    let (presence_changed, presence_changes) = mpsc::channel();
    device.presence.on_near_change(move || presence_changed.send(()).is_ok());
    let mut clock_known: Option<(Instant, bool)> = None;
    loop {
        let now = Instant::now();
        if clock_known.is_none_or(|(checked_at, _)| now.duration_since(checked_at) >= CLOCK_CHECK) {
            clock_known = Some((now, clock::known()));
            device.screensaver.store_if_unsaved();
        }
        let known = clock_known.is_some_and(|(_, known)| known);
        device.screensaver.tick(&device, device.presence.near(), known, device.dark_room.get());
        let _ = presence_changes.recv_timeout(TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWAKE: Situation = Situation { ui: true, held: false, other_held: false, speech: false, clock: true };

    fn seconds(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    fn settings(mode: Mode) -> Settings {
        Settings { mode, ..Settings::default() }
    }

    fn sleeping(mode: Mode) -> (Saver, Instant) {
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.presence(Some(false), &settings(mode), true, start);
        saver.tick(&settings(mode), AWAKE, seconds(start, 120));
        (saver, seconds(start, 120))
    }

    #[test]
    fn the_defaults_are_the_clock_after_two_minutes_with_wake_on_presence() {
        assert_eq!(Settings::default(), Settings { mode: Mode::Clock, style: ClockStyle::Digits, delay: 120, wake_on_presence: true });
        assert_eq!(Settings::parse(""), (Settings::default(), Vec::new()));
    }

    #[test]
    fn settings_round_trip_through_their_file() {
        for settings in [
            Settings::default(),
            Settings { mode: Mode::Off, style: ClockStyle::Digits, delay: 30, wake_on_presence: false },
            Settings { mode: Mode::Clock, style: ClockStyle::Analog, delay: 600, wake_on_presence: true },
            Settings { mode: Mode::Black, style: ClockStyle::Digits, delay: 3600, wake_on_presence: true },
        ] {
            assert_eq!(Settings::parse(&settings.render()), (settings, Vec::new()));
        }
        assert_eq!(Settings::default().render(), "mode=clock\nstyle=digits\ndelay=120\nwake_on_presence=on\n");
    }

    #[test]
    fn the_clock_style_is_stored_and_an_unknown_one_falls_back_to_the_digits() {
        let (settings, problems) = Settings::parse("mode=clock\nstyle=analog\n");
        assert_eq!((settings.style, problems.len()), (ClockStyle::Analog, 0));
        let (settings, problems) = Settings::parse("mode=off\nstyle=roman\ndelay=45\n");
        assert_eq!(settings, Settings { mode: Mode::Off, style: ClockStyle::Digits, delay: 45, ..Settings::default() });
        assert_eq!(problems, vec!["an unknown clock style"]);
        assert_eq!(Settings::parse("mode=clock\ndelay=120\n").0.style, ClockStyle::Digits);
        assert_eq!(Settings::default().with(Change::Style(ClockStyle::Analog)).style, ClockStyle::Analog);
    }

    #[test]
    fn the_clock_style_labels_and_keys_find_their_style() {
        for style in ClockStyle::ALL {
            assert_eq!(ClockStyle::from_label(style.label()), Some(style));
            assert_eq!(ClockStyle::from_key(style.key()), Some(style));
        }
        assert_eq!(ClockStyle::from_label("digits"), None);
        assert_eq!(ClockStyle::from_label("Roman"), None);
    }

    #[test]
    fn an_invalid_field_falls_back_alone_and_is_reported() {
        let (settings, problems) = Settings::parse("mode=photos\ndelay=45\nwake_on_presence=off\n");
        assert_eq!(settings, Settings { mode: Mode::Clock, style: ClockStyle::Digits, delay: 45, wake_on_presence: false });
        assert_eq!(problems.len(), 1);
        for delay in ["29", "3601", "-5", "abc", "120.5", ""] {
            let (settings, problems) = Settings::parse(&format!("mode=black\ndelay={delay}\n"));
            assert_eq!((settings.mode, settings.delay, problems.len()), (Mode::Black, DEFAULT_DELAY, 1), "{delay}");
        }
        let (settings, problems) = Settings::parse("wake_on_presence=yes\nmode=off\nunknown=1\nnoise\n");
        assert_eq!(settings, Settings { mode: Mode::Off, ..Settings::default() });
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn the_delay_from_home_assistant_must_lie_within_its_limits() {
        assert_eq!(delay_from(30.0), Ok(30));
        assert_eq!(delay_from(3600.0), Ok(3600));
        assert_eq!(delay_from(119.6), Ok(120));
        assert_eq!(delay_from(29.4), Err("a delay that is not 30 to 3600 s"));
        assert_eq!(delay_from(29.9), Err("a delay that is not 30 to 3600 s"));
        assert_eq!(delay_from(3600.2), Err("a delay that is not 30 to 3600 s"));
        assert_eq!(delay_from(-120.0), Err("a delay that is not 30 to 3600 s"));
        assert_eq!(delay_from(f32::NAN), Err("a delay that is not a number"));
        assert_eq!(delay_from(f32::INFINITY), Err("a delay that is not a number"));
    }

    #[test]
    fn modes_have_the_labels_of_the_select_and_refuse_others() {
        for mode in Mode::ALL {
            assert_eq!(Mode::from_label(mode.label()), Some(mode));
        }
        assert_eq!(Mode::ALL.map(Mode::label), ["Off", "Black", "Clock"]);
        for unknown in ["clock", "Photos", "", "Clock "] {
            assert_eq!(Mode::from_label(unknown), None);
        }
    }

    #[test]
    fn the_timer_puts_the_panel_to_sleep_after_the_delay() {
        for (mode, sleep) in [(Mode::Clock, Sleep::Clock), (Mode::Black, Sleep::Black)] {
            let start = Instant::now();
            let mut saver = Saver::new(Sleep::None, start);
            saver.tick(&settings(mode), AWAKE, seconds(start, 119));
            assert_eq!(saver.sleep(), Sleep::None);
            saver.tick(&settings(mode), AWAKE, seconds(start, 120));
            assert_eq!(saver.sleep(), sleep);
        }
    }

    #[test]
    fn the_timer_does_not_run_with_the_mode_off_and_starts_from_full_when_it_is_turned_on() {
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.tick(&settings(Mode::Off), AWAKE, seconds(start, 500));
        assert_eq!(saver.sleep(), Sleep::None);
        saver.tick(&settings(Mode::Black), AWAKE, seconds(start, 619));
        assert_eq!(saver.sleep(), Sleep::None);
        saver.tick(&settings(Mode::Black), AWAKE, seconds(start, 620));
        assert_eq!(saver.sleep(), Sleep::Black);
    }

    #[test]
    fn activity_restarts_the_timer() {
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.activity(seconds(start, 100));
        saver.tick(&settings(Mode::Clock), AWAKE, seconds(start, 219));
        assert_eq!(saver.sleep(), Sleep::None);
        saver.tick(&settings(Mode::Clock), AWAKE, seconds(start, 220));
        assert_eq!(saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn a_new_delay_applies_to_the_running_timer() {
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        let short = Settings { delay: 30, ..settings(Mode::Black) };
        saver.tick(&Settings::default(), AWAKE, seconds(start, 29));
        saver.tick(&short, AWAKE, seconds(start, 30));
        assert_eq!(saver.sleep(), Sleep::Black);
    }

    #[test]
    fn without_a_ui_the_timer_does_not_run() {
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        let no_ui = Situation { ui: false, held: false, other_held: false, speech: false, clock: false };
        saver.tick(&settings(Mode::Black), no_ui, seconds(start, 1000));
        assert_eq!(saver.sleep(), Sleep::None);
        saver.tick(&settings(Mode::Black), AWAKE, seconds(start, 1119));
        assert_eq!(saver.sleep(), Sleep::None);
        saver.tick(&settings(Mode::Black), AWAKE, seconds(start, 1120));
        assert_eq!(saver.sleep(), Sleep::Black);
    }

    #[test]
    fn holding_screens_keep_the_panel_awake_and_restart_the_timer_from_full() {
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        let held = Situation { ui: true, held: true, other_held: true, speech: false, clock: true };
        saver.tick(&settings(Mode::Clock), held, seconds(start, 1000));
        assert_eq!(saver.sleep(), Sleep::None);
        saver.tick(&settings(Mode::Clock), AWAKE, seconds(start, 1119));
        assert_eq!(saver.sleep(), Sleep::None);
        saver.tick(&settings(Mode::Clock), AWAKE, seconds(start, 1120));
        assert_eq!(saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn the_holding_screens_are_those_of_priority_one_to_six_and_the_control_centre() {
        let mut screens = Screens::default();
        assert!(!screens.connected() && !screens.held() && screens.current().is_none());
        for (slug, _) in SCREENS {
            screens.shown(1, slug);
            assert_eq!(screens.held(), HOLDING_SCREENS.contains(&slug), "{slug}");
            assert_eq!(screens.current(), Some(slug));
        }
        screens.shown(1, "something-new");
        assert!(screens.connected() && !screens.held() && screens.current().is_none());
    }

    #[test]
    fn the_newest_connection_tells_the_screen() {
        let start = Instant::now();
        let mut screens = Screens::default();
        screens.shown(1, "prompt");
        screens.shown(2, "dashboard");
        screens.shown(1, "info");
        assert_eq!(screens.current(), Some("dashboard"));
        screens.left(2, start);
        assert_eq!(screens.current(), Some("info"));
        assert!(screens.held());
        screens.left(1, start);
        assert!(!screens.connected() && screens.current().is_none());
    }

    #[test]
    fn a_ui_counts_from_its_first_screen_and_for_ten_seconds_after_the_last_one_left() {
        let start = Instant::now();
        let mut screens = Screens::default();
        assert!(!screens.present(start));
        screens.left(1, start);
        assert!(!screens.present(start));
        screens.shown(1, "dashboard");
        assert!(screens.present(start));
        screens.left(1, start);
        assert!(!screens.connected());
        assert!(screens.present(start + Duration::from_millis(9_900)));
        assert!(!screens.present(seconds(start, 10)));
    }

    #[test]
    fn a_ui_that_leaves_during_the_clock_keeps_it_for_ten_seconds() {
        let start = Instant::now();
        let mut core = Core { settings: settings(Mode::Clock), saver: Saver::new(Sleep::None, start), screens: Screens::default(), speech: false, off_pending: false };
        core.show(1, "dashboard", start);
        core.tick(Some(false), true, None, seconds(start, 120));
        assert_eq!(core.saver.sleep(), Sleep::Clock);
        core.screens.left(1, seconds(start, 200));
        core.tick(Some(false), true, None, start + Duration::from_millis(209_900));
        assert_eq!(core.saver.sleep(), Sleep::Clock);
        core.tick(Some(false), true, None, seconds(start, 210));
        assert_eq!(core.saver.sleep(), Sleep::Black);
        core.show(2, "dashboard", seconds(start, 211));
        core.tick(Some(false), true, None, seconds(start, 212));
        assert_eq!(core.saver.sleep(), Sleep::Black);
    }

    #[test]
    fn a_prompt_or_identify_wakes_and_the_update_screen_does_not() {
        for (screen, sleep) in [("prompt", Sleep::None), ("identify", Sleep::None), ("update", Sleep::Clock), ("restart", Sleep::Clock), ("dashboard", Sleep::Clock)] {
            let start = Instant::now();
            let mut core = Core { settings: settings(Mode::Clock), saver: Saver::new(Sleep::None, start), screens: Screens::default(), speech: false, off_pending: false };
            core.show(1, "dashboard", start);
            core.tick(Some(false), true, None, seconds(start, 120));
            core.show(1, screen, seconds(start, 121));
            assert_eq!(core.saver.sleep(), sleep, "{screen}");
        }
    }

    fn core_with_a_ui(start: Instant) -> Core {
        let mut core = Core { settings: settings(Mode::Clock), saver: Saver::new(Sleep::None, start), screens: Screens::default(), speech: false, off_pending: false };
        core.show(1, "dashboard", start);
        core
    }

    #[test]
    fn the_idle_timer_waits_while_the_microphone_is_in_speech_and_counts_again_after_it() {
        let start = Instant::now();
        let mut core = core_with_a_ui(start);
        core.hold_for_speech(true, seconds(start, 100));
        core.tick(Some(false), true, None, seconds(start, 119));
        core.tick(Some(false), true, None, seconds(start, 121));
        core.tick(Some(false), true, None, seconds(start, 300));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.hold_for_speech(false, seconds(start, 300));
        core.tick(Some(false), true, None, seconds(start, 419));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 421));
        assert_eq!(core.saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn a_display_light_turned_off_during_speech_waits_for_the_end_of_it() {
        let start = Instant::now();
        let mut core = core_with_a_ui(start);
        core.hold_for_speech(true, seconds(start, 1));
        core.display_off(seconds(start, 2));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.hold_for_speech(false, seconds(start, 3));
        assert_eq!(core.saver.sleep(), Sleep::Off);
        core.hold_for_speech(false, seconds(start, 4));
        assert_eq!(core.saver.sleep(), Sleep::Off);
    }

    #[test]
    fn turning_the_display_on_cancels_a_light_off_that_waits() {
        let start = Instant::now();
        let mut core = core_with_a_ui(start);
        core.hold_for_speech(true, seconds(start, 1));
        core.display_off(seconds(start, 2));
        core.turn_on(seconds(start, 3));
        core.hold_for_speech(false, seconds(start, 4));
        assert_eq!(core.saver.sleep(), Sleep::None);
    }

    #[test]
    fn a_display_light_turned_off_without_speech_applies_at_once() {
        let start = Instant::now();
        let mut core = core_with_a_ui(start);
        core.display_off(seconds(start, 2));
        assert_eq!(core.saver.sleep(), Sleep::Off);
    }

    fn sleeping_core(sleep: Sleep, start: Instant) -> Core {
        let mut core = core_with_a_ui(start);
        match sleep {
            Sleep::Off => core.saver.display_off(start),
            Sleep::Black => core.settings = settings(Mode::Black),
            _ => {}
        }
        core.tick(Some(false), true, None, seconds(start, 130));
        if sleep != Sleep::Off {
            assert_eq!(core.saver.sleep(), if sleep == Sleep::Black { Sleep::Black } else { Sleep::Clock });
        }
        core
    }

    fn a_run(core: &mut Core, from: u64, until: u64, start: Instant) {
        core.saver.voice_start();
        core.saver.voice_wake(seconds(start, from));
        core.show(1, "voice", seconds(start, from));
        core.hold_for_speech(true, seconds(start, from + 1));
        core.hold_for_speech(false, seconds(start, until));
        core.saver.voice_end(seconds(start, until));
        core.show(1, "dashboard", seconds(start, until + 3));
    }

    #[test]
    fn a_voice_run_from_every_sleep_state_returns_to_it_ten_seconds_after_the_run() {
        for sleep in [Sleep::Clock, Sleep::Black, Sleep::Off] {
            let start = Instant::now();
            let mut core = sleeping_core(sleep, start);
            core.saver.voice_wake(seconds(start, 200));
            assert_eq!(core.saver.sleep(), Sleep::None);
            core.tick(Some(false), true, None, seconds(start, 250));
            assert_eq!(core.saver.sleep(), Sleep::None, "{sleep:?} during the run");
            core.saver.voice_end(seconds(start, 260));
            core.tick(Some(false), true, None, seconds(start, 269));
            assert_eq!(core.saver.sleep(), Sleep::None, "{sleep:?} before the ten seconds");
            core.tick(Some(false), true, None, seconds(start, 270));
            assert_eq!(core.saver.sleep(), sleep);
        }
    }

    #[test]
    fn a_run_that_found_the_display_awake_leaves_the_normal_timer_alone() {
        let start = Instant::now();
        let mut core = core_with_a_ui(start);
        a_run(&mut core, 10, 20, start);
        core.tick(Some(false), true, None, seconds(start, 40));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 129));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 130));
        assert_eq!(core.saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn the_return_to_the_clock_falls_back_to_black_without_a_known_clock() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Clock, start);
        a_run(&mut core, 200, 210, start);
        core.tick(Some(false), false, None, seconds(start, 220));
        assert_eq!(core.saver.sleep(), Sleep::Black);
    }

    #[test]
    fn a_touch_cancels_the_return_and_the_normal_timer_runs() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Black, start);
        a_run(&mut core, 200, 210, start);
        core.saver.touch_down(true, seconds(start, 215));
        core.tick(Some(false), true, None, seconds(start, 225));
        core.tick(Some(false), true, None, seconds(start, 334));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 335));
        assert_eq!(core.saver.sleep(), Sleep::Black);
    }

    #[test]
    fn a_set_cancels_the_return_and_the_normal_timer_runs() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Clock, start);
        a_run(&mut core, 200, 210, start);
        core.saver.activity(seconds(start, 214));
        core.tick(Some(false), true, None, seconds(start, 225));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 333));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 334));
        assert_eq!(core.saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn presence_near_cancels_the_return_only_with_wake_on_presence() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Clock, start);
        a_run(&mut core, 200, 210, start);
        core.tick(Some(true), true, None, seconds(start, 215));
        core.tick(Some(false), true, None, seconds(start, 225));
        assert_eq!(core.saver.sleep(), Sleep::None);

        let mut core = sleeping_core(Sleep::Clock, start);
        core.settings.wake_on_presence = false;
        a_run(&mut core, 200, 210, start);
        core.tick(Some(true), true, None, seconds(start, 215));
        core.tick(Some(true), true, None, seconds(start, 220));
        assert_eq!(core.saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn runs_that_follow_each_other_count_from_the_last_end() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Black, start);
        a_run(&mut core, 200, 210, start);
        core.tick(Some(false), true, None, seconds(start, 215));
        a_run(&mut core, 216, 230, start);
        core.tick(Some(false), true, None, seconds(start, 239));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 240));
        assert_eq!(core.saver.sleep(), Sleep::Black);
    }

    #[test]
    fn a_run_does_not_return_while_it_is_in_progress_however_long_it_lasts() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Clock, start);
        core.saver.voice_wake(seconds(start, 200));
        core.show(1, "voice", seconds(start, 200));
        core.tick(Some(false), true, None, seconds(start, 600));
        assert_eq!(core.saver.sleep(), Sleep::None);
    }

    #[test]
    fn the_voice_screen_keeps_the_return_counted_from_the_run_end() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Clock, start);
        core.saver.voice_wake(seconds(start, 200));
        core.saver.voice_end(seconds(start, 205));
        core.show(1, "voice", seconds(start, 206));
        core.tick(Some(false), true, None, seconds(start, 208));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.show(1, "dashboard", seconds(start, 209));
        core.tick(Some(false), true, None, seconds(start, 214));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 215));
        assert_eq!(core.saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn presence_steadily_near_through_a_run_from_off_keeps_the_return() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Off, start);
        core.tick(Some(true), true, None, seconds(start, 190));
        assert_eq!(core.saver.sleep(), Sleep::Off);
        a_run(&mut core, 200, 210, start);
        for at in [205, 212, 216, 219] {
            core.tick(Some(true), true, None, seconds(start, at));
            assert_eq!(core.saver.sleep(), Sleep::None, "{at}");
        }
        core.tick(Some(true), true, None, seconds(start, 220));
        assert_eq!(core.saver.sleep(), Sleep::Off);
    }

    #[test]
    fn presence_that_leaves_and_comes_back_during_the_return_from_off_cancels_it() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Off, start);
        a_run(&mut core, 200, 210, start);
        core.tick(Some(false), true, None, seconds(start, 211));
        core.tick(Some(false), true, None, seconds(start, 216));
        core.tick(Some(true), true, None, seconds(start, 217));
        core.tick(Some(true), true, None, seconds(start, 225));
        assert_eq!(core.saver.sleep(), Sleep::None);
    }

    #[test]
    fn a_run_that_starts_just_before_the_return_blocks_it() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Off, start);
        a_run(&mut core, 200, 210, start);
        core.tick(Some(false), true, None, seconds(start, 215));
        core.saver.voice_start();
        core.tick(Some(false), true, None, seconds(start, 220));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.saver.voice_wake(seconds(start, 220));
        core.hold_for_speech(true, seconds(start, 220));
        core.tick(Some(false), true, None, seconds(start, 225));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.hold_for_speech(false, seconds(start, 230));
        core.saver.voice_end(seconds(start, 230));
        core.tick(Some(false), true, None, seconds(start, 239));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 240));
        assert_eq!(core.saver.sleep(), Sleep::Off);
    }

    #[test]
    fn the_return_waits_for_the_speech_stage_of_a_later_run() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Off, start);
        core.saver.voice_wake(seconds(start, 200));
        core.saver.voice_end(seconds(start, 205));
        core.hold_for_speech(true, seconds(start, 210));
        core.tick(Some(false), true, None, seconds(start, 216));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.hold_for_speech(false, seconds(start, 217));
        core.tick(Some(false), true, None, seconds(start, 218));
        assert_eq!(core.saver.sleep(), Sleep::Off);
    }

    #[test]
    fn a_long_run_does_not_let_the_normal_timer_sleep_through_it() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Off, start);
        core.saver.voice_wake(seconds(start, 200));
        core.tick(Some(false), true, None, seconds(start, 250));
        core.tick(Some(false), true, None, seconds(start, 400));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.saver.voice_end(seconds(start, 401));
        core.tick(Some(false), true, None, seconds(start, 411));
        assert_eq!(core.saver.sleep(), Sleep::Off);
    }

    #[test]
    fn an_announcement_a_ringing_timer_or_identify_forgets_the_return() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Clock, start);
        a_run(&mut core, 200, 210, start);
        core.saver.wake(seconds(start, 212));
        core.tick(Some(false), true, None, seconds(start, 230));
        assert_eq!(core.saver.sleep(), Sleep::None);
    }

    #[test]
    fn the_ui_leaving_forgets_a_return_to_the_clock_but_not_one_to_off() {
        for (sleep, after) in [(Sleep::Clock, Sleep::None), (Sleep::Black, Sleep::None), (Sleep::Off, Sleep::Off)] {
            let start = Instant::now();
            let mut core = sleeping_core(sleep, start);
            a_run(&mut core, 200, 210, start);
            core.screens.left(1, seconds(start, 212));
            core.tick(Some(false), true, None, seconds(start, 213));
            core.tick(Some(false), true, None, seconds(start, 230));
            assert_eq!(core.saver.sleep(), after, "{sleep:?}");
        }
    }

    #[test]
    fn mode_off_forgets_a_return_to_the_clock_but_not_one_to_off() {
        for (sleep, after) in [(Sleep::Clock, Sleep::None), (Sleep::Off, Sleep::Off)] {
            let start = Instant::now();
            let mut core = sleeping_core(sleep, start);
            a_run(&mut core, 200, 210, start);
            core.settings = settings(Mode::Off);
            core.tick(Some(false), true, None, seconds(start, 230));
            assert_eq!(core.saver.sleep(), after, "{sleep:?}");
        }
    }

    #[test]
    fn a_screensaver_switched_to_black_during_the_window_returns_to_black() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Clock, start);
        a_run(&mut core, 200, 210, start);
        core.settings = settings(Mode::Black);
        core.tick(Some(false), true, None, seconds(start, 220));
        assert_eq!(core.saver.sleep(), Sleep::Black);
    }

    #[test]
    fn another_holding_screen_cancels_the_return() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Clock, start);
        a_run(&mut core, 200, 210, start);
        core.show(1, "info", seconds(start, 212));
        core.tick(Some(false), true, None, seconds(start, 213));
        core.show(1, "dashboard", seconds(start, 214));
        core.tick(Some(false), true, None, seconds(start, 230));
        assert_eq!(core.saver.sleep(), Sleep::None);
    }

    #[test]
    fn a_display_light_turned_off_after_a_run_stays_off_and_the_next_timer_sleep_is_black() {
        let start = Instant::now();
        let mut core = sleeping_core(Sleep::Clock, start);
        a_run(&mut core, 200, 210, start);
        core.display_off(seconds(start, 212));
        core.tick(Some(false), true, None, seconds(start, 230));
        assert_eq!(core.saver.sleep(), Sleep::Off);
        core.saver.touch_down(true, seconds(start, 300));
        core.tick(Some(false), true, None, seconds(start, 420));
        assert_eq!(core.saver.sleep(), Sleep::Black);
    }

    #[test]
    fn the_voice_screen_holds_the_timer_and_the_sensor_says_voice() {
        let start = Instant::now();
        let mut core = core_with_a_ui(start);
        core.show(1, "voice", start);
        core.tick(Some(false), true, None, seconds(start, 1000));
        assert_eq!(core.saver.sleep(), Sleep::None);
        assert_eq!(screen_shown(Sleep::None, core.screens.current()), Some("voice"));
        assert!(core.screens.held() && !core.screens.held_apart_from_voice() && !core.screens.waking());
        core.show(1, "dashboard", seconds(start, 1000));
        core.tick(Some(false), true, None, seconds(start, 1119));
        assert_eq!(core.saver.sleep(), Sleep::None);
        core.tick(Some(false), true, None, seconds(start, 1120));
        assert_eq!(core.saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn the_screen_sensor_names_the_agents_own_sleep_first() {
        assert_eq!(screen_shown(Sleep::None, Some("control-centre")), Some("control centre"));
        assert_eq!(screen_shown(Sleep::None, None), None);
        assert_eq!(screen_shown(Sleep::Clock, Some("dashboard")), Some("screensaver"));
        assert_eq!(screen_shown(Sleep::Black, None), Some("screensaver"));
        assert_eq!(screen_shown(Sleep::Off, Some("dashboard")), Some("display off"));
    }

    #[test]
    fn without_a_ui_neither_a_touch_nor_presence_wakes_a_display_turned_off() {
        let wake = Settings::default();
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.presence(Some(false), &wake, false, start);
        saver.display_off(start);
        saver.touch_down(false, seconds(start, 1));
        saver.presence(Some(false), &wake, false, seconds(start, 7));
        saver.presence(Some(true), &wake, false, seconds(start, 8));
        assert_eq!(saver.sleep(), Sleep::Off);
        saver.touch_down(true, seconds(start, 9));
        assert_eq!(saver.sleep(), Sleep::None);
        let (mut black, now) = sleeping(Mode::Black);
        black.touch_down(false, now);
        assert_eq!(black.sleep(), Sleep::None);
    }

    #[test]
    fn after_a_wake_from_off_the_next_sleep_is_black_until_a_turn_on() {
        let clock = Settings::default();
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.display_off(start);
        saver.touch_down(true, seconds(start, 1));
        saver.tick(&clock, AWAKE, seconds(start, 121));
        assert_eq!(saver.sleep(), Sleep::Black);
        saver.touch_down(true, seconds(start, 122));
        saver.tick(&clock, AWAKE, seconds(start, 242));
        assert_eq!(saver.sleep(), Sleep::Black);
        saver.turn_on(seconds(start, 243));
        saver.tick(&clock, AWAKE, seconds(start, 363));
        assert_eq!(saver.sleep(), Sleep::Clock);
        saver.display_off(seconds(start, 364));
        saver.turn_on(seconds(start, 365));
        saver.tick(&clock, AWAKE, seconds(start, 485));
        assert_eq!(saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn only_a_room_seen_turning_from_dark_to_light_forgets_the_black_after_off() {
        let start = Instant::now();
        for (at_wake, later, sleep) in [
            (Some(true), Some(true), Sleep::Black),
            (Some(true), None, Sleep::Black),
            (None, Some(false), Sleep::Black),
            (Some(true), Some(false), Sleep::Clock),
            (Some(false), Some(false), Sleep::Clock),
            (Some(false), Some(true), Sleep::Clock),
        ] {
            let mut core = Core { settings: settings(Mode::Clock), saver: Saver::new(Sleep::None, start), screens: Screens::default(), speech: false, off_pending: false };
            core.screens.shown(1, "dashboard");
            core.tick(Some(false), true, at_wake, start);
            core.saver.display_off(start);
            core.saver.touch_down(true, start);
            core.tick(Some(false), true, later, seconds(start, 1));
            core.tick(Some(false), true, later, seconds(start, 121));
            assert_eq!(core.saver.sleep(), sleep, "{at_wake:?} then {later:?}");
        }
    }

    #[test]
    fn a_new_mode_forgets_the_black_after_off() {
        let start = Instant::now();
        let mut core = Core { settings: settings(Mode::Clock), saver: Saver::new(Sleep::None, start), screens: Screens::default(), speech: false, off_pending: false };
        core.screens.shown(1, "dashboard");
        core.saver.display_off(start);
        core.saver.touch_down(true, start);
        core.saver.forget_black_next();
        core.tick(Some(false), true, Some(true), seconds(start, 120));
        assert_eq!(core.saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn awake_the_screen_sensor_does_not_repeat_the_uis_last_sleep_screen() {
        assert_eq!(screen_shown(Sleep::None, Some("screensaver")), None);
        assert_eq!(screen_shown(Sleep::None, Some("display-off")), None);
        assert_eq!(screen_shown(Sleep::None, Some("dashboard")), Some("dashboard"));
    }

    #[test]
    fn a_restart_during_the_clock_comes_back_black_and_one_in_off_stays_off() {
        let start = Instant::now();
        let mut awake = Saver::new(Sleep::None, start);
        awake.black_after_a_restart();
        assert_eq!(awake.sleep(), Sleep::Black);
        awake.tick(&settings(Mode::Clock), AWAKE, seconds(start, 1));
        assert_eq!(awake.sleep(), Sleep::Black);
        let mut dark = Saver::new(Sleep::None, start);
        dark.display_off(start);
        dark.black_after_a_restart();
        assert_eq!(dark.sleep(), Sleep::Off);
    }

    #[test]
    fn the_screen_sensor_uses_the_words_of_the_design() {
        assert_eq!(screen_words("signed-out"), Some("signed out"));
        assert_eq!(screen_words("dashboard-problem"), Some("dashboard problem"));
        assert_eq!(screen_words("wifi-changed"), Some("wi-fi changed"));
        assert_eq!(screen_words("display-off"), Some("display off"));
        assert_eq!(screen_words("control-centre"), Some("control centre"));
        assert_eq!(screen_words("dashboard"), Some("dashboard"));
        assert_eq!(screen_words("Dashboard"), None);
    }

    #[test]
    fn the_clock_falls_back_to_black_and_black_never_lights_by_itself() {
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        let no_clock = Situation { ui: true, held: false, other_held: false, speech: false, clock: false };
        saver.tick(&settings(Mode::Clock), no_clock, seconds(start, 120));
        assert_eq!(saver.sleep(), Sleep::Black);
        saver.tick(&settings(Mode::Clock), AWAKE, seconds(start, 121));
        assert_eq!(saver.sleep(), Sleep::Black);
        let (mut saver, now) = sleeping(Mode::Clock);
        saver.tick(&settings(Mode::Clock), no_clock, now);
        assert_eq!(saver.sleep(), Sleep::Black);
        saver.tick(&settings(Mode::Clock), AWAKE, now);
        assert_eq!(saver.sleep(), Sleep::Black);
    }

    #[test]
    fn black_applies_while_asleep_and_off_wakes() {
        let (mut saver, now) = sleeping(Mode::Clock);
        saver.tick(&settings(Mode::Black), AWAKE, now);
        assert_eq!(saver.sleep(), Sleep::Black);
        saver.tick(&settings(Mode::Clock), AWAKE, now);
        assert_eq!(saver.sleep(), Sleep::Black);
        saver.tick(&settings(Mode::Off), AWAKE, now);
        assert_eq!(saver.sleep(), Sleep::None);
    }

    #[test]
    fn a_touch_down_wakes_from_every_sleep_and_restarts_the_timer() {
        for mode in [Mode::Clock, Mode::Black] {
            let (mut saver, now) = sleeping(mode);
            saver.wake(now);
            assert_eq!(saver.sleep(), Sleep::None);
            saver.tick(&settings(mode), AWAKE, now + Duration::from_secs(119));
            assert_eq!(saver.sleep(), Sleep::None);
        }
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.display_off(start);
        saver.wake(start);
        assert_eq!(saver.sleep(), Sleep::None);
    }

    #[test]
    fn only_a_touch_down_counts_as_one() {
        assert!(touch_down(EV_KEY, BTN_TOUCH, 1));
        assert!(touch_down(EV_ABS, ABS_MT_TRACKING_ID, 0));
        assert!(touch_down(EV_ABS, ABS_MT_TRACKING_ID, 4711));
        assert!(!touch_down(EV_KEY, BTN_TOUCH, 0));
        assert!(!touch_down(EV_ABS, ABS_MT_TRACKING_ID, -1));
        assert!(!touch_down(EV_ABS, 0x35, 200));
        assert!(!touch_down(EV_ABS, 0x2f, 1));
        assert!(!touch_down(0, 0, 0));
    }

    #[test]
    fn the_timer_never_ends_a_sleep_and_activity_while_asleep_does_not_wake() {
        let (mut saver, now) = sleeping(Mode::Black);
        saver.activity(now);
        saver.tick(&settings(Mode::Black), AWAKE, now + Duration::from_secs(1000));
        assert_eq!(saver.sleep(), Sleep::Black);
        let start = Instant::now();
        let mut off = Saver::new(Sleep::None, start);
        off.display_off(start);
        off.tick(&settings(Mode::Off), AWAKE, seconds(start, 1000));
        assert_eq!(off.sleep(), Sleep::Off);
    }

    #[test]
    fn presence_near_wakes_on_its_rising_edge_and_holds_the_timer() {
        let (mut saver, now) = sleeping(Mode::Clock);
        let wake = Settings::default();
        saver.presence(Some(false), &wake, true, now);
        assert_eq!(saver.sleep(), Sleep::Clock);
        saver.presence(Some(true), &wake, true, now);
        assert_eq!(saver.sleep(), Sleep::None);
        saver.tick(&wake, AWAKE, now + Duration::from_secs(1000));
        assert_eq!(saver.sleep(), Sleep::None);
        saver.presence(Some(false), &wake, true, now + Duration::from_secs(1000));
        saver.tick(&wake, AWAKE, now + Duration::from_secs(1119));
        assert_eq!(saver.sleep(), Sleep::None);
        saver.tick(&wake, AWAKE, now + Duration::from_secs(1120));
        assert_eq!(saver.sleep(), Sleep::Clock);
    }

    #[test]
    fn presence_that_stays_near_does_not_wake_and_unknown_is_not_near() {
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        let wake = Settings::default();
        saver.presence(Some(true), &wake, true, start);
        saver.display_off(start);
        saver.presence(Some(true), &wake, true, seconds(start, 10));
        assert_eq!(saver.sleep(), Sleep::Off);
        saver.presence(None, &wake, true, seconds(start, 11));
        saver.tick(&wake, AWAKE, seconds(start, 200));
        assert_eq!(saver.sleep(), Sleep::Off);
        saver.presence(Some(false), &wake, true, seconds(start, 201));
        saver.presence(Some(false), &wake, true, seconds(start, 206));
        saver.presence(Some(true), &wake, true, seconds(start, 207));
        assert_eq!(saver.sleep(), Sleep::None);
    }

    #[test]
    fn without_wake_on_presence_presence_neither_wakes_nor_holds() {
        let quiet = Settings { wake_on_presence: false, ..Settings::default() };
        let (mut saver, now) = sleeping(Mode::Clock);
        saver.presence(Some(true), &quiet, true, now);
        assert_eq!(saver.sleep(), Sleep::Clock);
        let start = Instant::now();
        let mut awake = Saver::new(Sleep::None, start);
        awake.presence(Some(true), &quiet, true, start);
        awake.tick(&quiet, AWAKE, seconds(start, 120));
        assert_eq!(awake.sleep(), Sleep::Clock);
    }

    #[test]
    fn display_off_from_the_panel_ignores_presence_until_five_seconds_not_near() {
        let wake = Settings::default();
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.presence(Some(true), &wake, true, start);
        saver.display_off(start);
        saver.presence(Some(false), &wake, true, seconds(start, 1));
        saver.presence(Some(true), &wake, true, seconds(start, 3));
        assert_eq!(saver.sleep(), Sleep::Off);
        saver.presence(Some(false), &wake, true, seconds(start, 4));
        saver.presence(Some(false), &wake, true, start + Duration::from_millis(8_900));
        saver.presence(Some(true), &wake, true, seconds(start, 9));
        assert_eq!(saver.sleep(), Sleep::Off);
        saver.presence(Some(false), &wake, true, seconds(start, 10));
        saver.presence(Some(false), &wake, true, seconds(start, 15));
        assert_eq!(saver.sleep(), Sleep::Off);
        saver.presence(Some(true), &wake, true, seconds(start, 16));
        assert_eq!(saver.sleep(), Sleep::None);
    }

    #[test]
    fn display_off_from_the_panel_counts_not_near_only_from_the_command() {
        let wake = Settings::default();
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.presence(Some(false), &wake, true, start);
        saver.display_off(seconds(start, 60));
        saver.presence(Some(false), &wake, true, seconds(start, 64));
        saver.presence(Some(true), &wake, true, seconds(start, 64));
        assert_eq!(saver.sleep(), Sleep::Off);
        saver.presence(Some(false), &wake, true, seconds(start, 65));
        saver.presence(Some(false), &wake, true, seconds(start, 70));
        saver.presence(Some(true), &wake, true, seconds(start, 70));
        assert_eq!(saver.sleep(), Sleep::None);
    }

    #[test]
    fn a_gap_in_presence_restarts_the_five_seconds() {
        let wake = Settings::default();
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.display_off(start);
        saver.presence(Some(false), &wake, true, seconds(start, 1));
        saver.presence(None, &wake, true, seconds(start, 4));
        saver.presence(Some(false), &wake, true, seconds(start, 5));
        saver.presence(Some(true), &wake, true, seconds(start, 7));
        assert_eq!(saver.sleep(), Sleep::Off);
    }

    #[test]
    fn a_display_off_ignores_presence_for_five_seconds_even_with_nobody_near() {
        let wake = Settings::default();
        let start = Instant::now();
        let mut saver = Saver::new(Sleep::None, start);
        saver.presence(Some(false), &wake, true, start);
        saver.display_off(start);
        saver.presence(Some(true), &wake, true, start + Duration::from_millis(100));
        assert_eq!(saver.sleep(), Sleep::Off);
        saver.presence(Some(false), &wake, true, seconds(start, 2));
        saver.presence(Some(false), &wake, true, seconds(start, 7));
        saver.presence(Some(true), &wake, true, seconds(start, 8));
        assert_eq!(saver.sleep(), Sleep::None);
    }

    #[test]
    fn only_clock_and_none_keep_the_backlight_lit() {
        assert!(Sleep::None.lit() && Sleep::Clock.lit());
        assert!(!Sleep::Black.lit() && !Sleep::Off.lit());
        assert_eq!([Sleep::None, Sleep::Clock, Sleep::Black, Sleep::Off].map(Sleep::key), ["none", "clock", "black", "off"]);
    }

    #[test]
    fn finds_the_touchscreen_by_its_name() {
        let class = std::env::temp_dir().join(format!("wallview-input-{}", std::process::id()));
        let _ = fs::remove_dir_all(&class);
        let input = |event: &str, name: &str, bus: &str, properties: &str, axes: &str| {
            let device = class.join(event).join("device");
            fs::create_dir_all(device.join("id")).unwrap();
            fs::create_dir_all(device.join("capabilities")).unwrap();
            fs::write(device.join("name"), format!("{name}\n")).unwrap();
            fs::write(device.join("id/bustype"), format!("{bus}\n")).unwrap();
            fs::write(device.join("properties"), format!("{properties}\n")).unwrap();
            fs::write(device.join("capabilities/abs"), format!("{axes}\n")).unwrap();
        };
        let multitouch = "260800000000003";
        input("event0", "gpio-keys", "0019", "0", "0");
        input("event1", "WallView touchscreen", "0006", "2", multitouch);
        fs::create_dir_all(class.join("mouse0/device")).unwrap();
        fs::write(class.join("mouse0/device/name"), "WallView touchscreen\n").unwrap();
        assert_eq!(find_touchscreen(&class), Some((PathBuf::from("/dev/input/event1"), false)));
        input("event3", "Chipsemi CHSC5xxx Touchscreen", "0018", "2", multitouch);
        assert_eq!(find_touchscreen(&class), Some((PathBuf::from("/dev/input/event1"), false)));
        fs::write(class.join("event1/device/name"), "touch replay\n").unwrap();
        assert_eq!(find_touchscreen(&class), Some((PathBuf::from("/dev/input/event3"), true)));
        input("event2", "Hynitron cst3xx Touchscreen", "0018", "2", "1 260800000000003");
        assert_eq!(find_touchscreen(&class), Some((PathBuf::from("/dev/input/event2"), true)));
        input("event2", "a pen", "0018", "0", multitouch);
        input("event3", "a touchpad", "0018", "4", multitouch);
        assert_eq!(find_touchscreen(&class), None);
        input("event3", "single touch", "0018", "2", "3");
        assert_eq!(find_touchscreen(&class), None);
        fs::remove_dir_all(&class).unwrap();
        assert_eq!(find_touchscreen(&class), None);
    }

    fn event(kind: u16, code: u16, value: i32) -> Vec<u8> {
        let event = libc::input_event { time: libc::timeval { tv_sec: 1, tv_usec: 2 }, type_: kind, code, value };
        unsafe { std::slice::from_raw_parts((&event as *const libc::input_event).cast::<u8>(), std::mem::size_of::<libc::input_event>()) }.to_vec()
    }

    #[test]
    fn the_touch_reader_tells_touch_downs_from_other_activity_and_ends_when_the_device_goes() {
        use std::io::Write;
        let (mut reader, mut writer) = std::os::unix::net::UnixStream::pair().unwrap();
        writer.write_all(&[event(EV_ABS, ABS_MT_TRACKING_ID, 3), event(EV_KEY, BTN_TOUCH, 1), event(0, 0, 0)].concat()).unwrap();
        let mut batches = Vec::new();
        let writing = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            writer.write_all(&[event(EV_ABS, ABS_MT_TRACKING_ID, -1), event(EV_KEY, BTN_TOUCH, 0), event(0, 0, 0)].concat()).unwrap();
            thread::sleep(Duration::from_millis(100));
        });
        let ended = read_touches(&mut reader, Duration::from_millis(20), || false, |down| batches.push(down));
        writing.join().unwrap();
        assert_eq!(ended.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(batches, [true, false]);
    }

    #[test]
    fn the_raw_touch_reader_stops_once_the_touchscreen_of_the_ui_is_there() {
        let (mut reader, _writer) = std::os::unix::net::UnixStream::pair().unwrap();
        let checks = std::cell::Cell::new(0);
        let replaced = || {
            checks.set(checks.get() + 1);
            checks.get() == 3
        };
        assert!(read_touches(&mut reader, Duration::from_millis(10), replaced, |_| panic!("no touches")).is_ok());
        assert_eq!(checks.get(), 3);
    }

    #[test]
    fn the_raw_touch_reader_notices_the_touchscreen_of_the_ui_during_steady_traffic() {
        use std::io::Write;
        let (mut reader, mut writer) = std::os::unix::net::UnixStream::pair().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let writing_stop = Arc::clone(&stop);
        let writing = thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(2);
            while !writing_stop.load(Ordering::SeqCst) && Instant::now() < until {
                writer.write_all(&[event(EV_ABS, 0x35, 100), event(0, 0, 0)].concat()).unwrap();
                thread::sleep(Duration::from_millis(5));
            }
        });
        let started = Instant::now();
        let mut batches = 0;
        let ended = read_touches(&mut reader, Duration::from_millis(100), || started.elapsed() >= Duration::from_millis(300), |_| batches += 1);
        stop.store(true, Ordering::SeqCst);
        writing.join().unwrap();
        assert!(ended.is_ok(), "{ended:?}");
        assert!(batches > 10, "{batches}");
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    }

    #[test]
    fn decodes_input_events_of_the_kernel_layout() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<libc::input_event>(), 24);
        let event = libc::input_event { time: libc::timeval { tv_sec: 1, tv_usec: 2 }, type_: EV_KEY, code: BTN_TOUCH, value: 1 };
        let bytes = unsafe { std::slice::from_raw_parts((&event as *const libc::input_event).cast::<u8>(), std::mem::size_of::<libc::input_event>()) };
        assert_eq!(decode(bytes), (EV_KEY, BTN_TOUCH, 1));
    }
}
