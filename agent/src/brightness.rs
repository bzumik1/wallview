use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::device::Device;
use crate::storage;

const SETTINGS_FILE: &str = "/data/wallview/brightness";
const TICK: Duration = Duration::from_millis(50);
const SAMPLE_TICKS: u32 = 10;
const IDLE: Duration = Duration::from_millis(500);
const SMOOTHING: f64 = 0.12;
const HYSTERESIS: f64 = 0.03;
const RAMP_STEP: f64 = 0.02;
const DRAG_TIMEOUT: Duration = Duration::from_secs(1);
pub const DARK_LUX: f64 = 1.0;
const BRIGHT_LUX: f64 = 300.0;
pub const DEFAULT_MINIMUM: u32 = 5;
pub const DEFAULT_MAXIMUM: u32 = 100;
const AUTO_EFFECT: &str = "Auto";
const ADJUSTED_EFFECT: &str = "Auto (adjusted)";
const MANUAL_EFFECT: &str = "Manual";
pub const EFFECTS: [&str; 3] = [AUTO_EFFECT, ADJUSTED_EFFECT, MANUAL_EFFECT];

pub fn effect_is_auto(effect: &str) -> bool {
    effect == AUTO_EFFECT || effect == ADJUSTED_EFFECT
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    pub auto: bool,
    pub minimum: u32,
    pub maximum: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { auto: false, minimum: DEFAULT_MINIMUM, maximum: DEFAULT_MAXIMUM }
    }
}

impl Settings {
    fn parse(text: &str) -> Settings {
        let mut settings = Settings::default();
        for line in text.lines() {
            let Some((name, value)) = line.split_once('=') else { continue };
            match (name.trim(), value.trim()) {
                ("auto", value) => settings.auto = value == "on",
                ("minimum", value) => settings.minimum = value.parse().unwrap_or(settings.minimum),
                ("maximum", value) => settings.maximum = value.parse().unwrap_or(settings.maximum),
                _ => {}
            }
        }
        settings.minimum = settings.minimum.clamp(1, 100);
        settings.maximum = settings.maximum.clamp(1, 100);
        settings
    }

    fn render(&self) -> String {
        let auto = if self.auto { "on" } else { "off" };
        format!("auto={auto}\nminimum={}\nmaximum={}\n", self.minimum, self.maximum)
    }
}

