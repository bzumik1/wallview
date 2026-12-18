use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::brightness::{Level, Phase};
use crate::device::Device;
use crate::esphome::KeyStore;
use crate::settings::{self, Setting};
use crate::voice::{Mode, Voice, MAXIMUM_VOLUME};

pub const SCREEN: &str = "control-centre";
const SWITCH_FILE: &str = "/data/wallview/control-centre";
const END_GRACE: Duration = Duration::from_secs(1);
const VOLUME_DRAG_TIMEOUT: Duration = Duration::from_secs(1);
const LOG_EVERY: Duration = Duration::from_secs(60);
const IDLE: Duration = Duration::from_secs(60);
const MOST_WAITING_VOICE_COMMANDS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Control {
    Brightness,
    AutoBrightness,
    Volume,
    VoiceMode,
    MicrophoneMute,
    DisplayOff,
}

impl Control {
    fn from_name(name: &str) -> Option<Control> {
        Some(match name {
            "brightness" => Control::Brightness,
            "auto_brightness" => Control::AutoBrightness,
            "volume" => Control::Volume,
            "voice_mode" => Control::VoiceMode,
            "microphone_mute" => Control::MicrophoneMute,
            "display_off" => Control::DisplayOff,
            _ => return None,
        })
    }

    fn of(setting: Setting) -> Control {
        match setting {
            Setting::Brightness(_) => Control::Brightness,
            Setting::AutoBrightness(_) => Control::AutoBrightness,
            Setting::Volume(_) => Control::Volume,
            Setting::VoiceMode(_) | Setting::RememberedWakeWordMode => Control::VoiceMode,
            Setting::MicrophoneMute(_) => Control::MicrophoneMute,
            Setting::Display(_) => Control::DisplayOff,
        }
    }

    fn lane(self) -> Control {
        match self {
            Control::MicrophoneMute => Control::VoiceMode,
            control => control,
        }
    }

    fn slider(self) -> bool {
        matches!(self, Control::Brightness | Control::Volume)
    }

    fn toggle_lane(self) -> bool {
        matches!(self, Control::AutoBrightness | Control::VoiceMode)
    }

    fn interval(self) -> Duration {
        match self {
            Control::Brightness => Duration::from_micros(1_000_000 / 30),
            Control::Volume => Duration::from_millis(1000 / 8),
            _ => Duration::from_millis(1000 / 2),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Command {
    pub setting: Setting,
    pub phase: Phase,
}

fn number(value: Option<&Value>, range: std::ops::RangeInclusive<u64>) -> Result<u32, &'static str> {
    let value = value.ok_or("a value is missing")?.as_u64().ok_or("a value is not a whole number")?;
    range.contains(&value).then_some(value as u32).ok_or("a value is out of range")
}

fn toggle(value: Option<&Value>) -> Result<bool, &'static str> {
    value.ok_or("a value is missing")?.as_bool().ok_or("a value is not true or false")
}

pub fn parse(message: &Value) -> Result<Command, &'static str> {
    let control = message.get("control").and_then(Value::as_str).and_then(Control::from_name).ok_or("an unknown control")?;
    let value = message.get("value");
    let phase = match (message.get("phase").map(Value::as_str), control.slider()) {
        (Some(Some("drag")), true) => Phase::Drag,
        (Some(Some("end")), true) => Phase::End,
        (None, false) | (Some(Some("end")), false) => Phase::Set,
        _ => return Err("a phase that does not fit the control"),
    };
    let setting = match control {
        Control::Brightness => Setting::Brightness(Level::Percent(number(value, 1..=100)?)),
        Control::AutoBrightness => Setting::AutoBrightness(toggle(value)?),
        Control::Volume => Setting::Volume(number(value, 0..=MAXIMUM_VOLUME as u64)?),
        Control::MicrophoneMute => Setting::MicrophoneMute(toggle(value)?),
        Control::VoiceMode => match value.ok_or("a value is missing")?.as_str().ok_or("a value is not text")? {
            "off" => Setting::VoiceMode(Mode::Off),
            "button" => Setting::VoiceMode(Mode::Button),
            "wake-word" => Setting::RememberedWakeWordMode,
            _ => return Err("a value is out of range"),
        },
        Control::DisplayOff => match value {
            None | Some(Value::Null) => Setting::Display(false),
            Some(_) => return Err("display_off takes no value"),
        },
    };
    Ok(Command { setting, phase })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Gate {
    pub provisioned: bool,
    pub enabled: bool,
    pub lit: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Apply(Command),
    EndBrightnessDrag,
    StoreMute,
    StoreVoice,
    StoreBrightness,
}

#[derive(Clone, Copy, Default)]
struct Screen {
    open: bool,
    closed_at: Option<Instant>,
    left: bool,
}

#[derive(Default)]
struct Slot {
    applied_at: Option<Instant>,
    queue: VecDeque<(u64, Command)>,
}

impl Slot {
    fn ready_at(&self, control: Control) -> Option<Instant> {
        self.applied_at.map(|applied_at| applied_at + control.interval())
    }

    fn ready(&self, control: Control, now: Instant) -> bool {
        self.ready_at(control).is_none_or(|ready_at| now >= ready_at)
    }

    fn queue(&mut self, client: u64, command: Command) {
        if Control::of(command.setting).lane() == Control::VoiceMode {
            if self.queue.len() >= MOST_WAITING_VOICE_COMMANDS {
                self.keep_newest_of_each_control();
            }
            if self.queue.back().is_some_and(|(_, queued)| Control::of(queued.setting) == Control::of(command.setting)) {
                self.queue.pop_back();
            }
        } else if command.phase != Phase::Drag {
            self.queue.clear();
        } else if self.queue.back().is_some_and(|(_, queued)| queued.phase == Phase::Drag) {
            self.queue.pop_back();
        }
        self.queue.push_back((client, command));
    }

