use std::collections::{HashMap, VecDeque};
use std::fs;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::brightness::{Level, Phase};
use crate::device::Device;
use crate::esphome::KeyStore;
use crate::settings::{self, Setting};
use crate::voice::{Mode, MAXIMUM_VOLUME};

pub const SCREEN: &str = "control-centre";
const SWITCH_FILE: &str = "/data/wallview/control-centre";
const END_GRACE: Duration = Duration::from_secs(1);
const VOLUME_DRAG_TIMEOUT: Duration = Duration::from_secs(1);
const LOG_EVERY: Duration = Duration::from_secs(60);
const IDLE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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

    fn slider(self) -> bool {
        matches!(self, Control::Brightness | Control::Volume)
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
    StoreVolume,
    EndBrightnessDrag,
}

#[derive(Clone, Copy, Default)]
struct Screen {
    open: bool,
    closed_at: Option<Instant>,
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
        if command.phase != Phase::Drag {
            self.queue.clear();
        } else if self.queue.back().is_some_and(|(_, queued)| queued.phase == Phase::Drag) {
            self.queue.pop_back();
        }
        self.queue.push_back((client, command));
    }
}

#[derive(Default)]
pub struct ControlCentre {
    screens: HashMap<u64, Screen>,
    slots: HashMap<Control, Slot>,
    volume_drag: Option<(u64, Instant)>,
    brightness_drag: Option<u64>,
}