pub fn perceived_level(lux: f64) -> f64 {
    let lux = lux.max(DARK_LUX);
    ((lux.ln() - DARK_LUX.ln()) / (BRIGHT_LUX.ln() - DARK_LUX.ln())).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Curve {
    Linear,
    Perceptual,
}

impl Curve {
    pub fn from_scale(scale: Option<&str>) -> Curve {
        if scale == Some("non-linear") {
            Curve::Perceptual
        } else {
            Curve::Linear
        }
    }

    fn perceived(self, fraction: f64) -> f64 {
        let fraction = fraction.clamp(0.0, 1.0);
        match self {
            Curve::Linear => fraction.sqrt(),
            Curve::Perceptual => fraction,
        }
    }

    fn fraction(self, perceived: f64) -> f64 {
        let perceived = perceived.clamp(0.0, 1.0);
        match self {
            Curve::Linear => perceived * perceived,
            Curve::Perceptual => perceived,
        }
    }
}

fn perceived_limits(settings: &Settings, curve: Curve) -> (f64, f64) {
    let low = curve.perceived(settings.minimum.min(settings.maximum) as f64 / 100.0);
    let high = curve.perceived(settings.maximum.max(settings.minimum) as f64 / 100.0);
    (low, high)
}

pub fn perceived_brightness(level: f64, settings: &Settings, curve: Curve) -> f64 {
    let (low, high) = perceived_limits(settings, curve);
    low + (high - low) * level.clamp(0.0, 1.0)
}

pub fn duty(perceived: f64, max_brightness: u32, curve: Curve) -> u32 {
    let max_brightness = max_brightness.max(1);
    ((curve.fraction(perceived) * max_brightness as f64).round() as u32).clamp(1, max_brightness)
}

pub fn perceived_of_duty(duty: u32, max_brightness: u32, curve: Curve) -> f64 {
    curve.perceived(duty as f64 / max_brightness.max(1) as f64)
}

pub fn percent_of_duty(duty: u32, max_brightness: u32) -> u32 {
    ((duty as f64 * 100.0 / max_brightness.max(1) as f64).round() as u32).clamp(1, 100)
}

pub fn duty_of_percent(percent: u32, max_brightness: u32) -> u32 {
    let max_brightness = max_brightness.max(1);
    ((percent.clamp(1, 100) as f64 * max_brightness as f64 / 100.0).round() as u32).clamp(1, max_brightness)
}

pub fn step_toward(current: f64, target: f64) -> f64 {
    if (target - current).abs() <= RAMP_STEP {
        target
    } else if target > current {
        current + RAMP_STEP
    } else {
        current - RAMP_STEP
    }
}

pub fn next_duty(present: u32, goal: f64, max_brightness: u32, curve: Curve) -> u32 {
    let wanted = duty(goal, max_brightness, curve);
    if wanted == present {
        return present;
    }
    let stepped = duty(step_toward(perceived_of_duty(present, max_brightness, curve), goal), max_brightness, curve);
    if stepped != present {
        stepped
    } else if wanted > present {
        present + 1
    } else {
        present - 1
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Percent(u32),
    Duty(u32),
}

impl Level {
    fn duty(self, max_brightness: u32) -> u32 {
        match self {
            Level::Percent(percent) => duty_of_percent(percent, max_brightness),
            Level::Duty(duty) => duty.clamp(1, max_brightness.max(1)),
        }
    }
}

#[cfg_attr(not(test), expect(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Set,
    Drag,
    End,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Backlight {
    pub on: bool,
    pub duty: u32,
    pub max_brightness: u32,
    pub curve: Curve,
}

impl Backlight {
    fn perceived(&self, duty: u32) -> f64 {
        perceived_of_duty(duty, self.max_brightness, self.curve)
    }

    fn percent(&self, duty: u32) -> u32 {
        percent_of_duty(duty, self.max_brightness)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Drag {
    automatic: f64,
    commanded_at: Instant,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct State {
    settings: Settings,
    automatic: Option<f64>,
    measured: bool,
    adjustment: f64,
    drag: Option<Drag>,
}

impl State {
    fn set_auto(&mut self, auto: bool) {
        self.clear_adjustment();
        self.settings.auto = auto;
        if !auto {
            self.automatic = None;
            self.measured = false;
        }
    }

    fn set_minimum(&mut self, minimum: u32) {
        self.settings.minimum = minimum.clamp(1, 100);
        self.settings.maximum = self.settings.maximum.max(self.settings.minimum);
    }

    fn set_maximum(&mut self, maximum: u32) {
        self.settings.maximum = maximum.clamp(1, 100);
        self.settings.minimum = self.settings.minimum.min(self.settings.maximum);
    }

    fn adjusted(&self) -> bool {
        self.adjustment != 0.0
    }

    fn effect(&self) -> &'static str {
        match (self.settings.auto, self.adjusted()) {
            (false, _) => MANUAL_EFFECT,
            (true, false) => AUTO_EFFECT,
            (true, true) => ADJUSTED_EFFECT,
        }
    }

    fn clear_adjustment(&mut self) -> bool {
        let cleared = self.adjusted() || self.drag.is_some();
        self.adjustment = 0.0;
        self.drag = None;
        cleared
    }

    fn limited(&self, perceived: f64, curve: Curve) -> f64 {
        let (low, high) = perceived_limits(&self.settings, curve);
        perceived.clamp(low, high)
    }

    fn limited_duty(&self, perceived: f64, backlight: &Backlight) -> u32 {
        duty(self.limited(perceived, backlight.curve), backlight.max_brightness, backlight.curve)
    }

    fn request(&mut self, level: Level, phase: Phase, backlight: &Backlight, now: Instant) -> Option<u32> {
        if phase != Phase::Set && !backlight.on {
            return None;
        }
        let wanted = level.duty(backlight.max_brightness);
        if !self.settings.auto {
            let shown = level == Level::Percent(backlight.percent(backlight.duty));
            return (!shown).then_some(wanted);
        }
        self.end_silent_drag(now);
        let live = *self.automatic.get_or_insert(backlight.perceived(backlight.duty));
        let automatic = self.drag.filter(|_| phase != Phase::Set).map_or(live, |drag| drag.automatic);
        let at_plain = backlight.percent(wanted) == backlight.percent(self.limited_duty(automatic, backlight));
        if at_plain && phase == Phase::Set && !self.adjusted() && self.drag.is_none() {
            return None;
        }
        self.adjustment = if at_plain { 0.0 } else { backlight.perceived(wanted) - automatic };
        match phase {
            Phase::Set => {}
            Phase::Drag => self.drag = Some(Drag { automatic, commanded_at: now }),
            Phase::End => self.drag = None,
        }
        Some(self.limited_duty(automatic + self.adjustment, backlight))
    }

    fn end_silent_drag(&mut self, now: Instant) {
        self.drag = self.drag.filter(|drag| now.duration_since(drag.commanded_at) < DRAG_TIMEOUT);
    }

    fn follow(&mut self, wanted: f64, settings_changed: bool) {
        if !self.settings.auto {
            return;
        }
        match self.automatic {
            Some(estimate) if !self.measured => self.replace_estimate(estimate, wanted),
            Some(current) if !settings_changed && (wanted - current).abs() <= HYSTERESIS => return,
            _ => {}
        }
        self.automatic = Some(wanted);
        self.measured = true;
    }

    fn replace_estimate(&mut self, estimate: f64, measured: f64) {
        if self.adjusted() {
            self.adjustment += estimate - measured;
        }
        if let Some(drag) = &mut self.drag {
            drag.automatic = measured;
        }
    }

    fn ramp(&mut self, backlight: &Backlight, now: Instant) -> Option<u32> {
        self.end_silent_drag(now);
        if !self.settings.auto || self.drag.is_some() {
            return None;
        }
        let goal = self.limited(self.automatic? + self.adjustment, backlight.curve);
        let next = next_duty(backlight.duty, goal, backlight.max_brightness, backlight.curve);
        (next != backlight.duty).then_some(next)
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    store: Mutex<()>,
    changes: AtomicU64,
}

#[derive(Clone)]
pub struct Brightness {
    shared: Arc<Shared>,
}

impl Brightness {
    pub fn load() -> Self {
        let settings = fs::read_to_string(SETTINGS_FILE).map(|text| Settings::parse(&text)).unwrap_or_default();
        let state = State { settings, ..Default::default() };
        Brightness { shared: Arc::new(Shared { state: Mutex::new(state), ..Default::default() }) }
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings
    }

    pub fn effect(&self) -> &'static str {
        self.lock().effect()
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }

    fn changed(&self) {
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn persist(&self) {
        let _store = self.shared.store.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = store(&self.settings()) {
            crate::log_warning!("brightness: cannot store settings: {error}");
        }
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.lock();
        let before = state.settings;
        change(&mut state);
        let changed = state.settings != before;
        drop(state);
        if changed {
            self.persist();
        }
        self.changed();
    }

    pub fn set_auto(&self, auto: bool) {
        self.update(|state| state.set_auto(auto));
    }

    pub fn set_minimum(&self, minimum: u32) {
        self.update(|state| state.set_minimum(minimum));
    }

    pub fn set_maximum(&self, maximum: u32) {
        self.update(|state| state.set_maximum(maximum));
    }

    pub fn clear_adjustment(&self) {
        if self.lock().clear_adjustment() {
            self.changed();
        }
    }

    pub fn request(&self, device: &Device, level: Level, phase: Phase) {
        let mut state = self.lock();
        let Some(duty) = state.request(level, phase, &device.backlight(), Instant::now()) else {
            return;
        };
        device.write_brightness(duty);
        drop(state);
        self.changed();
    }
}

fn store(settings: &Settings) -> std::io::Result<()> {
    storage::write_durably(SETTINGS_FILE, settings.render().as_bytes())
}

pub fn run(device: Device) {
    let brightness = device.brightness_control.clone();
    let curve = device.backlight_curve();
    let mut smoothed: Option<f64> = None;
    let mut applied: Option<Settings> = None;
    let mut ticks = 0;
    let mut ramping = false;
    loop {
        let State { settings, measured, .. } = *brightness.lock();
        if !settings.auto {
            smoothed = None;
            applied = None;
            ramping = false;
            thread::sleep(IDLE);
            continue;
        }
        if ticks == 0 || !measured || applied != Some(settings) {
            if let Some(lux) = device.illuminance() {
                let level = perceived_level(lux);
                let next = smoothed.map_or(level, |previous| previous + SMOOTHING * (level - previous));
                smoothed = Some(next);
                brightness.lock().follow(perceived_brightness(next, &settings, curve), applied != Some(settings));
                applied = Some(settings);
            }
        }
        ticks = (ticks + 1) % SAMPLE_TICKS;
        let mut state = brightness.lock();
        let next = state.ramp(&device.backlight(), Instant::now());
        if let Some(duty) = next {
            device.write_brightness(duty);
        }
        let dragging = state.drag.is_some();
        drop(state);
        let moving = next.is_some();
        if ramping && !moving {
            brightness.changed();
        }
        ramping = moving;
        if moving || dragging {
            thread::sleep(TICK);
        } else {
            ticks = 0;
            thread::sleep(IDLE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_light_logarithmically_between_dark_and_bright() {
        assert_eq!(perceived_level(0.0), 0.0);
        assert_eq!(perceived_level(DARK_LUX), 0.0);
        assert_eq!(perceived_level(BRIGHT_LUX), 1.0);
        assert_eq!(perceived_level(10_000.0), 1.0);
        let middle = perceived_level((DARK_LUX * BRIGHT_LUX).sqrt());
        assert!((middle - 0.5).abs() < 1e-9);
    }

    #[test]
    fn keeps_auto_brightness_between_minimum_and_maximum_on_a_linear_backlight() {
        let settings = Settings { auto: true, minimum: 4, maximum: 64 };
        assert_eq!(duty(perceived_brightness(0.0, &settings, Curve::Linear), 255, Curve::Linear), 10);
        assert_eq!(duty(perceived_brightness(1.0, &settings, Curve::Linear), 255, Curve::Linear), 163);
        assert_eq!(duty(perceived_brightness(0.5, &settings, Curve::Linear), 255, Curve::Linear), 64);
    }

    #[test]
    fn does_not_correct_a_backlight_that_is_already_perceptual() {
        let settings = Settings { auto: true, minimum: 10, maximum: 90 };
        assert_eq!(Curve::from_scale(Some("non-linear")), Curve::Perceptual);
        assert_eq!(Curve::from_scale(Some("linear")), Curve::Linear);
        assert_eq!(Curve::from_scale(None), Curve::Linear);
        assert_eq!(duty(perceived_brightness(0.5, &settings, Curve::Perceptual), 1000, Curve::Perceptual), 500);
        assert!((perceived_of_duty(250, 1000, Curve::Perceptual) - 0.25).abs() < 1e-9);
    }

    #[test]
    fn never_turns_the_backlight_fully_dark() {
        assert_eq!(duty(0.0, 255, Curve::Linear), 1);
        assert_eq!(duty(1.0, 255, Curve::Linear), 255);
        assert_eq!(duty(0.5, 0, Curve::Linear), 1);
        assert!((perceived_of_duty(64, 256, Curve::Linear) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn converts_between_backlight_duty_and_percent() {
        assert_eq!(percent_of_duty(255, 255), 100);
        assert_eq!(percent_of_duty(128, 255), 50);
        assert_eq!(percent_of_duty(1, 255), 1);
        assert_eq!(percent_of_duty(0, 0), 1);
        assert_eq!(duty_of_percent(50, 255), 128);
        assert_eq!(duty_of_percent(1, 255), 3);
        assert_eq!(duty_of_percent(0, 255), 3);
        assert_eq!(duty_of_percent(100, 1000), 1000);
        assert_eq!(duty_of_percent(1, 10), 1);
        assert_eq!(duty_of_percent(74, 1666), 1233);
        for max_brightness in [100, 255, 1000, 1666] {
            for percent in 1..=100 {
                assert_eq!(percent_of_duty(duty_of_percent(percent, max_brightness), max_brightness), percent);
            }
        }
    }

    #[test]
    fn ramps_in_small_steps_and_lands_on_target() {
        assert!((step_toward(0.2, 0.8) - 0.22).abs() < 1e-9);
        assert!((step_toward(0.8, 0.2) - 0.78).abs() < 1e-9);
        assert_eq!(step_toward(0.5, 0.51), 0.51);
        assert_eq!(next_duty(100, 1.0, 255, Curve::Linear), 106);
        assert_eq!(next_duty(255, 1.0, 255, Curve::Linear), 255);
        assert_eq!(next_duty(1, 0.1, 255, Curve::Linear), 2);
        assert_eq!(next_duty(2, 0.0, 255, Curve::Linear), 1);
    }

    #[test]
    fn reads_stored_settings_and_falls_back_to_defaults() {
        assert_eq!(Settings::parse(""), Settings::default());
        let stored = Settings { auto: true, minimum: 12, maximum: 80 };
        assert_eq!(Settings::parse(&stored.render()), stored);
        assert_eq!(Settings::parse("auto=on\nminimum=0\nmaximum=500\n"), Settings { auto: true, minimum: 1, maximum: 100 });
        assert_eq!(Settings::parse("minimum=x\n").minimum, DEFAULT_MINIMUM);
    }

    const MAX: u32 = 1666;

    struct Panel {
        state: State,
        backlight: Backlight,
        now: Instant,
    }

    impl Panel {
        fn new(minimum: u32, maximum: u32, curve: Curve, plain: u32) -> Panel {
            let settings = Settings { auto: true, minimum, maximum };
            let mut panel = Panel {
                state: State { settings, ..Default::default() },
                backlight: Backlight { on: true, duty: duty_of_percent(plain, MAX), max_brightness: MAX, curve },
                now: Instant::now(),
            };
            panel.room(plain);
            panel
        }

        fn at(plain: u32) -> Panel {
            Panel::new(5, 100, Curve::Linear, plain)
        }

        fn before_the_first_reading(shown: u32) -> Panel {
            let mut panel = Panel::at(shown);
            panel.state.set_auto(false);
            panel.state.set_auto(true);
            panel
        }

        fn perceived(&self, percent: u32) -> f64 {
            self.backlight.perceived(duty_of_percent(percent, MAX))
        }

        fn room(&mut self, plain: u32) {
            self.state.follow(self.perceived(plain), true);
        }

        fn request(&mut self, level: Level, phase: Phase) -> bool {
            let duty = self.state.request(level, phase, &self.backlight, self.now);
            self.backlight.duty = duty.unwrap_or(self.backlight.duty);
            duty.is_some()
        }

        fn set(&mut self, percent: u32) -> bool {
            self.request(Level::Percent(percent), Phase::Set)
        }

        fn drag(&mut self, percent: u32) -> bool {
            self.request(Level::Percent(percent), Phase::Drag)
        }

        fn end(&mut self, percent: u32) -> bool {
            self.request(Level::Percent(percent), Phase::End)
        }

        fn after(&mut self, milliseconds: u64) -> &mut Panel {
            self.now += Duration::from_millis(milliseconds);
            self
        }

        fn step(&mut self) -> bool {
            let duty = self.state.ramp(&self.backlight, self.now);
            self.backlight.duty = duty.unwrap_or(self.backlight.duty);
            duty.is_some()
        }

        fn settle(&mut self) -> u32 {
            let mut before = self.backlight.perceived(self.backlight.duty);
            while self.step() {
                let present = self.backlight.perceived(self.backlight.duty);
                assert!((present - before).abs() < RAMP_STEP + 0.01, "{before} {present}");
                before = present;
            }
            self.shown()
        }

        fn shown(&self) -> u32 {
            self.backlight.percent(self.backlight.duty)
        }

        fn reads(&self) -> (u32, &'static str) {
            (self.shown(), self.state.effect())
        }

        fn assert_adjustment(&self, requested: u32, automatic: u32) {
            let expected = self.perceived(requested) - self.perceived(automatic);
            assert!((self.state.adjustment - expected).abs() < 1e-9, "{} {expected}", self.state.adjustment);
        }
    }

    #[test]
    fn a_brightness_set_while_auto_is_on_adjusts_it_at_once() {
        let mut panel = Panel::at(25);
        assert_eq!(panel.reads(), (25, "Auto"));
        assert!(panel.set(64));
        assert_eq!(panel.reads(), (64, "Auto (adjusted)"));
        assert!(panel.state.settings.auto);
        assert!(!panel.step());
    }

    #[test]
    fn an_adjustment_is_a_difference_of_perceived_brightness_in_both_directions() {
        let mut panel = Panel::at(25);
        panel.set(49);
        panel.assert_adjustment(49, 25);
        assert!((panel.state.adjustment - 0.2).abs() < 0.001);
        panel.set(9);
        panel.assert_adjustment(9, 25);
        assert!((panel.state.adjustment + 0.2).abs() < 0.001);
    }

    #[test]
    fn an_adjustment_is_the_same_visible_step_in_a_dark_and_in_a_bright_room() {
        let mut panel = Panel::at(25);
        panel.set(49);
        panel.room(49);
        assert_eq!(panel.settle(), 81);
        panel.room(9);
        assert_eq!(panel.settle(), 25);
        panel.set(4);
        assert!((panel.state.adjustment + 0.1).abs() < 0.001);
        panel.room(64);
        assert_eq!(panel.settle(), 49);
    }

    #[test]
    fn an_adjustment_on_a_perceptual_backlight_is_a_difference_of_percent() {
        let mut panel = Panel::new(5, 100, Curve::Perceptual, 30);
        panel.set(50);
        panel.room(60);
        assert_eq!(panel.settle(), 80);
        panel.set(50);
        panel.room(30);
        assert_eq!(panel.settle(), 20);
    }

    #[test]
    fn a_request_beyond_the_maximum_comes_back_as_the_maximum_and_still_points_up() {
        let mut panel = Panel::new(20, 70, Curve::Linear, 70);
        assert!(panel.set(80));
        assert_eq!(panel.reads(), (70, "Auto (adjusted)"));
        panel.assert_adjustment(80, 70);
        panel.room(40);
        assert!(panel.settle() > 40);
    }

    #[test]
    fn a_request_below_the_minimum_comes_back_as_the_minimum_and_still_points_down() {
        let mut panel = Panel::new(20, 70, Curve::Linear, 20);
        assert!(panel.set(5));
        assert_eq!(panel.reads(), (20, "Auto (adjusted)"));
        panel.assert_adjustment(5, 20);
        panel.room(50);
        assert!(panel.settle() < 50);
    }

    #[test]
    fn the_room_holds_the_panel_at_a_limit_without_losing_the_adjustment() {
        let mut panel = Panel::new(10, 70, Curve::Linear, 30);
        panel.set(60);
        panel.room(70);
        assert_eq!(panel.settle(), 70);
        panel.room(30);
        assert_eq!(panel.settle(), 60);
        panel.set(15);
        panel.room(10);
        assert_eq!(panel.settle(), 10);
        panel.room(30);
        assert_eq!(panel.settle(), 15);
    }

    #[test]
    fn the_percent_of_plain_auto_ends_an_adjustment() {
        let mut panel = Panel::at(40);
        panel.set(60);
        assert!(panel.set(40));
        assert_eq!(panel.reads(), (40, "Auto"));
        let mut panel = Panel::new(5, 70, Curve::Linear, 70);
        panel.set(80);
        assert_eq!(panel.reads(), (70, "Auto (adjusted)"));
        assert!(panel.set(70));
        assert_eq!(panel.reads(), (70, "Auto"));
    }

    #[test]
    fn a_request_is_compared_with_the_target_of_a_ramp_and_not_with_the_percent_shown() {
        let mut panel = Panel::at(30);
        panel.room(50);
        while panel.shown() < 40 {
            assert!(panel.step());
        }
        let shown = panel.shown();
        assert!(!panel.set(50));
        assert_eq!(panel.reads(), (shown, "Auto"));
        assert!(panel.set(shown));
        assert_eq!(panel.reads(), (shown, "Auto (adjusted)"));
        assert_eq!(panel.settle(), shown);
    }

    #[test]
    fn a_light_level_between_two_percent_is_kept() {
        let mut panel = Panel::at(25);
        assert!(panel.request(Level::Duty(1001), Phase::Set));
        assert_eq!(panel.backlight.duty, 1001);
        assert!(!panel.step());
        assert!(panel.request(Level::Duty(9999), Phase::Set));
        assert_eq!(panel.backlight.duty, MAX);
    }

    #[test]
    fn a_new_minimum_or_maximum_keeps_the_adjustment_and_limits_the_result() {
        let mut panel = Panel::at(30);
        panel.set(60);
        panel.state.set_maximum(50);
        assert_eq!(panel.settle(), 50);
        panel.state.set_maximum(100);
        assert_eq!(panel.settle(), 60);
        panel.state.set_minimum(80);
        assert_eq!(panel.settle(), 80);
        panel.assert_adjustment(60, 30);
    }

    #[test]
    fn clearing_ramps_to_plain_auto() {
        let mut panel = Panel::at(30);
        panel.set(70);
        assert!(panel.state.clear_adjustment());
        assert_eq!(panel.reads(), (70, "Auto"));
        assert!(panel.step());
        assert!(panel.shown() > 60);
        assert_eq!(panel.settle(), 30);
        assert!(!panel.state.clear_adjustment());
    }

    #[test]
    fn auto_on_while_on_gives_plain_auto() {
        let mut panel = Panel::at(30);
        panel.set(70);
        panel.state.set_auto(true);
        assert_eq!(panel.reads(), (70, "Auto"));
        assert_eq!(panel.settle(), 30);
    }

    #[test]
    fn auto_off_keeps_the_present_brightness_and_auto_on_starts_plain() {
        let mut panel = Panel::at(30);
        panel.set(70);
        panel.state.set_auto(false);
        assert_eq!(panel.reads(), (70, "Manual"));
        panel.room(90);
        assert!(!panel.step());
        panel.state.set_auto(true);
        assert_eq!(panel.reads(), (70, "Auto"));
        panel.room(30);
        assert_eq!(panel.settle(), 30);
    }

    #[test]
    fn an_adjustment_set_while_the_display_is_off_is_there_at_the_next_wake() {
        let mut panel = Panel::at(30);
        panel.backlight.on = false;
        assert!(panel.set(60));
        assert!(!panel.step());
        panel.backlight.on = true;
        assert_eq!(panel.settle(), 60);
        assert_eq!(panel.reads(), (60, "Auto (adjusted)"));
    }

    #[test]
    fn a_brightness_with_auto_off_is_fixed() {
        let mut panel = Panel::new(20, 70, Curve::Linear, 30);
        panel.state.set_auto(false);
        assert!(panel.set(90));
        assert_eq!(panel.reads(), (90, "Manual"));
        assert!(!panel.step());
        assert!(panel.drag(3));
        assert!(panel.end(2));
        assert_eq!(panel.reads(), (2, "Manual"));
    }

    #[test]
    fn with_auto_off_the_percent_shown_changes_nothing_but_a_light_level_does() {
        let mut panel = Panel::at(50);
        panel.state.set_auto(false);
        assert!(!panel.set(50));
        assert!(panel.request(Level::Duty(836), Phase::Set));
        assert_eq!((panel.backlight.duty, panel.shown()), (836, 50));
        assert!(!panel.set(50));
        assert_eq!(panel.backlight.duty, 836);
    }

    #[test]
    fn a_drag_keeps_the_automatic_level_of_its_first_command() {
        let mut panel = Panel::at(25);
        panel.drag(36);
        panel.room(49);
        assert!(!panel.after(100).step());
        assert_eq!(panel.shown(), 36);
        panel.drag(49);
        assert_eq!(panel.reads(), (49, "Auto (adjusted)"));
        panel.after(100).drag(25);
        assert_eq!(panel.reads(), (25, "Auto"));
        panel.after(100).end(36);
        assert_eq!(panel.shown(), 36);
        panel.assert_adjustment(36, 25);
        assert!(panel.step());
        assert!(panel.shown() < 40);
        assert_eq!(panel.settle(), 64);
    }

    #[test]
    fn a_drag_that_ends_on_its_automatic_level_gives_plain_auto() {
        let mut panel = Panel::at(25);
        panel.drag(36);
        panel.room(49);
        panel.after(100).end(25);
        assert_eq!(panel.reads(), (25, "Auto"));
        assert_eq!(panel.settle(), 49);
    }

    #[test]
    fn a_drag_without_an_end_ends_one_second_after_its_last_command() {
        let mut panel = Panel::at(25);
        panel.drag(30);
        panel.room(49);
        panel.after(900).drag(36);
        assert!(!panel.after(999).step());
        assert!(panel.after(1).step());
        assert_eq!(panel.settle(), 64);
        panel.drag(81);
        panel.assert_adjustment(81, 49);
    }

    #[test]
    fn a_clear_during_a_drag_ends_it_and_the_next_command_starts_a_new_one() {
        let mut panel = Panel::at(25);
        panel.drag(36);
        panel.room(49);
        assert!(panel.state.clear_adjustment());
        assert!(panel.step());
        panel.drag(64);
        panel.assert_adjustment(64, 49);
    }

    #[test]
    fn a_request_from_home_assistant_during_a_drag_holds_until_the_next_command_of_the_drag() {
        let mut panel = Panel::at(25);
        panel.drag(36);
        panel.room(49);
        assert!(panel.set(81));
        assert_eq!(panel.shown(), 81);
        assert!(!panel.step());
        panel.end(36);
        panel.assert_adjustment(36, 25);
        let mut panel = Panel::at(25);
        panel.drag(36);
        panel.set(81);
        assert_eq!(panel.after(1000).settle(), 81);
        panel.assert_adjustment(81, 25);
    }

    #[test]
    fn a_drag_is_dropped_while_the_display_is_off() {
        for auto in [true, false] {
            let mut panel = Panel::at(25);
            panel.state.set_auto(auto);
            panel.drag(49);
            panel.backlight.on = false;
            panel.state.clear_adjustment();
            let cleared = panel.state;
            assert!(!panel.end(64));
            assert!(!panel.drag(64));
            assert_eq!(panel.state, cleared);
            assert!(!panel.state.adjusted());
        }
    }

    #[test]
    fn before_the_first_reading_the_present_backlight_is_the_automatic_level() {
        let mut panel = Panel::before_the_first_reading(80);
        assert!(!panel.step());
        assert!(!panel.set(80));
        assert!(panel.set(60));
        assert_eq!(panel.settle(), 60);
        panel.assert_adjustment(60, 80);
        panel.state.clear_adjustment();
        assert_eq!(panel.settle(), 80);
    }

    #[test]
    fn the_first_reading_keeps_the_brightness_requested_before_it() {
        let mut panel = Panel::before_the_first_reading(80);
        panel.set(60);
        panel.room(30);
        assert_eq!(panel.settle(), 60);
        panel.assert_adjustment(60, 30);
        let mut panel = Panel::before_the_first_reading(80);
        panel.drag(60);
        panel.room(30);
        panel.after(100).end(50);
        assert_eq!(panel.settle(), 50);
        panel.assert_adjustment(50, 30);
    }

    #[test]
    fn the_automatic_level_moves_only_past_the_hysteresis_or_with_new_settings() {
        let mut panel = Panel::at(25);
        panel.state.follow(0.5 + HYSTERESIS - 0.001, false);
        assert_eq!(panel.settle(), 25);
        panel.state.follow(0.5 + HYSTERESIS - 0.001, true);
        assert_eq!(panel.settle(), 28);
        panel.state.follow(0.6, false);
        assert_eq!(panel.settle(), 36);
    }

    #[test]
    fn only_the_two_auto_effects_mean_auto() {
        assert_eq!(EFFECTS, ["Auto", "Auto (adjusted)", "Manual"]);
        assert_eq!(EFFECTS.map(effect_is_auto), [true, true, false]);
        for effect in ["None", "Rainbow", "auto", ""] {
            assert!(!effect_is_auto(effect));
        }
    }

    #[test]
    fn counts_a_clear_only_when_it_ends_an_adjustment() {
        let mut panel = Panel::at(25);
        panel.set(49);
        let brightness = Brightness { shared: Arc::new(Shared { state: Mutex::new(panel.state), ..Default::default() }) };
        for _ in 0..2 {
            brightness.clear_adjustment();
            assert_eq!((brightness.changes(), brightness.effect()), (1, "Auto"));
        }
    }
}