    fn keep_newest_of_each_control(&mut self) {
        let newest = |control| self.queue.iter().rev().find(|(_, queued)| Control::of(queued.setting) == control).copied();
        let kept: VecDeque<(u64, Command)> = [Control::VoiceMode, Control::MicrophoneMute].into_iter().filter_map(newest).collect();
        self.queue = kept;
    }
}

#[derive(Default)]
pub struct ControlCentre {
    screens: HashMap<u64, Screen>,
    slots: BTreeMap<Control, Slot>,
    volume_drag: Option<(u64, Instant)>,
    brightness_drag: Option<u64>,
    outside_voice_choices: u64,
    outside_auto_choices: u64,
}

impl ControlCentre {
    pub fn screen(&mut self, client: u64, name: &str, now: Instant) -> Vec<Act> {
        let screen = self.screens.entry(client).or_default();
        let open = name == SCREEN;
        if !open {
            let returning = matches!(name, "dashboard" | "offline");
            for (lane, slot) in &mut self.slots {
                if !returning || !lane.toggle_lane() {
                    slot.queue.retain(|(owner, command)| *owner != client || command.phase == Phase::End);
                }
            }
        }
        if screen.open == open {
            return Vec::new();
        }
        screen.open = open;
        if open {
            screen.closed_at = None;
            Vec::new()
        } else {
            screen.closed_at = Some(now);
            self.end_drags_of(client)
        }
    }

    pub fn left(&mut self, client: u64, now: Instant) -> Vec<Act> {
        let screen = self.screens.entry(client).or_default();
        if screen.open {
            screen.open = false;
            screen.closed_at = Some(now);
        }
        screen.left = true;
        for slot in self.slots.values_mut() {
            slot.queue.retain(|(owner, command)| *owner != client || command.phase == Phase::End);
        }
        self.end_drags_of(client)
    }

    fn end_drags_of(&mut self, client: u64) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.volume_drag.is_some_and(|(owner, _)| owner == client) {
            self.volume_drag = None;
            acts.push(Act::StoreVoice);
        }
        if self.brightness_drag == Some(client) {
            self.brightness_drag = None;
            acts.push(Act::EndBrightnessDrag);
        }
        acts
    }

    fn outside_auto_choices(&mut self, choices: u64) {
        if choices != self.outside_auto_choices {
            self.outside_auto_choices = choices;
            if let Some(slot) = self.slots.get_mut(&Control::AutoBrightness) {
                slot.queue.clear();
            }
        }
    }

    pub fn outside_voice_choices(&mut self, choices: u64) {
        if choices != self.outside_voice_choices {
            self.outside_voice_choices = choices;
            if let Some(slot) = self.slots.get_mut(&Control::VoiceMode) {
                slot.queue.clear();
            }
        }
    }

    pub fn set(&mut self, client: u64, command: Command, gate: Gate, now: Instant) -> Result<Vec<Act>, &'static str> {
        if self.screens.get(&client).is_some_and(|screen| screen.left) {
            return Err("the control centre is not shown");
        }
        check(&self.screens, client, &command, gate, now)?;
        let lane = Control::of(command.setting).lane();
        let slot = self.slots.entry(lane).or_default();
        if command.setting == Setting::MicrophoneMute(true) {
            slot.queue.retain(|(_, queued)| queued.setting != Setting::MicrophoneMute(false));
            slot.applied_at = Some(now);
            return Ok(self.applied(client, command, now));
        }
        if slot.queue.is_empty() && slot.ready(lane, now) {
            slot.applied_at = Some(now);
            return Ok(self.applied(client, command, now));
        }
        slot.queue(client, command);
        Ok(Vec::new())
    }

    fn applied(&mut self, client: u64, command: Command, now: Instant) -> Vec<Act> {
        match (Control::of(command.setting), command.phase) {
            (Control::Volume, Phase::Drag) => self.volume_drag = Some((client, now)),
            (Control::Volume, _) => self.volume_drag = None,
            (Control::Brightness, Phase::Drag) => self.brightness_drag = Some(client),
            (Control::Brightness, _) => self.brightness_drag = None,
            _ => {}
        }
        vec![Act::Apply(command)]
    }

    pub fn due(&mut self, now: Instant, gate: impl Fn() -> Gate) -> (Vec<Act>, Vec<&'static str>) {
        let mut acts = Vec::new();
        let mut dropped = Vec::new();
        let mut ready = Vec::new();
        for (control, slot) in &mut self.slots {
            if !slot.ready(*control, now) {
                continue;
            }
            while let Some((client, command)) = slot.queue.pop_front() {
                let allowed = if control.toggle_lane() {
                    check_gate(&command, gate())
                } else {
                    check(&self.screens, client, &command, gate(), now)
                };
                match allowed {
                    Ok(()) => {
                        slot.applied_at = Some(now);
                        ready.push((client, command));
                        break;
                    }
                    Err(reason) => dropped.push(reason),
                }
            }
        }
        for (client, command) in ready {
            acts.extend(self.applied(client, command, now));
        }
        if self.volume_drag.is_some_and(|(_, at)| now.duration_since(at) >= VOLUME_DRAG_TIMEOUT) {
            self.volume_drag = None;
            acts.push(Act::StoreVoice);
        }
        self.screens.retain(|_, screen| !screen.left || screen.closed_at.is_some_and(|closed_at| now.duration_since(closed_at) < END_GRACE));
        (acts, dropped)
    }

    pub fn deadline(&self) -> Option<Instant> {
        let queued = self.slots.iter().filter(|(_, slot)| !slot.queue.is_empty()).filter_map(|(control, slot)| slot.ready_at(*control));
        let volume = self.volume_drag.map(|(_, at)| at + VOLUME_DRAG_TIMEOUT);
        queued.chain(volume).min()
    }
}

fn check(screens: &HashMap<u64, Screen>, client: u64, command: &Command, gate: Gate, now: Instant) -> Result<(), &'static str> {
    let screen = screens.get(&client).copied().unwrap_or_default();
    let ending = command.phase == Phase::End && screen.closed_at.is_some_and(|closed_at| now.duration_since(closed_at) < END_GRACE);
    if !screen.open && !ending {
        return Err("the control centre is not shown");
    }
    check_gate(command, gate)
}

fn check_gate(command: &Command, gate: Gate) -> Result<(), &'static str> {
    if !gate.provisioned {
        return Err("no API key is provisioned");
    }
    if !gate.enabled {
        return Err("the control centre is switched off");
    }
    if Control::of(command.setting) == Control::Brightness && !gate.lit {
        return Err("the display is off");
    }
    Ok(())
}

pub enum Event {
    Message(u64, Value),
    Left(u64),
}

#[derive(Default)]
struct Throttle {
    logged_at: HashMap<&'static str, Instant>,
}