impl ControlCentre {
    pub fn screen(&mut self, client: u64, name: &str, now: Instant) -> Vec<Act> {
        let screen = self.screens.entry(client).or_default();
        let open = name == SCREEN;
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

    pub fn left(&mut self, client: u64) -> Vec<Act> {
        self.screens.remove(&client);
        self.end_drags_of(client)
    }

    fn end_drags_of(&mut self, client: u64) -> Vec<Act> {
        for slot in self.slots.values_mut() {
            slot.queue.retain(|(owner, command)| *owner != client || command.phase != Phase::Drag);
        }
        let mut acts = Vec::new();
        if self.volume_drag.is_some_and(|(owner, _)| owner == client) {
            self.volume_drag = None;
            acts.push(Act::StoreVolume);
        }
        if self.brightness_drag == Some(client) {
            self.brightness_drag = None;
            acts.push(Act::EndBrightnessDrag);
        }
        acts
    }

    fn accepts(&self, client: u64, command: &Command, now: Instant) -> bool {
        let screen = self.screens.get(&client).copied().unwrap_or_default();
        let ending = command.phase == Phase::End && screen.closed_at.is_some_and(|closed_at| now.duration_since(closed_at) < END_GRACE);
        screen.open || ending
    }

    pub fn set(&mut self, client: u64, command: Command, gate: Gate, now: Instant) -> Result<Vec<Act>, &'static str> {
        if !self.accepts(client, &command, now) {
            return Err("the control centre is not shown");
        }
        if !gate.provisioned {
            return Err("no API key is provisioned");
        }
        if !gate.enabled {
            return Err("the control centre is switched off");
        }
        let control = Control::of(command.setting);
        if control == Control::Brightness && !gate.lit {
            return Err("the display is off");
        }
        let slot = self.slots.entry(control).or_default();
        if slot.queue.is_empty() && slot.ready(control, now) {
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

    pub fn due(&mut self, now: Instant) -> Vec<Act> {
        let mut acts = Vec::new();
        let mut ready = Vec::new();
        for (control, slot) in &mut self.slots {
            if slot.ready(*control, now) {
                if let Some(queued) = slot.queue.pop_front() {
                    slot.applied_at = Some(now);
                    ready.push(queued);
                }
            }
        }
        for (client, command) in ready {
            acts.extend(self.applied(client, command, now));
        }
        if self.volume_drag.is_some_and(|(_, at)| now.duration_since(at) >= VOLUME_DRAG_TIMEOUT) {
            self.volume_drag = None;
            acts.push(Act::StoreVolume);
        }
        acts
    }

    pub fn deadline(&self) -> Option<Instant> {
        let queued = self.slots.iter().filter(|(_, slot)| !slot.queue.is_empty()).filter_map(|(control, slot)| slot.ready_at(*control));
        let volume = self.volume_drag.map(|(_, at)| at + VOLUME_DRAG_TIMEOUT);
        queued.chain(volume).min()
    }
}

pub enum Event {
    Message(u64, Value),
    Left(u64),
}

struct Throttle {
    logged_at: Option<Instant>,
}

impl Throttle {
    fn log(&mut self, reason: &str, now: Instant) {
        if self.logged_at.is_none_or(|logged_at| now.duration_since(logged_at) >= LOG_EVERY) {
            self.logged_at = Some(now);
            crate::log_notice!("ui: a set command was dropped: {reason}");
        }
    }
}

fn enabled() -> bool {
    fs::read_to_string(SWITCH_FILE).map_or(true, |text| text.trim() != "off")
}

fn act(device: &Device, act: Act) {
    match act {
        Act::Apply(Command { setting: Setting::Brightness(_), .. }) if !device.backlight_on() => {}
        Act::Apply(command) => settings::apply(device, command.setting, command.phase),
        Act::StoreVolume => device.voice.store_volume(),
        Act::EndBrightnessDrag => device.brightness_control.end_drag(),
    }
}

pub fn run(device: Device, keys: KeyStore, events: Receiver<Event>) {
    let mut centre = ControlCentre::default();
    let mut throttle = Throttle { logged_at: None };
    loop {
        let timeout = centre.deadline().map_or(IDLE, |deadline| deadline.saturating_duration_since(Instant::now()));
        let event = match events.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let now = Instant::now();
        let acts = match event {
            None => Vec::new(),
            Some(Event::Left(client)) => centre.left(client),
            Some(Event::Message(client, message)) => match message.get("type").and_then(Value::as_str) {
                Some("screen") => centre.screen(client, message.get("name").and_then(Value::as_str).unwrap_or_default(), now),
                Some("set") => {
                    let gate = || Gate { provisioned: keys.current().is_some(), enabled: enabled(), lit: device.backlight_on() };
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
        for planned in acts.into_iter().chain(centre.due(Instant::now())) {
            act(&device, planned);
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
        assert!(centre.left(2).is_empty());
        assert_eq!(centre.screen(1, "dashboard", now), [Act::StoreVolume, Act::EndBrightnessDrag]);
        assert!(centre.screen(1, "info", now).is_empty());
        let mut centre = opened(now);
        centre.set(1, volume(40, Phase::Drag), OPEN, now).unwrap();
        assert_eq!(centre.left(1), [Act::StoreVolume]);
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
        assert!(centre.due(next + Duration::from_millis(999)).is_empty());
        assert_eq!(centre.due(next + VOLUME_DRAG_TIMEOUT), [Act::StoreVolume]);
        assert!(centre.due(next + VOLUME_DRAG_TIMEOUT * 2).is_empty());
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
        assert_eq!(centre.due(now + Duration::from_millis(34)), [Act::Apply(brightness(31, Phase::Drag))]);
        assert!(centre.due(now + gap - Duration::from_millis(1)).is_empty());
        assert_eq!(centre.due(now + gap), [Act::Apply(volume(19, Phase::Drag))]);
        assert!(centre.due(now + gap * 2).is_empty());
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
        assert_eq!(centre.due(now + gap), [Act::Apply(volume(20, Phase::End))]);
        assert_eq!(centre.due(now + gap * 2), [Act::Apply(volume(40, Phase::Drag))]);
        centre.set(1, volume(50, Phase::Drag), OPEN, now + gap * 2).unwrap();
        centre.set(1, volume(60, Phase::End), OPEN, now + gap * 2).unwrap();
        assert_eq!(centre.due(now + gap * 3), [Act::Apply(volume(60, Phase::End))]);
        centre.screen(1, "dashboard", now + gap * 3);
        centre.set(1, volume(70, Phase::Drag), OPEN, now + gap * 3).unwrap_err();
    }

    #[test]
    fn a_closed_screen_drops_the_pending_drags_but_keeps_the_pending_end() {
        let now = Instant::now();
        let mut centre = opened(now);
        centre.set(1, volume(10, Phase::Drag), OPEN, now).unwrap();
        centre.set(1, volume(20, Phase::Drag), OPEN, now).unwrap();
        assert_eq!(centre.screen(1, "dashboard", now), [Act::StoreVolume]);
        assert!(centre.due(now + Duration::from_secs(1)).is_empty());
        let mut centre = opened(now);
        centre.set(1, volume(10, Phase::Drag), OPEN, now).unwrap();
        centre.set(1, volume(20, Phase::End), OPEN, now).unwrap();
        centre.left(1);
        assert_eq!(centre.due(now + Duration::from_secs(1)), [Act::Apply(volume(20, Phase::End))]);
    }

    #[test]
    fn toggles_go_at_most_twice_a_second_and_the_last_value_wins() {
        let now = Instant::now();
        let mut centre = opened(now);
        let on = command(Setting::MicrophoneMute(true), Phase::Set);
        let off = command(Setting::MicrophoneMute(false), Phase::Set);
        assert_eq!(applied(centre.set(1, on, OPEN, now)), [Act::Apply(on)]);
        assert!(centre.set(1, off, OPEN, now).unwrap().is_empty());
        assert!(centre.set(1, on, OPEN, now).unwrap().is_empty());
        assert!(centre.due(now + Duration::from_millis(499)).is_empty());
        assert_eq!(centre.due(now + Duration::from_millis(500)), [Act::Apply(on)]);
        assert!(centre.due(now + Duration::from_secs(2)).is_empty());
        let auto = command(Setting::AutoBrightness(true), Phase::Set);
        assert_eq!(applied(centre.set(1, auto, OPEN, now)), [Act::Apply(auto)]);
    }

    #[test]
    fn two_clients_share_the_limits_and_each_owns_its_drag() {
        let now = Instant::now();
        let mut centre = opened(now);
        centre.screen(2, SCREEN, now);
        centre.set(1, volume(10, Phase::Drag), OPEN, now).unwrap();
        assert!(centre.set(2, volume(90, Phase::Drag), OPEN, now).unwrap().is_empty());
        assert_eq!(centre.left(1), [Act::StoreVolume]);
        assert_eq!(centre.due(now + Duration::from_millis(125)), [Act::Apply(volume(90, Phase::Drag))]);
        assert_eq!(centre.screen(2, "dashboard", now), [Act::StoreVolume]);
    }
}