impl Throttle {
    fn due(&mut self, reason: &'static str, now: Instant) -> bool {
        let due = self.logged_at.get(reason).is_none_or(|logged_at| now.duration_since(*logged_at) >= LOG_EVERY);
        if due {
            self.logged_at.insert(reason, now);
        }
        due
    }

    fn log(&mut self, reason: &'static str, now: Instant) {
        if self.due(reason, now) {
            crate::log_notice!("ui: a set command was dropped: {reason}");
        }
    }
}

fn enabled() -> bool {
    fs::read_to_string(SWITCH_FILE).map_or(true, |text| text.trim() != "off")
}

fn act_on_voice(voice: &Voice, setting: Setting, seen: u64) -> Option<Act> {
    match setting {
        Setting::MicrophoneMute(true) => voice.choose_mute(true).then_some(Act::StoreMute),
        setting => voice.choose_unless_overtaken(seen, |voice| choose_voice(voice, setting)).flatten(),
    }
}

fn choose_voice(voice: &Voice, setting: Setting) -> Option<Act> {
    match setting {
        Setting::MicrophoneMute(muted) => voice.choose_mute(muted).then_some(Act::StoreMute),
        Setting::VoiceMode(mode) => {
            voice.choose_mode(mode);
            Some(Act::StoreVoice)
        }
        Setting::RememberedWakeWordMode => match voice.wake_word_mode() {
            Some(mode) => {
                voice.choose_mode(mode);
                Some(Act::StoreVoice)
            }
            None => {
                crate::log_notice!("voice: no wake word mode to choose, none is set up");
                None
            }
        },
        _ => None,
    }
}

fn act(device: &Device, slow: &Sender<Act>, act: Act, seen: u64, auto_seen: u64) {
    let later = match act {
        Act::Apply(Command { setting: Setting::Brightness(_), .. }) if !device.display_awake() => None,
        Act::Apply(Command { setting: setting @ (Setting::MicrophoneMute(_) | Setting::VoiceMode(_) | Setting::RememberedWakeWordMode), .. }) => act_on_voice(&device.voice, setting, seen),
        Act::Apply(Command { setting: Setting::AutoBrightness(auto), .. }) => device.brightness_control.choose_auto(auto, auto_seen).then_some(Act::StoreBrightness),
        Act::Apply(command @ Command { setting: Setting::Brightness(_) | Setting::Display(_), .. }) => {
            settings::apply(device, command.setting, command.phase);
            None
        }
        Act::EndBrightnessDrag => {
            device.brightness_control.end_drag();
            None
        }
        Act::Apply(_) | Act::StoreMute | Act::StoreVoice | Act::StoreBrightness => Some(act),
    };
    if let Some(later) = later {
        let _ = slow.send(later);
    }
}

fn act_slowly(device: &Device, act: Act) {
    match act {
        Act::Apply(command) => settings::apply(device, command.setting, command.phase),
        Act::StoreVoice => device.voice.store_settings(),
        Act::StoreMute => device.voice.store_mute(),
        Act::StoreBrightness => device.brightness_control.persist(),
        Act::EndBrightnessDrag => device.brightness_control.end_drag(),
    }
}

fn merged(batch: Vec<Act>) -> Vec<Act> {
    let volume = |act: &Act| matches!(act, Act::Apply(Command { setting: Setting::Volume(_), .. }));
    let store = |act: &Act| matches!(act, Act::StoreMute | Act::StoreVoice | Act::StoreBrightness);
    let last_volume = batch.iter().rposition(volume);
    let later_duplicate = |index: usize, act: &Act| batch[index + 1..].contains(act);
    let kept: Vec<bool> = batch
        .iter()
        .enumerate()
        .map(|(index, act)| match act {
            Act::Apply(Command { setting: Setting::Volume(_), phase: Phase::Drag }) => Some(index) == last_volume,
            act if store(act) => !later_duplicate(index, act),
            _ => true,
        })
        .collect();
    batch.into_iter().zip(kept).filter_map(|(act, kept)| kept.then_some(act)).collect()
}

fn retries(voice_unsaved: bool, brightness_unsaved: bool) -> impl Iterator<Item = Act> {
    [(voice_unsaved, Act::StoreVoice), (brightness_unsaved, Act::StoreBrightness)].into_iter().filter_map(|(unsaved, act)| unsaved.then_some(act))
}

fn run_slowly(device: Device, acts: Receiver<Act>) {
    while let Ok(first) = acts.recv() {
        let mut batch: Vec<Act> = std::iter::once(first).chain(acts.try_iter()).collect();
        batch.extend(retries(device.voice.settings_unsaved(), device.brightness_control.unsaved()));
        for planned in merged(batch) {
            act_slowly(&device, planned);
        }
    }
}

pub fn run(device: Device, keys: KeyStore, events: Receiver<Event>) {
    let (slow, slow_acts) = mpsc::channel();
    let slow_device = device.clone();
    if let Err(error) = thread::Builder::new().name("ui-settings-io".into()).spawn(move || run_slowly(slow_device, slow_acts)) {
        crate::log_warning!("ui: cannot start a thread: {error}");
        return;
    }
    let mut centre = ControlCentre::default();
    let mut throttle = Throttle::default();
    let gate = || Gate { provisioned: keys.current().is_some(), enabled: enabled(), lit: device.display_awake() };
    loop {
        let timeout = centre.deadline().map_or(IDLE, |deadline| deadline.saturating_duration_since(Instant::now()));
        let event = match events.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let now = Instant::now();
        let seen = device.voice.outside_choices();
        centre.outside_voice_choices(seen);
        let auto_seen = device.brightness_control.outside_auto_choices();
        centre.outside_auto_choices(auto_seen);
        let acts = match event {
            None => Vec::new(),
            Some(Event::Left(client)) => {
                device.screensaver.ui_left(client);
                centre.left(client, now)
            }
            Some(Event::Message(client, message)) => match message.get("type").and_then(Value::as_str) {
                Some("screen") => {
                    let name = message.get("name").and_then(Value::as_str).unwrap_or_default();
                    device.screensaver.ui_screen(&device, client, name);
                    centre.screen(client, name, now)
                }
                Some("wake") => {
                    device.screensaver.ui_wake(&device);
                    Vec::new()
                }
                Some("set") => {
                    device.screensaver.activity();
                    match parse(&message).and_then(|command| centre.set(client, command, gate(), now)) {
                        Ok(acts) => acts,
                        Err(reason) => {
                            throttle.log(reason, now);
                            Vec::new()
                        }
                    }
                }
                _ => Vec::new(),
            },
        };
        let (due, dropped) = centre.due(Instant::now(), gate);
        for reason in dropped {
            throttle.log(reason, now);
        }
        for planned in acts.into_iter().chain(due) {
            act(&device, &slow, planned, seen, auto_seen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OPEN: Gate = Gate { provisioned: true, enabled: true, lit: true };

    fn command(setting: Setting, phase: Phase) -> Command {
        Command { setting, phase }
    }

    fn brightness(percent: u32, phase: Phase) -> Command {
        command(Setting::Brightness(Level::Percent(percent)), phase)
    }

    fn volume(value: u32, phase: Phase) -> Command {
        command(Setting::Volume(value), phase)
    }

    fn opened(now: Instant) -> ControlCentre {
        let mut centre = ControlCentre::default();
        centre.screen(1, SCREEN, now);
        centre
    }

    fn applied(acts: Result<Vec<Act>, &'static str>) -> Vec<Act> {
        acts.unwrap()
    }

    #[test]
    fn reads_every_control_with_its_values() {
        let cases = [
            (json!({"control": "brightness", "value": 1, "phase": "drag"}), brightness(1, Phase::Drag)),
            (json!({"control": "brightness", "value": 100, "phase": "end"}), brightness(100, Phase::End)),
            (json!({"control": "volume", "value": 0, "phase": "drag"}), volume(0, Phase::Drag)),
            (json!({"control": "volume", "value": 100, "phase": "end"}), volume(100, Phase::End)),
            (json!({"control": "auto_brightness", "value": true}), command(Setting::AutoBrightness(true), Phase::Set)),
            (json!({"control": "auto_brightness", "value": false, "phase": "end"}), command(Setting::AutoBrightness(false), Phase::Set)),
            (json!({"control": "microphone_mute", "value": true}), command(Setting::MicrophoneMute(true), Phase::Set)),
            (json!({"control": "voice_mode", "value": "off"}), command(Setting::VoiceMode(Mode::Off), Phase::Set)),
            (json!({"control": "voice_mode", "value": "button"}), command(Setting::VoiceMode(Mode::Button), Phase::Set)),
            (json!({"control": "voice_mode", "value": "wake-word"}), command(Setting::RememberedWakeWordMode, Phase::Set)),
            (json!({"control": "display_off"}), command(Setting::Display(false), Phase::Set)),
            (json!({"control": "display_off", "value": null}), command(Setting::Display(false), Phase::Set)),
        ];
        for (message, expected) in cases {
            assert_eq!(parse(&message), Ok(expected), "{message}");
        }
    }

    #[test]
    fn drops_what_does_not_fit_and_never_clamps_it() {
        for message in [
            json!({"control": "brightness", "value": 0, "phase": "end"}),
            json!({"control": "brightness", "value": 101, "phase": "end"}),
            json!({"control": "brightness", "value": -5, "phase": "end"}),
            json!({"control": "brightness", "value": 50.5, "phase": "end"}),
            json!({"control": "brightness", "value": "50", "phase": "end"}),
            json!({"control": "brightness", "value": 50}),
            json!({"control": "brightness", "value": 50, "phase": "start"}),
            json!({"control": "volume", "value": 101, "phase": "end"}),
            json!({"control": "volume", "phase": "end"}),
            json!({"control": "auto_brightness", "value": "on"}),
            json!({"control": "auto_brightness", "value": 1}),
            json!({"control": "auto_brightness", "value": true, "phase": "drag"}),
            json!({"control": "microphone_mute"}),
            json!({"control": "voice_mode", "value": "wake_word"}),
            json!({"control": "voice_mode", "value": "panel-wake-word"}),
            json!({"control": "voice_mode", "value": 1}),
            json!({"control": "display_off", "value": true}),
            json!({"control": "display_off", "phase": "drag"}),
            json!({"control": "identify"}),
            json!({"control": 3}),
            json!({}),
        ] {
            assert!(parse(&message).is_err(), "{message}");
        }
    }

    #[test]
    fn accepts_set_only_from_the_control_centre_with_a_key_and_not_switched_off() {
        let now = Instant::now();
        let mut centre = ControlCentre::default();
        let mute = command(Setting::MicrophoneMute(true), Phase::Set);
        assert!(centre.set(1, mute, OPEN, now).is_err());
        centre.screen(1, "dashboard", now);
        assert!(centre.set(1, mute, OPEN, now).is_err());
        centre.screen(1, SCREEN, now);
        assert!(centre.set(2, mute, OPEN, now).is_err());
        assert!(centre.set(1, mute, Gate { provisioned: false, ..OPEN }, now).is_err());
        assert!(centre.set(1, mute, Gate { enabled: false, ..OPEN }, now).is_err());
        assert_eq!(applied(centre.set(1, mute, Gate { lit: false, ..OPEN }, now)), [Act::Apply(mute)]);
        let dark = Gate { lit: false, ..OPEN };
        assert!(centre.set(1, brightness(40, Phase::End), dark, now + Duration::from_secs(1)).is_err());
        assert!(centre.set(1, brightness(40, Phase::Drag), dark, now + Duration::from_secs(1)).is_err());
    }

    #[test]
    fn an_end_counts_for_one_second_after_the_screen_changed_and_a_drag_does_not() {
        let now = Instant::now();
        let mut centre = opened(now);
        centre.screen(1, "dashboard", now);
        let later = now + Duration::from_millis(999);
        assert!(centre.set(1, brightness(40, Phase::Drag), OPEN, later).is_err());
        assert!(centre.set(1, command(Setting::AutoBrightness(true), Phase::Set), OPEN, later).is_err());
        assert_eq!(applied(centre.set(1, brightness(40, Phase::End), OPEN, later)), [Act::Apply(brightness(40, Phase::End))]);
        assert!(centre.set(1, volume(40, Phase::End), OPEN, now + END_GRACE).is_err());
        centre.screen(1, "dashboard", now + END_GRACE);
        assert!(centre.set(1, volume(40, Phase::End), OPEN, now + END_GRACE).is_err());
    }

    #[test]
    fn a_screen_change_or_a_disconnect_ends_the_drags_of_that_client() {
        let now = Instant::now();
        let mut centre = opened(now);
        centre.set(1, brightness(40, Phase::Drag), OPEN, now).unwrap();
        centre.set(1, volume(40, Phase::Drag), OPEN, now).unwrap();
        assert!(centre.screen(1, SCREEN, now).is_empty());
        assert!(centre.left(2, now).is_empty());
        assert_eq!(centre.screen(1, "dashboard", now), [Act::StoreVoice, Act::EndBrightnessDrag]);
        assert!(centre.screen(1, "info", now).is_empty());
        let mut centre = opened(now);
        centre.set(1, volume(40, Phase::Drag), OPEN, now).unwrap();
        assert_eq!(centre.left(1, now), [Act::StoreVoice]);
        assert!(centre.set(1, volume(40, Phase::End), OPEN, now).is_err());
    }

    #[test]
    fn a_volume_drag_is_stored_one_second_after_its_last_command() {
        let now = Instant::now();
        let mut centre = opened(now);
        centre.set(1, volume(40, Phase::Drag), OPEN, now).unwrap();
        let next = now + Duration::from_millis(500);
        centre.set(1, volume(50, Phase::Drag), OPEN, next).unwrap();
        assert_eq!(centre.deadline(), Some(next + VOLUME_DRAG_TIMEOUT));
        assert!(centre.due(next + Duration::from_millis(999), || OPEN).0.is_empty());
        assert_eq!(centre.due(next + VOLUME_DRAG_TIMEOUT, || OPEN).0, [Act::StoreVoice]);
        assert!(centre.due(next + VOLUME_DRAG_TIMEOUT * 2, || OPEN).0.is_empty());
        assert_eq!(centre.deadline(), None);
        centre.set(1, volume(60, Phase::Drag), OPEN, next + VOLUME_DRAG_TIMEOUT * 2).unwrap();
        centre.set(1, volume(60, Phase::End), OPEN, next + VOLUME_DRAG_TIMEOUT * 3).unwrap();
        assert_eq!(centre.deadline(), None);
    }

    #[test]
    fn applies_each_control_at_its_rate_and_keeps_only_the_newest_pending_drag() {
        let now = Instant::now();
        let mut centre = opened(now);
        let gap = Duration::from_millis(125);
        assert_eq!(centre.set(1, volume(10, Phase::Drag), OPEN, now).unwrap().len(), 1);
        for value in 11..20 {
            assert!(centre.set(1, volume(value, Phase::Drag), OPEN, now + Duration::from_millis(10)).unwrap().is_empty());
        }
        assert_eq!(applied(centre.set(1, brightness(30, Phase::Drag), OPEN, now)), [Act::Apply(brightness(30, Phase::Drag))]);
        assert!(centre.set(1, brightness(31, Phase::Drag), OPEN, now + Duration::from_millis(20)).unwrap().is_empty());
        assert_eq!(centre.deadline(), Some(now + Duration::from_micros(33_333)));
        assert_eq!(centre.due(now + Duration::from_millis(34), || OPEN).0, [Act::Apply(brightness(31, Phase::Drag))]);
        assert!(centre.due(now + gap - Duration::from_millis(1), || OPEN).0.is_empty());
        assert_eq!(centre.due(now + gap, || OPEN).0, [Act::Apply(volume(19, Phase::Drag))]);
        assert!(centre.due(now + gap * 2, || OPEN).0.is_empty());
    }

    #[test]
    fn never_drops_an_end() {
        let now = Instant::now();
        let mut centre = opened(now);
        let gap = Duration::from_millis(125);
        centre.set(1, volume(10, Phase::Drag), OPEN, now).unwrap();
        centre.set(1, volume(20, Phase::End), OPEN, now).unwrap();
        centre.set(1, volume(30, Phase::Drag), OPEN, now).unwrap();
        centre.set(1, volume(40, Phase::Drag), OPEN, now).unwrap();
        assert_eq!(centre.due(now + gap, || OPEN).0, [Act::Apply(volume(20, Phase::End))]);
        assert_eq!(centre.due(now + gap * 2, || OPEN).0, [Act::Apply(volume(40, Phase::Drag))]);
        centre.set(1, volume(50, Phase::Drag), OPEN, now + gap * 2).unwrap();
        centre.set(1, volume(60, Phase::End), OPEN, now + gap * 2).unwrap();
        assert_eq!(centre.due(now + gap * 3, || OPEN).0, [Act::Apply(volume(60, Phase::End))]);
        centre.screen(1, "dashboard", now + gap * 3);
        centre.set(1, volume(70, Phase::Drag), OPEN, now + gap * 3).unwrap_err();
    }

    #[test]
    fn a_closed_screen_drops_the_pending_drags_but_keeps_the_pending_end() {
        let now = Instant::now();
        let mut centre = opened(now);
        centre.set(1, volume(10, Phase::Drag), OPEN, now).unwrap();
        centre.set(1, volume(20, Phase::Drag), OPEN, now).unwrap();
        assert_eq!(centre.screen(1, "dashboard", now), [Act::StoreVoice]);
        assert!(centre.due(now + Duration::from_secs(1), || OPEN).0.is_empty());
        let mut centre = opened(now);
        centre.set(1, volume(10, Phase::Drag), OPEN, now).unwrap();
        centre.set(1, volume(20, Phase::End), OPEN, now).unwrap();
        centre.left(1, now);
        assert_eq!(centre.due(now + Duration::from_millis(125), || OPEN).0, [Act::Apply(volume(20, Phase::End))]);
        let mut centre = opened(now);
        centre.set(1, volume(10, Phase::Drag), OPEN, now).unwrap();
        centre.set(1, volume(20, Phase::End), OPEN, now).unwrap();
        centre.left(1, now);
        assert_eq!(centre.due(now + END_GRACE, || OPEN), (vec![], vec!["the control centre is not shown"]));
    }

    #[test]
    fn closing_keeps_accepted_toggles_but_admits_no_new_ones() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let on = command(Setting::AutoBrightness(true), Phase::Set);
        let off = command(Setting::AutoBrightness(false), Phase::Set);
        let wake = command(Setting::RememberedWakeWordMode, Phase::Set);
        let stop = command(Setting::VoiceMode(Mode::Off), Phase::Set);
        let unmute = command(Setting::MicrophoneMute(false), Phase::Set);
        for screen in ["dashboard", "offline"] {
            let mut centre = opened(start);
            for first in [on, wake] {
                assert_eq!(applied(centre.set(1, first, OPEN, start)), [Act::Apply(first)]);
            }
            for next in [off, stop, unmute] {
                assert!(applied(centre.set(1, next, OPEN, at(100))).is_empty());
            }
            centre.screen(1, screen, at(350));
            for late in [on, wake, unmute] {
                assert_eq!(centre.set(1, late, OPEN, at(351)), Err("the control centre is not shown"));
            }
            assert_eq!(centre.due(at(499), || OPEN), (vec![], vec![]));
            assert_eq!(centre.due(at(500), || OPEN), (vec![Act::Apply(off), Act::Apply(stop)], vec![]));
            assert_eq!(centre.due(at(1000), || OPEN), (vec![Act::Apply(unmute)], vec![]));
            assert_eq!(centre.deadline(), None);
        }
    }

    #[test]
    fn an_interruption_after_close_cancels_the_waiting_unmute_even_if_the_sheet_reopens() {
        let now = Instant::now();
        let mode = command(Setting::VoiceMode(Mode::Off), Phase::Set);
        let unmute = command(Setting::MicrophoneMute(false), Phase::Set);
        for reason in ["voice", "disconnect", "outside", "mute"] {
            let mut centre = opened(now);
            centre.set(1, mode, OPEN, now).unwrap();
            centre.set(1, unmute, OPEN, now).unwrap();
            centre.screen(1, "dashboard", now);
            match reason {
                "disconnect" => {
                    centre.left(1, now);
                    centre.screen(2, SCREEN, now);
                }
                "outside" => centre.outside_voice_choices(1),
                "mute" => {
                    centre.screen(2, SCREEN, now);
                    let mute = command(Setting::MicrophoneMute(true), Phase::Set);
                    assert_eq!(applied(centre.set(2, mute, OPEN, now)), [Act::Apply(mute)]);
                }
                _ => {
                    centre.screen(1, "voice", now);
                    centre.screen(1, SCREEN, now);
                }
            }
            assert!(centre.due(now + Duration::from_secs(1), || OPEN).0.is_empty(), "{reason}");
            assert_eq!(centre.deadline(), None);
        }
    }

    #[test]
    fn a_client_that_leaves_loses_its_queued_toggles() {
        let now = Instant::now();
        let mut centre = opened(now);
        centre.screen(2, SCREEN, now);
        let auto = |on| command(Setting::AutoBrightness(on), Phase::Set);
        let mode = |mode| command(Setting::VoiceMode(mode), Phase::Set);
        centre.set(2, auto(true), OPEN, now).unwrap();
        centre.set(1, auto(false), OPEN, now).unwrap();
        centre.set(2, mode(Mode::Button), OPEN, now).unwrap();
        centre.set(1, mode(Mode::Off), OPEN, now).unwrap();
        assert!(centre.left(1, now).is_empty());
        assert_eq!(centre.due(now + Duration::from_secs(1), || OPEN), (vec![], vec![]));
        assert_eq!(centre.deadline(), None);
    }

    #[test]
    fn a_queued_command_is_checked_again_when_it_is_due() {
        let now = Instant::now();
        let later = now + Duration::from_millis(500);
        let auto = |on| command(Setting::AutoBrightness(on), Phase::Set);
        for (gate, reason) in [
            (Gate { enabled: false, ..OPEN }, "the control centre is switched off"),
            (Gate { provisioned: false, ..OPEN }, "no API key is provisioned"),
        ] {
            let mut centre = opened(now);
            centre.set(1, auto(true), OPEN, now).unwrap();
            centre.set(1, auto(false), OPEN, now).unwrap();
            centre.screen(1, "offline", now);
            assert_eq!(centre.due(later, || gate), (vec![], vec![reason]));
            assert_eq!(centre.deadline(), None);
        }
        let mut centre = opened(now);
        centre.set(1, brightness(30, Phase::Drag), OPEN, now).unwrap();
        centre.set(1, brightness(40, Phase::End), OPEN, now).unwrap();
        assert_eq!(centre.due(later, || Gate { lit: false, ..OPEN }), (vec![], vec!["the display is off"]));
    }

    #[test]
    fn toggles_go_at_most_twice_a_second_and_the_last_value_wins() {
        let now = Instant::now();
        let mut centre = opened(now);
        let on = command(Setting::AutoBrightness(true), Phase::Set);
        let off = command(Setting::AutoBrightness(false), Phase::Set);
        assert_eq!(applied(centre.set(1, on, OPEN, now)), [Act::Apply(on)]);
        assert!(centre.set(1, off, OPEN, now).unwrap().is_empty());
        assert!(centre.set(1, on, OPEN, now).unwrap().is_empty());
        assert!(centre.due(now + Duration::from_millis(499), || OPEN).0.is_empty());
        assert_eq!(centre.due(now + Duration::from_millis(500), || OPEN).0, [Act::Apply(on)]);
        assert!(centre.due(now + Duration::from_secs(2), || OPEN).0.is_empty());
        let mode = command(Setting::VoiceMode(Mode::Off), Phase::Set);
        assert_eq!(applied(centre.set(1, mode, OPEN, now)), [Act::Apply(mode)]);
    }

    #[test]
    fn a_mute_is_applied_at_once_and_drops_a_queued_unmute() {
        let now = Instant::now();
        let mut centre = opened(now);
        let on = command(Setting::MicrophoneMute(true), Phase::Set);
        let off = command(Setting::MicrophoneMute(false), Phase::Set);
        assert_eq!(applied(centre.set(1, on, OPEN, now)), [Act::Apply(on)]);
        assert!(centre.set(1, off, OPEN, now).unwrap().is_empty());
        let soon = now + Duration::from_millis(10);
        assert_eq!(applied(centre.set(1, on, OPEN, soon)), [Act::Apply(on)]);
        assert_eq!(centre.deadline(), None);
        assert!(centre.set(1, off, OPEN, soon).unwrap().is_empty());
        assert!(centre.due(now + Duration::from_millis(500), || OPEN).0.is_empty());
        assert_eq!(centre.due(soon + Duration::from_millis(500), || OPEN).0, [Act::Apply(off)]);
    }

    fn run_on(voice: &Voice, acts: Vec<Act>) {
        for act in acts {
            if let Act::Apply(command) = act {
                act_on_voice(voice, command.setting, voice.outside_choices());
            }
            assert_ne!(voice.active_mode(), Mode::WakeWord);
        }
    }

    #[test]
    fn the_voice_mode_and_the_mute_share_one_queue_in_arrival_order() {
        let now = Instant::now();
        let at = |millis| now + Duration::from_millis(millis);
        let mut centre = opened(now);
        let voice = Voice::unmuted();
        voice.choose_mute(true);
        let mode = |mode| command(Setting::VoiceMode(mode), Phase::Set);
        let unmute = command(Setting::MicrophoneMute(false), Phase::Set);
        run_on(&voice, applied(centre.set(1, mode(Mode::WakeWord), OPEN, at(0))));
        run_on(&voice, applied(centre.set(1, mode(Mode::Off), OPEN, at(200))));
        run_on(&voice, applied(centre.set(1, unmute, OPEN, at(300))));
        assert!(voice.muted());
        assert_eq!(centre.deadline(), Some(at(500)));
        let (acts, _) = centre.due(at(500), || OPEN);
        assert_eq!(acts, [Act::Apply(mode(Mode::Off))]);
        run_on(&voice, acts);
        assert!(centre.due(at(999), || OPEN).0.is_empty());
        let (acts, _) = centre.due(at(1000), || OPEN);
        assert_eq!(acts, [Act::Apply(unmute)]);
        run_on(&voice, acts);
        assert!(!voice.muted());
        assert_eq!(voice.mode(), Mode::Off);
    }

    #[test]
    fn a_mute_drops_only_the_queued_unmute_and_keeps_the_queued_mode() {
        let now = Instant::now();
        let at = |millis| now + Duration::from_millis(millis);
        let mut centre = opened(now);
        let off = command(Setting::VoiceMode(Mode::Off), Phase::Set);
        let button = command(Setting::VoiceMode(Mode::Button), Phase::Set);
        let mute = command(Setting::MicrophoneMute(true), Phase::Set);
        let unmute = command(Setting::MicrophoneMute(false), Phase::Set);
        assert_eq!(applied(centre.set(1, off, OPEN, at(0))), [Act::Apply(off)]);
        assert!(applied(centre.set(1, unmute, OPEN, at(100))).is_empty());
        assert!(applied(centre.set(1, button, OPEN, at(200))).is_empty());
        assert_eq!(applied(centre.set(1, mute, OPEN, at(300))), [Act::Apply(mute)]);
        assert!(centre.due(at(799), || OPEN).0.is_empty());
        assert_eq!(centre.due(at(800), || OPEN).0, [Act::Apply(button)]);
        assert_eq!(centre.deadline(), None);
    }

    #[test]
    fn waiting_voice_commands_keep_the_newest_of_a_run_and_collapse_when_full() {
        let now = Instant::now();
        let mut centre = opened(now);
        let mode = |mode| command(Setting::VoiceMode(mode), Phase::Set);
        let mute = |muted| command(Setting::MicrophoneMute(muted), Phase::Set);
        assert_eq!(applied(centre.set(1, mode(Mode::Off), OPEN, now)), [Act::Apply(mode(Mode::Off))]);
        assert!(applied(centre.set(1, mode(Mode::Button), OPEN, now)).is_empty());
        assert!(applied(centre.set(1, mode(Mode::WakeWord), OPEN, now)).is_empty());
        for index in 1..MOST_WAITING_VOICE_COMMANDS {
            let next = if index % 2 == 1 { mute(false) } else { mode(Mode::Off) };
            assert!(applied(centre.set(1, next, OPEN, now)).is_empty());
        }
        assert!(applied(centre.set(1, mode(Mode::Button), OPEN, now)).is_empty());
        let at = |millis| now + Duration::from_millis(millis);
        assert_eq!(centre.due(at(500), || OPEN).0, [Act::Apply(mode(Mode::Off))]);
        assert_eq!(centre.due(at(1000), || OPEN).0, [Act::Apply(mute(false))]);
        assert_eq!(centre.due(at(1500), || OPEN).0, [Act::Apply(mode(Mode::Button))]);
        assert_eq!(centre.deadline(), None);
    }

    #[test]
    fn a_newer_outside_auto_choice_cancels_the_queue_before_or_after_close() {
        let now = Instant::now();
        let on = command(Setting::AutoBrightness(true), Phase::Set);
        let off = command(Setting::AutoBrightness(false), Phase::Set);
        for close in [None, Some("dashboard"), Some("offline")] {
            let mut centre = opened(now);
            centre.outside_auto_choices(4);
            assert_eq!(applied(centre.set(1, on, OPEN, now)), [Act::Apply(on)]);
            assert!(applied(centre.set(1, off, OPEN, now)).is_empty());
            centre.outside_auto_choices(4);
            assert!(centre.deadline().is_some());
            if let Some(screen) = close {
                centre.screen(1, screen, now);
            }
            centre.outside_auto_choices(5);
            assert_eq!(centre.deadline(), None);
            assert_eq!(centre.due(now + Duration::from_secs(1), || OPEN), (vec![], vec![]));
        }
    }

    #[test]
    fn a_voice_choice_from_outside_clears_the_waiting_panel_voice_commands() {
        let now = Instant::now();
        let at = |millis| now + Duration::from_millis(millis);
        let mode = |mode| command(Setting::VoiceMode(mode), Phase::Set);
        let unmute = command(Setting::MicrophoneMute(false), Phase::Set);

        let voice = Voice::unmuted();
        let mut centre = opened(now);
        centre.outside_voice_choices(voice.outside_choices());
        run_on(&voice, applied(centre.set(1, mode(Mode::Button), OPEN, at(0))));
        assert!(applied(centre.set(1, mode(Mode::Off), OPEN, at(100))).is_empty());
        assert!(applied(centre.set(1, unmute, OPEN, at(200))).is_empty());
        voice.set_muted(true);
        centre.outside_voice_choices(voice.outside_choices());
        assert_eq!(centre.deadline(), None);
        run_on(&voice, centre.due(at(500), || OPEN).0);
        run_on(&voice, centre.due(at(1000), || OPEN).0);
        assert!(voice.muted());

        let voice = Voice::unmuted();
        let mut centre = opened(now);
        centre.outside_voice_choices(voice.outside_choices());
        run_on(&voice, applied(centre.set(1, mode(Mode::Button), OPEN, at(0))));
        assert!(applied(centre.set(1, mode(Mode::WakeWord), OPEN, at(100))).is_empty());
        voice.set_mode(Mode::Off);
        centre.outside_voice_choices(voice.outside_choices());
        run_on(&voice, centre.due(at(500), || OPEN).0);
        assert_eq!(voice.mode(), Mode::Off);
    }

    #[test]
    fn a_panel_command_checked_before_an_outside_choice_is_not_applied_after_it() {
        let voice = Voice::unmuted();
        voice.choose_mode(Mode::WakeWord);
        voice.choose_mute(true);
        let seen = voice.outside_choices();
        voice.set_mode(Mode::Off);
        assert_eq!(act_on_voice(&voice, Setting::RememberedWakeWordMode, seen), None);
        voice.set_muted(true);
        assert_eq!(act_on_voice(&voice, Setting::MicrophoneMute(false), seen), None);
        assert!(voice.muted());
        assert_eq!(voice.mode(), Mode::Off);
        assert_eq!(act_on_voice(&voice, Setting::MicrophoneMute(false), voice.outside_choices()), Some(Act::StoreMute));
    }

    #[test]
    fn an_outside_choice_during_a_panel_apply_waits_and_comes_after_it() {
        let voice = Voice::unmuted();
        voice.choose_mute(true);
        let seen = voice.outside_choices();
        let (started, starting) = mpsc::channel();
        let outside = voice
            .choose_unless_overtaken(seen, |voice| {
                let other = voice.clone();
                let outside = thread::spawn(move || {
                    started.send(()).unwrap();
                    other.set_muted(true);
                });
                starting.recv().unwrap();
                thread::sleep(Duration::from_millis(50));
                assert_eq!(choose_voice(voice, Setting::MicrophoneMute(false)), Some(Act::StoreMute));
                assert!(!voice.muted());
                outside
            })
            .unwrap();
        outside.join().unwrap();
        assert!(voice.muted());
    }

    #[test]
    fn an_unmute_sent_after_a_mute_is_still_applied() {
        let now = Instant::now();
        let at = |millis| now + Duration::from_millis(millis);
        let mute = command(Setting::MicrophoneMute(true), Phase::Set);
        let unmute = command(Setting::MicrophoneMute(false), Phase::Set);
        let voice = Voice::unmuted();
        let mut centre = opened(now);
        run_on(&voice, applied(centre.set(1, mute, OPEN, at(0))));
        assert!(voice.muted());
        assert!(applied(centre.set(1, unmute, OPEN, at(100))).is_empty());
        let (acts, _) = centre.due(at(500), || OPEN);
        assert_eq!(acts, [Act::Apply(unmute)]);
        run_on(&voice, acts);
        assert!(!voice.muted());
    }

    #[test]
    fn the_slow_worker_applies_only_the_newest_volume_drag_of_a_batch() {
        let drag = |value| Act::Apply(volume(value, Phase::Drag));
        let end = Act::Apply(volume(20, Phase::End));
        let auto = Act::Apply(command(Setting::AutoBrightness(true), Phase::Set));
        assert_eq!(merged(vec![drag(10), auto, drag(20), Act::StoreMute, drag(30)]), [auto, Act::StoreMute, drag(30)]);
        assert_eq!(merged(vec![drag(10), end, Act::StoreVoice]), [end, Act::StoreVoice]);
        assert_eq!(merged(vec![end, drag(30)]), [end, drag(30)]);
        assert!(merged(Vec::new()).is_empty());
    }

    #[test]
    fn the_slow_worker_stores_each_kind_once_a_batch() {
        let end = Act::Apply(volume(20, Phase::End));
        let batch = vec![Act::StoreMute, Act::StoreVoice, Act::StoreMute, end, Act::StoreBrightness, Act::StoreVoice, Act::StoreMute];
        assert_eq!(merged(batch), [end, Act::StoreBrightness, Act::StoreVoice, Act::StoreMute]);
    }

    #[test]
    fn every_batch_retries_an_unsaved_write_once() {
        let end = Act::Apply(volume(20, Phase::End));
        let mut batch = vec![Act::StoreVoice, end];
        batch.extend(retries(true, true));
        assert_eq!(merged(batch), [end, Act::StoreVoice, Act::StoreBrightness]);
        assert_eq!(retries(false, false).count(), 0);
    }

    #[test]
    fn an_unmute_never_overtakes_a_voice_mode_waiting_for_its_write() {
        let voice = Voice::unmuted();
        voice.choose_mode(Mode::WakeWord);
        voice.choose_mute(true);
        let mut waiting = Vec::new();
        waiting.extend(act_on_voice(&voice, Setting::VoiceMode(Mode::Off), 0));
        assert_eq!(voice.active_mode(), Mode::Off);
        waiting.extend(act_on_voice(&voice, Setting::MicrophoneMute(false), 0));
        assert!(!voice.muted());
        assert_eq!(voice.active_mode(), Mode::Off);
        assert_eq!(waiting, [Act::StoreVoice, Act::StoreMute]);
    }

    #[test]
    fn each_reason_for_a_drop_is_logged_once_a_minute() {
        let now = Instant::now();
        let mut throttle = Throttle::default();
        assert!(throttle.due("the display is off", now));
        assert!(throttle.due("a value is out of range", now));
        assert!(!throttle.due("the display is off", now + Duration::from_secs(59)));
        assert!(throttle.due("the display is off", now + LOG_EVERY));
    }

    #[test]
    fn two_clients_share_the_limits_and_each_owns_its_drag() {
        let now = Instant::now();
        let mut centre = opened(now);
        centre.screen(2, SCREEN, now);
        centre.set(1, volume(10, Phase::Drag), OPEN, now).unwrap();
        assert!(centre.set(2, volume(90, Phase::Drag), OPEN, now).unwrap().is_empty());
        assert_eq!(centre.left(1, now), [Act::StoreVoice]);
        assert_eq!(centre.due(now + Duration::from_millis(125), || OPEN).0, [Act::Apply(volume(90, Phase::Drag))]);
        assert_eq!(centre.screen(2, "dashboard", now), [Act::StoreVoice]);
    }
}
