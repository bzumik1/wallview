use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use crate::dark_room;
use crate::device::Device;
use crate::storage;

const SETTINGS_FILE: &str = "/data/wallview/brightness";
const WAKE_DUTY_FILE: &str = "/run/wallview/screensaver-wake-duty";
const FRAME: Duration = Duration::from_micros(16_667);
const SAMPLE_EVERY: Duration = Duration::from_millis(100);
const IDLE: Duration = Duration::from_millis(500);
const STALE: Duration = Duration::from_secs(1);
const SMOOTHING_TIME: f64 = 3.9;
const HYSTERESIS: f64 = 0.03;
const BIG: f64 = 0.15;
const BIG_FLOOR_LUX: f64 = 2.4;
const HOLD_ONLY_BELOW: f64 = 0.25;
const RISE_CONFIRM: Duration = Duration::from_millis(300);
const FALL_CONFIRM: Duration = Duration::from_secs(3);
const REVERSAL_CONFIRM: Duration = Duration::from_secs(3);
const BACK_OFF: Duration = Duration::from_secs(10);
const TOUCH_HOLD: Duration = Duration::from_secs(2);
const LIT_LUX: f64 = 3.2;
const LEAVE_LUX: f64 = 2.0 * DARK_LUX;
const RISE_SPEED: f64 = 2.5;
const FALL_SPEED: f64 = 1.3;
const LONGEST_STEP: Duration = Duration::from_millis(100);
const SNAP: f64 = 0.004;
const SNAP_SPEED: f64 = 0.02;
const DRAG_TIMEOUT: Duration = Duration::from_secs(1);
const RAMP_PUSH_EVERY: Duration = Duration::from_millis(200);
pub const FADE: Duration = Duration::from_millis(400);
pub const DARK_LUX: f64 = 1.0;
const CLOCK_BY_DAY: f64 = 0.7;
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

    fn in_eight_bits(&self, duty: u32) -> RangeInclusive<u64> {
        let max_brightness = u64::from(self.max_brightness.max(1));
        let doubled = u64::from(duty) * 255 * 2;
        (doubled + max_brightness - 1) / (max_brightness * 2)..=(doubled + max_brightness) / (max_brightness * 2)
    }

    fn same_in_eight_bits(&self, one: u32, other: u32) -> bool {
        let (one, other) = (self.in_eight_bits(one), self.in_eight_bits(other));
        one.start() <= other.end() && other.start() <= one.end()
    }
}

impl Curve {
    pub fn key(self) -> &'static str {
        match self {
            Curve::Linear => "linear",
            Curve::Perceptual => "perceptual",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Adjustment {
    Up,
    Down,
    None,
}

impl Adjustment {
    pub fn key(self) -> &'static str {
        match self {
            Adjustment::Up => "up",
            Adjustment::Down => "down",
            Adjustment::None => "none",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Facts {
    pub brightness: u32,
    pub auto: bool,
    pub auto_level: Option<u32>,
    pub adjustment: Adjustment,
    pub minimum: u32,
    pub maximum: u32,
    pub curve: Curve,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Drag {
    followed: Option<f64>,
    commanded_at: Instant,
}

fn eased(progress: f64) -> f64 {
    let progress = progress.clamp(0.0, 1.0);
    progress * progress * (3.0 - 2.0 * progress)
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Fade {
    from: f64,
    to: u32,
    started: Instant,
}

impl Fade {
    fn duty(&self, backlight: &Backlight, now: Instant) -> Option<u32> {
        let progress = now.saturating_duration_since(self.started).as_secs_f64() / FADE.as_secs_f64();
        let to = backlight.perceived(self.to);
        (progress < 1.0).then(|| duty(self.from + (to - self.from) * eased(progress), backlight.max_brightness, backlight.curve))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Pending {
    rising: bool,
    since: Instant,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Lit {
    on: bool,
    since: Option<Instant>,
    left_at: Option<Instant>,
}

impl Lit {
    fn update(&mut self, lux: f64, now: Instant) {
        let crossing = if self.on { lux <= LEAVE_LUX } else { lux > LIT_LUX };
        if !crossing {
            self.since = None;
            return;
        }
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) >= self.confirmation(now) {
            if self.on {
                self.left_at = Some(now);
            }
            self.on = !self.on;
            self.since = None;
        }
    }

    fn confirmation(&self, now: Instant) -> Duration {
        let just_left = self.left_at.is_some_and(|at| now.saturating_duration_since(at) < BACK_OFF);
        match (self.on, just_left) {
            (true, _) => FALL_CONFIRM,
            (false, true) => REVERSAL_CONFIRM,
            (false, false) => RISE_CONFIRM,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Motion {
    position: f64,
    velocity: f64,
    goal: f64,
    speed: f64,
    written: u32,
    at: Instant,
}

impl Motion {
    fn start(backlight: &Backlight, goal: f64, now: Instant) -> Motion {
        let position = backlight.perceived(backlight.duty);
        let speed = if goal > position { RISE_SPEED } else { FALL_SPEED };
        Motion { position, velocity: 0.0, goal, speed, written: backlight.duty, at: now.checked_sub(FRAME).unwrap_or(now) }
    }

    fn retarget(&mut self, goal: f64) {
        if goal != self.goal {
            self.speed = if goal > self.goal { RISE_SPEED } else { FALL_SPEED };
            self.goal = goal;
        }
    }

    fn advance(&mut self, now: Instant) {
        let seconds = now.saturating_duration_since(self.at).min(LONGEST_STEP).as_secs_f64();
        self.at = now;
        let offset = self.position - self.goal;
        let carried = self.velocity + self.speed * offset;
        let decay = (-self.speed * seconds).exp();
        self.position = self.goal + (offset + carried * seconds) * decay;
        self.velocity = (self.velocity - self.speed * carried * seconds) * decay;
    }

    fn arrived(&self) -> bool {
        (self.goal - self.position).abs() < SNAP && self.velocity.abs() < SNAP_SPEED
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct State {
    settings: Settings,
    light: Option<f64>,
    followed: Option<f64>,
    requested: Option<Level>,
    adjustment: f64,
    drag: Option<Drag>,
    dimmed: Option<Backlight>,
    fade: Option<Fade>,
    pending: Option<Pending>,
    last_big: Option<(bool, Instant)>,
    motion: Option<Motion>,
    lit: Lit,
    touched: Option<Instant>,
    observed: Option<Instant>,
}

impl State {
    fn set_auto(&mut self, auto: bool) {
        if let Some(dimmed) = self.dimmed.filter(|_| !auto) {
            self.dimmed = Some(Backlight { duty: self.automatic_duty(&dimmed).unwrap_or(dimmed.duty), ..dimmed });
        }
        self.clear_adjustment();
        self.settings.auto = auto;
        if !auto {
            self.light = None;
            self.followed = None;
            self.pending = None;
        }
    }

    fn set_minimum(&mut self, minimum: u32) {
        let minimum = minimum.clamp(1, 100);
        self.set_limits(minimum, self.settings.maximum.max(minimum));
    }

    fn set_maximum(&mut self, maximum: u32) {
        let maximum = maximum.clamp(1, 100);
        self.set_limits(self.settings.minimum.min(maximum), maximum);
    }

    fn set_limits(&mut self, minimum: u32, maximum: u32) {
        let settings = Settings { minimum, maximum, ..self.settings };
        if settings != self.settings {
            self.settings = settings;
            self.followed = self.light;
            self.pending = None;
        }
    }

    fn adjusted(&self) -> bool {
        self.adjustment != 0.0 || self.requested.is_some()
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
        self.requested = None;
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

    fn automatic(&self, followed: Option<f64>, curve: Curve) -> Option<f64> {
        followed.map(|light| perceived_brightness(light, &self.settings, curve))
    }

    fn goal(&self, followed: Option<f64>, backlight: &Backlight) -> Option<f64> {
        match self.automatic(followed, backlight.curve) {
            Some(automatic) => Some(automatic + self.adjustment),
            None => self.requested.map(|level| backlight.perceived(level.duty(backlight.max_brightness))),
        }
    }

    fn difference(&self, level: Level, automatic: f64, backlight: &Backlight) -> f64 {
        let wanted = level.duty(backlight.max_brightness);
        let plain = self.limited_duty(automatic, backlight);
        let means_plain = match level {
            Level::Percent(_) => backlight.percent(wanted) == backlight.percent(plain),
            Level::Duty(_) => backlight.same_in_eight_bits(wanted, plain),
        };
        if means_plain {
            0.0
        } else {
            backlight.perceived(wanted) - automatic
        }
    }

    fn request(&mut self, level: Level, phase: Phase, backlight: &Backlight, now: Instant) -> Option<u32> {
        let backlight = &self.dimmed.unwrap_or(*backlight);
        if phase != Phase::Set && !backlight.on {
            return None;
        }
        if !self.settings.auto {
            let present = if self.dimmed.is_some() { backlight.duty } else { self.settled_duty(backlight) };
            let shown = level == Level::Percent(backlight.percent(present));
            return (!shown).then_some(level.duty(backlight.max_brightness));
        }
        self.end_silent_drag(now);
        let followed = self.drag.filter(|_| phase != Phase::Set).map_or(self.followed, |drag| drag.followed);
        let difference = self.automatic(followed, backlight.curve).map(|automatic| self.difference(level, automatic, backlight));
        if difference == Some(0.0) && phase == Phase::Set && !self.adjusted() && self.drag.is_none() {
            return None;
        }
        self.adjustment = difference.unwrap_or(0.0);
        self.requested = difference.is_none().then_some(level);
        match phase {
            Phase::Set => {}
            Phase::Drag => self.drag = Some(Drag { followed, commanded_at: now }),
            Phase::End => self.drag = None,
        }
        self.goal(followed, backlight).map(|goal| self.limited_duty(goal, backlight))
    }

    fn facts(&self, backlight: &Backlight) -> Facts {
        let followed = self.drag.map_or(self.followed, |drag| drag.followed);
        let automatic = self.automatic(followed, backlight.curve).filter(|_| self.settings.auto);
        let adjustment = match self.adjustment {
            up if up > 0.0 => Adjustment::Up,
            down if down < 0.0 => Adjustment::Down,
            _ => Adjustment::None,
        };
        Facts {
            brightness: backlight.percent(backlight.duty),
            auto: self.settings.auto,
            auto_level: automatic.map(|automatic| backlight.percent(self.limited_duty(automatic, backlight))),
            adjustment,
            minimum: self.settings.minimum,
            maximum: self.settings.maximum,
            curve: backlight.curve,
        }
    }

    fn end_drag(&mut self) -> bool {
        self.drag.take().is_some()
    }

    fn end_silent_drag(&mut self, now: Instant) {
        self.drag = self.drag.filter(|drag| now.duration_since(drag.commanded_at) < DRAG_TIMEOUT);
    }

    fn touch(&mut self, now: Instant) {
        self.touched = Some(now);
    }

    fn forget_stale(&mut self, now: Instant) {
        if self.observed.is_some_and(|at| now.saturating_duration_since(at) > STALE) {
            self.lit = Lit::default();
            self.pending = None;
        }
    }

    fn observe(&mut self, lux: f64, step: f64, near: bool, now: Instant, backlight: &Backlight) {
        self.forget_stale(now);
        if let Some(usable) = dark_room::usable(lux, step) {
            self.lit.update(usable, now);
        }
        if self.settings.auto {
            self.follow(perceived_level(lux), near, now, backlight);
        }
        self.observed = Some(now);
    }

    fn follow(&mut self, level: f64, near: bool, now: Instant, backlight: &Backlight) {
        let elapsed = self.observed.map_or(SAMPLE_EVERY, |at| now.saturating_duration_since(at));
        let weight = 1.0 - (-elapsed.as_secs_f64() / SMOOTHING_TIME).exp();
        let light = self.light.map_or(level, |previous| previous + weight * (level - previous));
        self.light = Some(light);
        if self.followed.is_none() || !self.track_big_change(level, near, now) {
            self.follow_slowly(light, backlight);
        }
    }

    fn track_big_change(&mut self, level: f64, near: bool, now: Instant) -> bool {
        let Some(followed) = self.followed else { return false };
        let floor = perceived_level(BIG_FLOOR_LUX);
        let difference = level.max(floor) - followed.max(floor);
        if difference.abs() <= BIG {
            self.pending = None;
            return false;
        }
        let rising = difference > 0.0;
        let mut pending = self.pending.filter(|pending| pending.rising == rising).unwrap_or(Pending { rising, since: now });
        if !rising && followed - level < HOLD_ONLY_BELOW && self.holds_fall(near, now) {
            pending.since = now;
        }
        if now.saturating_duration_since(pending.since) >= self.big_confirmation(rising, now) {
            self.followed = Some(level);
            self.light = Some(level);
            self.last_big = Some((rising, now));
            self.pending = None;
        } else {
            self.pending = Some(pending);
        }
        true
    }

    fn holds_fall(&self, near: bool, now: Instant) -> bool {
        near || self.touched.is_some_and(|at| now.saturating_duration_since(at) < TOUCH_HOLD)
    }

    fn big_confirmation(&self, rising: bool, now: Instant) -> Duration {
        let reversing = self.last_big.is_some_and(|(was_rising, at)| was_rising != rising && now.saturating_duration_since(at) < BACK_OFF);
        match (rising, reversing) {
            (false, _) => FALL_CONFIRM,
            (true, true) => REVERSAL_CONFIRM,
            (true, false) => RISE_CONFIRM,
        }
    }

    fn follow_slowly(&mut self, light: f64, backlight: &Backlight) {
        let Some(followed) = self.followed else {
            self.start_following(light, backlight);
            return;
        };
        let automatic = |light| perceived_brightness(light, &self.settings, backlight.curve);
        if (automatic(light) - automatic(followed)).abs() > HYSTERESIS {
            self.followed = Some(light);
        }
    }

    fn start_following(&mut self, light: f64, backlight: &Backlight) {
        self.followed = Some(light);
        self.pending = None;
        if let Some(drag) = &mut self.drag {
            drag.followed = self.followed;
        }
        if let Some(level) = self.requested.take() {
            let automatic = perceived_brightness(light, &self.settings, backlight.curve);
            self.adjustment = self.difference(level, automatic, backlight);
        }
    }

    fn dark_for_clock(&self, dark_room: bool) -> bool {
        dark_room && !self.lit.on
    }

    fn clock_duty(&self, backlight: &Backlight, dark: bool) -> u32 {
        let minimum = duty_of_percent(self.settings.minimum.min(self.settings.maximum), backlight.max_brightness);
        match self.wake_duty() {
            Some(duty) if dark => duty.min(minimum),
            Some(duty) => ((duty as f64 * CLOCK_BY_DAY).round() as u32).max(duty.min(minimum)),
            None => minimum,
        }
    }

    fn settled_duty(&self, backlight: &Backlight) -> u32 {
        self.fade.map_or(backlight.duty, |fade| fade.to)
    }

    fn fade_to(&mut self, backlight: &Backlight, duty: u32, now: Instant) -> Option<u32> {
        if !backlight.on || duty == backlight.duty {
            self.fade = None;
            return (duty != backlight.duty).then_some(duty);
        }
        self.fade = Some(Fade { from: backlight.perceived(backlight.duty), to: duty, started: now });
        None
    }

    fn dim(&mut self, backlight: &Backlight, dark_room: bool, now: Instant) -> Option<u32> {
        self.forget_stale(now);
        let dark = self.dark_for_clock(dark_room);
        self.drag = None;
        let settled = self.settled_duty(backlight);
        self.dimmed.get_or_insert(Backlight { on: true, duty: settled, ..*backlight });
        let clock = self.clock_duty(backlight, dark);
        self.fade_to(backlight, clock, now)
    }

    fn unless_dimmed(&mut self, duty: u32) -> Option<u32> {
        match &mut self.dimmed {
            Some(dimmed) => {
                dimmed.duty = duty;
                None
            }
            None => {
                self.fade = None;
                Some(duty)
            }
        }
    }

    fn automatic_duty(&self, backlight: &Backlight) -> Option<u32> {
        self.goal(self.followed, backlight).filter(|_| self.settings.auto).map(|goal| self.limited_duty(goal, backlight))
    }

    fn wake_duty(&self) -> Option<u32> {
        self.dimmed.map(|dimmed| self.automatic_duty(&dimmed).unwrap_or(dimmed.duty))
    }

    fn restored(&mut self, backlight: &Backlight, now: Instant) -> Option<u32> {
        let dimmed = self.dimmed.take();
        let duty = self.automatic_duty(backlight).or(dimmed.map(|dimmed| dimmed.duty))?;
        self.fade_to(backlight, duty, now)
    }

    fn remember_wake_duty(&self) {
        if let Err(error) = write_wake_duty(Path::new(WAKE_DUTY_FILE), self.dimmed.map(|dimmed| dimmed.duty)) {
            crate::log_notice!("brightness: cannot keep the brightness to wake to in {WAKE_DUTY_FILE}: {error}");
        }
    }

    fn ramp(&mut self, backlight: &Backlight, dark_room: bool, now: Instant) -> Option<u32> {
        self.end_silent_drag(now);
        if let Some(fade) = self.fade {
            self.motion = None;
            let duty = fade.duty(backlight, now).unwrap_or_else(|| {
                self.fade = None;
                fade.to
            });
            return (duty != backlight.duty).then_some(duty);
        }
        let Some(goal) = self.ramp_goal(backlight, dark_room) else {
            self.motion = None;
            return None;
        };
        let wanted = duty(goal, backlight.max_brightness, backlight.curve);
        let mut motion = match self.motion.filter(|motion| motion.written == backlight.duty) {
            Some(motion) => motion,
            None if wanted == backlight.duty => {
                self.motion = None;
                return None;
            }
            None => Motion::start(backlight, goal, now),
        };
        motion.retarget(goal);
        motion.advance(now);
        let next = if motion.arrived() {
            self.motion = None;
            wanted
        } else {
            let next = duty(motion.position, backlight.max_brightness, backlight.curve);
            self.motion = Some(Motion { written: next, ..motion });
            next
        };
        (next != backlight.duty).then_some(next)
    }

    fn ramp_goal(&self, backlight: &Backlight, dark_room: bool) -> Option<f64> {
        if self.dimmed.is_some() {
            Some(backlight.perceived(self.clock_duty(backlight, self.dark_for_clock(dark_room))))
        } else if self.settings.auto && self.drag.is_none() {
            Some(self.limited(self.goal(self.followed, backlight)?, backlight.curve))
        } else {
            None
        }
    }

    fn moving(&self) -> bool {
        self.fade.is_some() || self.drag.is_some() || self.motion.is_some()
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    store: Mutex<()>,
    unsaved: AtomicBool,
    changes: AtomicU64,
    outside_auto_choices: AtomicU64,
    runner: OnceLock<Thread>,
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
        crate::push::notify();
    }

    pub fn backlight_changed(&self) {
        self.changed();
    }

    pub fn facts(&self, backlight: &Backlight) -> Facts {
        self.lock().facts(backlight)
    }

    pub fn end_drag(&self) {
        if self.lock().end_drag() {
            self.changed();
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn kick(&self) {
        if let Some(runner) = self.shared.runner.get() {
            runner.unpark();
        }
    }

    pub fn persist(&self) {
        let _store = self.shared.store.lock().unwrap_or_else(PoisonError::into_inner);
        let stored = store(&self.settings());
        if let Err(error) = &stored {
            if !self.unsaved() {
                crate::log_warning!("brightness: cannot store settings: {error}");
            }
        }
        self.shared.unsaved.store(stored.is_err(), Ordering::SeqCst);
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.lock();
        let before = state.settings;
        change(&mut state);
        let changed = state.settings != before;
        if state.dimmed.is_some() {
            state.remember_wake_duty();
        }
        drop(state);
        if changed {
            self.persist();
        }
        self.changed();
    }

    pub fn set_auto(&self, auto: bool) {
        self.update(|state| {
            self.shared.outside_auto_choices.fetch_add(1, Ordering::SeqCst);
            state.set_auto(auto);
        });
    }

    pub fn outside_auto_choices(&self) -> u64 {
        self.shared.outside_auto_choices.load(Ordering::SeqCst)
    }

    pub fn choose_auto(&self, auto: bool, seen: u64) -> bool {
        let mut state = self.lock();
        if self.outside_auto_choices() != seen {
            return false;
        }
        let before = state.settings;
        state.set_auto(auto);
        let changed = state.settings != before;
        if state.dimmed.is_some() {
            state.remember_wake_duty();
        }
        drop(state);
        self.changed();
        changed || self.unsaved()
    }

    pub fn unsaved(&self) -> bool {
        self.shared.unsaved.load(Ordering::SeqCst)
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

    fn observe(&self, lux: f64, step: f64, near: bool, now: Instant, backlight: &Backlight) {
        let mut state = self.lock();
        let effect = state.effect();
        state.observe(lux, step, near, now, backlight);
        if state.effect() != effect {
            self.changed();
        }
    }

    pub fn touched(&self) {
        self.lock().touch(Instant::now());
    }

    pub fn request(&self, device: &Device, level: Level, phase: Phase) {
        let mut state = self.lock();
        let Some(duty) = state.request(level, phase, &device.backlight(), Instant::now()) else {
            return;
        };
        match state.unless_dimmed(duty) {
            Some(duty) => device.write_brightness(duty),
            None => state.remember_wake_duty(),
        }
        drop(state);
        self.kick();
        self.changed();
    }

    pub fn dim(&self, device: &Device) {
        let dark_room = device.dark_room.get() == Some(true);
        let mut state = self.lock();
        if let Some(duty) = state.dim(&device.backlight(), dark_room, Instant::now()) {
            device.write_brightness(duty);
        }
        state.remember_wake_duty();
        drop(state);
        self.kick();
        self.changed();
    }

    pub fn restore(&self, device: &Device) {
        let mut state = self.lock();
        let dimmed = state.dimmed.is_some();
        if let Some(duty) = state.restored(&device.backlight(), Instant::now()) {
            device.write_brightness(duty);
        }
        if dimmed {
            state.remember_wake_duty();
        }
        drop(state);
        self.kick();
        self.changed();
    }

    pub fn shown_duty(&self, backlight: &Backlight) -> u32 {
        let state = self.lock();
        state.wake_duty().unwrap_or_else(|| state.settled_duty(backlight))
    }

    pub fn take_wake_duty(&self) -> Option<Option<u32>> {
        let duty = read_wake_duty(Path::new(WAKE_DUTY_FILE))?;
        let state = self.lock();
        if state.dimmed.is_some() {
            return None;
        }
        state.remember_wake_duty();
        Some(duty)
    }
}

fn write_wake_duty(path: &Path, duty: Option<u32>) -> io::Result<()> {
    match duty {
        Some(duty) => storage::write_durably(path, format!("{duty}\n").as_bytes()),
        None => fs::remove_file(path).or_else(|error| if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) }),
    }
}

fn read_wake_duty(path: &Path) -> Option<Option<u32>> {
    match fs::read_to_string(path) {
        Ok(text) => Some(text.trim().parse::<u32>().ok()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(None),
    }
}

fn store(settings: &Settings) -> std::io::Result<()> {
    storage::write_durably(SETTINGS_FILE, settings.render().as_bytes())
}

pub fn run(device: Device) {
    let brightness = device.brightness_control.clone();
    let _ = brightness.shared.runner.set(thread::current());
    let mut sampled: Option<Instant> = None;
    let mut ramping = false;
    let mut pushed = Instant::now();
    loop {
        let now = Instant::now();
        let State { settings, followed, dimmed, .. } = *brightness.lock();
        let sampling = settings.auto || dimmed.is_some();
        if !sampling {
            sampled = None;
        } else if (settings.auto && followed.is_none()) || sampled.is_none_or(|at| now.saturating_duration_since(at) >= SAMPLE_EVERY) {
            sampled = Some(now);
            if let Some((lux, step)) = device.illuminance_reading() {
                let near = device.presence.near() == Some(true);
                brightness.observe(lux, step, near, now, &device.backlight());
            }
        }
        let dark_room = device.dark_room.get() == Some(true);
        let mut state = brightness.lock();
        let next = state.ramp(&device.backlight(), dark_room, now);
        if let Some(duty) = next {
            device.write_brightness(duty);
            if now.saturating_duration_since(pushed) >= RAMP_PUSH_EVERY {
                pushed = now;
                crate::push::notify();
            }
        }
        device.backlight_sign_frame(now);
        let moving = next.is_some() || state.moving() || device.backlight_sign_active();
        drop(state);
        if ramping && !moving {
            brightness.changed();
        }
        ramping = moving;
        thread::park_timeout(if moving {
            FRAME
        } else if sampling {
            SAMPLE_EVERY
        } else {
            IDLE
        });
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
    fn reads_stored_settings_and_falls_back_to_defaults() {
        assert_eq!(Settings::parse(""), Settings::default());
        let stored = Settings { auto: true, minimum: 12, maximum: 80 };
        assert_eq!(Settings::parse(&stored.render()), stored);
        assert_eq!(Settings::parse("auto=on\nminimum=0\nmaximum=500\n"), Settings { auto: true, minimum: 1, maximum: 100 });
        assert_eq!(Settings::parse("minimum=x\n").minimum, DEFAULT_MINIMUM);
    }

    const MAX: u32 = 1666;

    fn lux_of(level: f64) -> f64 {
        (level * BRIGHT_LUX.ln()).exp()
    }

    struct Panel {
        state: State,
        backlight: Backlight,
        now: Instant,
        dark: bool,
    }

    impl Panel {
        fn new(minimum: u32, maximum: u32, curve: Curve, plain: u32) -> Panel {
            let settings = Settings { auto: true, minimum, maximum };
            let mut panel = Panel {
                state: State { settings, ..Default::default() },
                backlight: Backlight { on: true, duty: duty_of_percent(plain, MAX), max_brightness: MAX, curve },
                now: Instant::now(),
                dark: false,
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

        fn light(&self, plain: u32) -> f64 {
            let (low, high) = perceived_limits(&self.state.settings, self.backlight.curve);
            (self.perceived(plain) - low) / (high - low)
        }

        fn room(&mut self, plain: u32) {
            self.shine(self.light(plain));
        }

        fn shine(&mut self, light: f64) {
            self.state.light = Some(light);
            self.state.follow_slowly(light, &self.backlight);
        }

        fn read(&mut self, lux: f64, near: bool) {
            self.now += SAMPLE_EVERY;
            self.state.observe(lux, 0.8, near, self.now, &self.backlight);
        }

        fn read_for(&mut self, duration: Duration, lux: f64, near: bool) {
            for _ in 0..duration.as_millis() / SAMPLE_EVERY.as_millis() {
                self.read(lux, near);
            }
        }

        fn request(&mut self, level: Level, phase: Phase) -> bool {
            let duty = self.state.request(level, phase, &self.backlight, self.now);
            if let Some(shown) = duty.and_then(|duty| self.state.unless_dimmed(duty)) {
                self.backlight.duty = shown;
            }
            duty.is_some()
        }

        fn dim(&mut self) -> u32 {
            if let Some(duty) = self.state.dim(&self.backlight, self.dark, self.now) {
                self.backlight.duty = duty;
            }
            self.faded()
        }

        fn restore(&mut self) -> u32 {
            if let Some(duty) = self.state.restored(&self.backlight, self.now) {
                self.backlight.duty = duty;
            }
            self.faded()
        }

        fn faded(&mut self) -> u32 {
            while self.state.fade.is_some() {
                self.now += FRAME;
                self.step();
            }
            self.shown()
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
            let duty = self.state.ramp(&self.backlight, self.dark, self.now);
            self.backlight.duty = duty.unwrap_or(self.backlight.duty);
            duty.is_some()
        }

        fn moves(&mut self) -> bool {
            let before = self.backlight.duty;
            for _ in 0..30 {
                self.now += FRAME;
                self.step();
                if self.backlight.duty != before {
                    return true;
                }
            }
            false
        }

        fn moves_once(&mut self) -> bool {
            let before = self.backlight.duty;
            self.now += FRAME;
            self.step();
            self.backlight.duty != before
        }

        fn perceived_now(&self) -> f64 {
            self.backlight.perceived(self.backlight.duty)
        }

        fn settle(&mut self) -> u32 {
            let mut before = self.backlight.perceived(self.backlight.duty);
            let mut direction = 0.0;
            for _ in 0..2000 {
                self.now += FRAME;
                self.step();
                let present = self.backlight.perceived(self.backlight.duty);
                if direction == 0.0 {
                    direction = (present - before).signum() * f64::from(present != before);
                }
                assert!((present - before) * direction >= -1e-9, "{before} {present}");
                before = present;
                if self.state.motion.is_none() {
                    return self.shown();
                }
            }
            panic!("the motion never ended");
        }

        fn shown(&self) -> u32 {
            self.backlight.percent(self.backlight.duty)
        }

        fn reads(&self) -> (u32, &'static str) {
            (self.shown(), self.state.effect())
        }

        fn assert_adjustment(&self, requested: u32, automatic: u32) {
            let expected = self.perceived(requested) - self.perceived(automatic);
            assert!((self.state.adjustment - expected).abs() < 0.001, "{} {expected}", self.state.adjustment);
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
            assert!(panel.moves());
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
        panel.set(90);
        panel.state.set_maximum(50);
        assert_eq!(panel.settle(), 50);
        panel.state.set_maximum(100);
        assert_eq!(panel.settle(), 90);
        panel.assert_adjustment(90, 30);
        panel.set(8);
        panel.state.set_minimum(20);
        assert_eq!(panel.settle(), 20);
        panel.state.set_minimum(5);
        assert_eq!(panel.settle(), 8);
        panel.assert_adjustment(8, 30);
    }

    #[test]
    fn a_brightness_right_after_a_new_limit_is_measured_from_the_new_automatic_level() {
        let mut panel = Panel::at(5);
        panel.state.set_minimum(40);
        panel.set(60);
        assert_eq!(panel.settle(), 60);
        panel.shine(0.0);
        assert_eq!(panel.settle(), 60);
        panel.assert_adjustment(60, 40);
        let mut panel = Panel::at(100);
        panel.state.set_maximum(50);
        panel.set(30);
        assert_eq!(panel.settle(), 30);
        panel.shine(1.0);
        assert_eq!(panel.settle(), 30);
        panel.assert_adjustment(30, 50);
    }

    #[test]
    fn a_new_limit_during_a_drag_moves_its_automatic_level() {
        let mut panel = Panel::at(5);
        panel.drag(30);
        panel.state.set_minimum(40);
        panel.end(60);
        assert_eq!(panel.settle(), 60);
        panel.assert_adjustment(60, 40);
    }

    #[test]
    fn the_same_limit_again_moves_nothing() {
        let mut panel = Panel::at(25);
        let light = panel.light(25);
        panel.shine(light + 0.03);
        panel.state.set_minimum(5);
        panel.state.set_maximum(100);
        assert!(!panel.step());
        panel.state.set_maximum(99);
        assert!(panel.moves());
    }

    #[test]
    fn a_new_limit_takes_the_light_within_the_hysteresis() {
        let mut panel = Panel::new(1, 100, Curve::Perceptual, 50);
        panel.room(52);
        assert_eq!(panel.settle(), 50);
        panel.state.set_minimum(2);
        assert_eq!(panel.settle(), 52);
    }

    #[test]
    fn home_assistants_eight_bit_echo_of_plain_auto_ends_an_adjustment() {
        for max_brightness in [100, 255, 1000, 1023, MAX, 4095] {
            let backlight = Backlight { on: true, duty: 1, max_brightness, curve: Curve::Linear };
            let state = Panel::at(25).state;
            for plain in duty_of_percent(5, max_brightness)..=max_brightness {
                let shown = plain as f64 * 255.0 / max_brightness as f64;
                for eight_bits in [shown.round_ties_even(), shown.round()] {
                    let echo = Level::Duty((eight_bits / 255.0 * max_brightness as f64).round() as u32);
                    assert_eq!(state.difference(echo, backlight.perceived(plain), &backlight), 0.0, "{plain} of {max_brightness}");
                }
            }
        }
    }

    #[test]
    fn home_assistants_next_eight_bit_level_adjusts_plain_auto() {
        let echo = |eight_bits: u32| Level::Duty((eight_bits as f64 / 255.0 * MAX as f64).round() as u32);
        for (plain, shown) in [(25, 64), (40, 102), (70, 178)] {
            for (eight_bits, effect) in [(shown - 1, "Auto (adjusted)"), (shown, "Auto"), (shown + 1, "Auto (adjusted)")] {
                let mut panel = Panel::at(plain);
                panel.request(echo(eight_bits), Phase::Set);
                assert_eq!(panel.state.effect(), effect, "{eight_bits} at {plain} %");
            }
        }
    }

    #[test]
    fn both_eight_bit_levels_around_an_exact_half_mean_plain_auto() {
        let mut panel = Panel::at(50);
        assert_eq!(panel.backlight.in_eight_bits(panel.backlight.duty), 127..=128);
        for (eight_bits, effect) in [(126, "Auto (adjusted)"), (127, "Auto"), (128, "Auto"), (129, "Auto (adjusted)")] {
            panel.request(Level::Duty((eight_bits as f64 / 255.0 * MAX as f64).round() as u32), Phase::Set);
            assert_eq!(panel.state.effect(), effect, "{eight_bits}");
        }
    }

    #[test]
    fn a_light_level_two_percent_away_from_plain_auto_adjusts_it() {
        let mut panel = Panel::at(50);
        assert!(!panel.request(Level::Duty(836), Phase::Set));
        assert!(panel.request(Level::Duty(duty_of_percent(52, MAX)), Phase::Set));
        panel.assert_adjustment(52, 50);
    }

    #[test]
    fn clearing_ramps_to_plain_auto() {
        let mut panel = Panel::at(30);
        panel.set(70);
        assert!(panel.state.clear_adjustment());
        assert_eq!(panel.reads(), (70, "Auto"));
        assert!(panel.moves());
        assert!(panel.shown() > 60);
        assert_eq!(panel.settle(), 30);
        assert!(!panel.state.clear_adjustment());
    }

    #[test]
    fn a_new_outside_auto_choice_wins_even_between_dispatch_and_apply() {
        let brightness = Brightness { shared: Arc::default() };
        let seen = brightness.outside_auto_choices();
        brightness.set_auto(false);
        assert!(!brightness.choose_auto(true, seen));
        assert!(!brightness.settings().auto);
        assert!(brightness.choose_auto(true, brightness.outside_auto_choices()));
        assert!(brightness.settings().auto);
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
    fn by_day_the_clock_follows_auto_at_seventy_percent_of_the_brightness_to_wake_to() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.set(70);
        assert_eq!(panel.dim(), 49);
        panel.state.clear_adjustment();
        assert_eq!(panel.settle(), 35);
        panel.room(70);
        assert_eq!(panel.settle(), 49);
        assert_eq!(panel.restore(), 70);
        assert!(!panel.step());
    }

    #[test]
    fn by_day_the_clock_stays_at_the_auto_minimum_unless_the_brightness_to_wake_to_is_lower() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.state.set_auto(false);
        panel.set(12);
        assert_eq!(panel.dim(), 10);
        assert_eq!(panel.restore(), 12);
        panel.set(5);
        assert_eq!(panel.dim(), 5);
        assert_eq!(panel.restore(), 5);
    }

    #[test]
    fn in_a_dark_room_the_clock_fades_to_the_auto_minimum_and_back() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.dark = true;
        assert_eq!(panel.dim(), 10);
        panel.room(70);
        assert!(!panel.step());
        assert_eq!(panel.shown(), 10);
        assert_eq!(panel.restore(), 70);
        assert!(!panel.step());
    }

    #[test]
    fn the_clock_takes_seventy_percent_of_a_fixed_brightness_by_day_and_the_auto_minimum_in_a_dark_room() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.state.set_auto(false);
        panel.set(60);
        assert_eq!(panel.dim(), 42);
        panel.dark = true;
        assert_eq!(panel.settle(), 10);
        assert_eq!(panel.dim(), 10);
        assert_eq!(panel.restore(), 60);
        assert_eq!(panel.restore(), 60);
        panel.set(5);
        assert_eq!(panel.dim(), 5);
        assert_eq!(panel.restore(), 5);
    }

    #[test]
    fn a_brightness_set_while_the_clock_shows_moves_it_by_day_and_waits_for_the_wake_in_a_dark_room() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.state.set_auto(false);
        panel.set(60);
        panel.dim();
        assert!(panel.set(40));
        assert_eq!(panel.shown(), 42);
        assert_eq!(panel.settle(), 28);
        assert_eq!(panel.restore(), 40);
        let mut dark = Panel::new(10, 80, Curve::Linear, 50);
        dark.dark = true;
        dark.dim();
        assert!(dark.set(70));
        assert_eq!(dark.reads(), (10, "Auto (adjusted)"));
        assert!(!dark.step());
        assert_eq!(dark.restore(), 70);
    }

    #[test]
    fn auto_turned_off_while_the_clock_shows_keeps_the_automatic_brightness_of_that_moment() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.dim();
        panel.room(70);
        panel.state.set_auto(false);
        panel.room(20);
        assert_eq!(panel.restore(), 70);
        let mut fixed = Panel::new(10, 80, Curve::Linear, 50);
        fixed.state.set_auto(false);
        fixed.dim();
        fixed.state.set_auto(false);
        assert_eq!(fixed.restore(), 50);
    }

    #[test]
    fn during_the_clock_home_assistant_sees_the_brightness_the_panel_will_wake_to() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.state.set_auto(false);
        panel.set(60);
        assert_eq!(panel.state.wake_duty(), None);
        panel.dim();
        assert_eq!(panel.state.wake_duty(), Some(duty_of_percent(60, MAX)));
        panel.set(40);
        assert_eq!(panel.state.wake_duty(), Some(duty_of_percent(40, MAX)));
        let mut automatic = Panel::new(10, 80, Curve::Linear, 50);
        automatic.dim();
        automatic.room(70);
        assert_eq!(automatic.state.wake_duty(), Some(duty_of_percent(70, MAX)));
    }

    #[test]
    fn the_clock_in_a_dark_room_follows_a_new_auto_minimum() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.dark = true;
        panel.dim();
        assert!(!panel.step());
        panel.state.set_minimum(20);
        assert_eq!(panel.settle(), 20);
        panel.state.set_minimum(90);
        assert_eq!(panel.settle(), 90);
        panel.restore();
        assert_eq!(panel.shown(), 90);
    }

    #[test]
    fn a_fade_eases_over_its_time_in_small_frame_steps_and_lands_on_the_target() {
        let mut panel = Panel::new(1, 100, Curve::Perceptual, 99);
        panel.dark = true;
        let started = panel.now;
        assert_eq!(panel.state.dim(&panel.backlight, true, panel.now), None);
        let mut duties = vec![panel.backlight.duty];
        while panel.state.fade.is_some() {
            panel.now += FRAME;
            panel.step();
            duties.push(panel.backlight.duty);
        }
        assert_eq!(*duties.last().unwrap(), duty_of_percent(1, MAX));
        assert!(duties.windows(2).all(|pair| pair[0] >= pair[1]), "{duties:?}");
        let frames = duties.len() - 1;
        assert_eq!(frames, FADE.as_nanos().div_ceil(FRAME.as_nanos()) as usize);
        assert!(panel.now.duration_since(started) >= FADE);
        let largest = duties.windows(2).map(|pair| pair[0] - pair[1]).max().unwrap();
        assert!(largest < MAX / 12, "{largest}");
        let first = duties[0] - duties[1];
        assert!(first * 4 < largest, "{first} {largest}");
    }

    #[test]
    fn a_fade_on_a_linear_backlight_is_even_in_perceived_brightness() {
        let mut panel = Panel::new(1, 100, Curve::Linear, 100);
        panel.dark = true;
        panel.state.dim(&panel.backlight, true, panel.now);
        panel.now += FADE / 2;
        panel.step();
        let middle = panel.backlight.perceived(panel.backlight.duty);
        let ends = (panel.perceived(100) + panel.perceived(1)) / 2.0;
        assert!((middle - ends).abs() < 0.01, "{middle} {ends}");
    }

    #[test]
    fn a_request_stops_a_fade_and_a_clock_during_a_wake_fade_keeps_its_target() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.state.set_auto(false);
        panel.dark = true;
        panel.dim();
        assert_eq!(panel.state.restored(&panel.backlight, panel.now), None);
        panel.now += FADE / 2;
        panel.step();
        assert!(panel.shown() > 10 && panel.shown() < 50, "{}", panel.shown());
        assert_eq!(panel.dim(), 10);
        assert_eq!(panel.restore(), 50);
        panel.dim();
        panel.state.restored(&panel.backlight, panel.now);
        assert_eq!(panel.state.settled_duty(&panel.backlight), duty_of_percent(50, MAX));
        assert!(panel.set(30));
        assert_eq!(panel.state.fade, None);
        assert!(!panel.step());
        assert_eq!(panel.shown(), 30);
    }

    #[test]
    fn a_fixed_brightness_equal_to_the_percent_shown_during_a_wake_fade_still_stops_it_there() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.state.set_auto(false);
        panel.dark = true;
        panel.dim();
        panel.state.restored(&panel.backlight, panel.now);
        panel.now += FADE / 2;
        panel.step();
        let shown = panel.shown();
        assert!(panel.set(shown));
        assert_eq!(panel.state.fade, None);
        assert!(!panel.step());
        assert_eq!(panel.shown(), shown);
    }

    #[test]
    fn without_light_from_the_backlight_a_change_is_written_at_once() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 50);
        panel.dark = true;
        panel.backlight.on = false;
        assert_eq!(panel.state.dim(&panel.backlight, true, panel.now), Some(duty_of_percent(10, MAX)));
        assert_eq!(panel.state.fade, None);
        assert_eq!(panel.state.dim(&panel.backlight, true, panel.now), Some(duty_of_percent(10, MAX)));
        panel.backlight.duty = duty_of_percent(10, MAX);
        assert_eq!(panel.state.restored(&panel.backlight, panel.now), Some(duty_of_percent(50, MAX)));
    }

    #[test]
    fn a_wake_from_black_jumps_to_plain_auto_without_a_ramp() {
        let mut panel = Panel::new(10, 80, Curve::Linear, 30);
        panel.backlight.on = false;
        panel.room(70);
        assert_eq!(panel.restore(), 70);
        let mut fixed = Panel::new(10, 80, Curve::Linear, 30);
        fixed.state.set_auto(false);
        assert_eq!(fixed.restore(), 30);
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
        assert!(panel.moves());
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
        panel.after(1);
        assert!(panel.moves());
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
        assert!(panel.moves());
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
    fn a_brightness_before_the_first_reading_is_kept_by_it() {
        for requested in [60, 80, 10] {
            let mut panel = Panel::before_the_first_reading(80);
            assert!(!panel.step());
            assert!(panel.set(requested));
            assert_eq!(panel.reads(), (requested, "Auto (adjusted)"));
            assert!(!panel.step());
            panel.room(20);
            assert_eq!(panel.settle(), requested);
            assert_eq!(panel.reads(), (requested, "Auto (adjusted)"));
            panel.assert_adjustment(requested, 20);
        }
    }

    #[test]
    fn the_first_reading_gives_plain_auto_to_a_request_for_its_level() {
        let mut panel = Panel::before_the_first_reading(80);
        panel.set(30);
        panel.room(30);
        assert_eq!(panel.reads(), (30, "Auto"));
    }

    #[test]
    fn plain_auto_before_the_first_reading_forgets_the_request() {
        let mut panel = Panel::before_the_first_reading(80);
        panel.set(60);
        panel.state.set_auto(true);
        assert_eq!(panel.reads(), (60, "Auto"));
        panel.room(30);
        assert_eq!(panel.settle(), 30);
        assert_eq!(panel.reads(), (30, "Auto"));
    }

    #[test]
    fn manual_before_the_first_reading_keeps_the_brightness_and_forgets_the_request() {
        let mut panel = Panel::before_the_first_reading(80);
        panel.set(60);
        panel.state.set_auto(false);
        panel.room(30);
        assert!(!panel.step());
        assert_eq!(panel.reads(), (60, "Manual"));
        panel.state.set_auto(true);
        panel.room(30);
        assert_eq!(panel.settle(), 30);
        assert_eq!(panel.reads(), (30, "Auto"));
    }

    #[test]
    fn a_request_before_the_first_reading_stays_within_the_limits() {
        let mut panel = Panel::before_the_first_reading(80);
        panel.state.set_maximum(70);
        panel.set(90);
        assert_eq!(panel.shown(), 70);
        panel.state.set_maximum(50);
        assert_eq!(panel.settle(), 50);
    }

    #[test]
    fn a_drag_over_the_first_reading_takes_its_level() {
        let mut panel = Panel::before_the_first_reading(80);
        panel.drag(60);
        panel.room(30);
        panel.after(100).end(50);
        assert_eq!(panel.settle(), 50);
        panel.assert_adjustment(50, 30);
    }

    #[test]
    fn the_automatic_level_moves_only_past_the_hysteresis() {
        let mut panel = Panel::new(1, 100, Curve::Perceptual, 50);
        panel.room(52);
        assert_eq!(panel.settle(), 50);
        panel.room(54);
        assert_eq!(panel.settle(), 54);
    }

    #[test]
    fn the_light_is_smoothed() {
        let mut panel = Panel::new(1, 100, Curve::Perceptual, 1);
        let lux = lux_of(0.14);
        panel.read(lux, false);
        let weight = 1.0 - (-SAMPLE_EVERY.as_secs_f64() / SMOOTHING_TIME).exp();
        assert!((panel.state.light.unwrap() - 0.14 * weight).abs() < 0.001);
        panel.read_for(Duration::from_secs(30), lux, false);
        assert!((panel.state.light.unwrap() - 0.14).abs() < 0.001);
        assert!(panel.settle() >= 13);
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
    fn counts_a_change_when_the_first_reading_ends_an_adjustment() {
        for (requested, changes, effect) in [(30, 1, "Auto"), (60, 0, "Auto (adjusted)")] {
            let mut panel = Panel::before_the_first_reading(80);
            panel.set(requested);
            let brightness = Brightness { shared: Arc::new(Shared { state: Mutex::new(panel.state), ..Default::default() }) };
            brightness.observe(lux_of(panel.light(30)), 0.8, false, Instant::now(), &panel.backlight);
            assert_eq!((brightness.changes(), brightness.effect()), (changes, effect));
        }
    }

    #[test]
    fn the_facts_carry_the_plain_automatic_level_frozen_during_a_drag_and_the_direction() {
        let mut panel = Panel::new(5, 90, Curve::Linear, 25);
        let facts = panel.state.facts(&panel.backlight);
        assert_eq!(facts, Facts { brightness: 25, auto: true, auto_level: Some(25), adjustment: Adjustment::None, minimum: 5, maximum: 90, curve: Curve::Linear });
        panel.drag(49);
        panel.room(64);
        let facts = panel.state.facts(&panel.backlight);
        assert_eq!((facts.brightness, facts.auto_level, facts.adjustment), (49, Some(25), Adjustment::Up));
        panel.after(100).end(16);
        let facts = panel.state.facts(&panel.backlight);
        assert_eq!((facts.brightness, facts.auto_level, facts.adjustment), (16, Some(64), Adjustment::Down));
        panel.state.set_auto(false);
        let facts = panel.state.facts(&panel.backlight);
        assert_eq!((facts.auto, facts.auto_level, facts.adjustment), (false, None, Adjustment::None));
        assert_eq!(Panel::before_the_first_reading(40).state.facts(&panel.backlight).auto_level, None);
    }

    #[test]
    fn ending_a_drag_gives_the_run_loop_back_its_ramp() {
        let mut panel = Panel::at(25);
        panel.drag(36);
        panel.room(49);
        assert!(!panel.step());
        assert!(panel.state.end_drag());
        assert!(!panel.state.end_drag());
        assert_eq!(panel.settle(), 64);
        panel.assert_adjustment(36, 25);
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

    #[test]
    fn the_brightness_to_wake_to_is_replaced_whole_and_an_unreadable_file_still_counts() {
        let directory = std::env::temp_dir().join(format!("wallview-wake-duty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("screensaver-wake-duty");
        assert_eq!(read_wake_duty(&path), None);
        write_wake_duty(&path, Some(666)).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "666\n");
        assert_eq!(read_wake_duty(&path), Some(Some(666)));
        write_wake_duty(&path, Some(83)).unwrap();
        assert_eq!(read_wake_duty(&path), Some(Some(83)));
        let names: Vec<_> = fs::read_dir(&directory).unwrap().flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(names, ["screensaver-wake-duty"]);
        for unreadable in [&b""[..], b"\n", b"garbage\n", b"-5\n", b"66 6\n", b"\xff\xfe\x00"] {
            fs::write(&path, unreadable).unwrap();
            assert_eq!(read_wake_duty(&path), Some(None), "{unreadable:?}");
        }
        write_wake_duty(&path, None).unwrap();
        assert_eq!(read_wake_duty(&path), None);
        write_wake_duty(&path, None).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    fn lit_panel(minimum: u32, maximum: u32, followed: f64) -> Panel {
        let mut panel = Panel::new(minimum, maximum, Curve::Perceptual, minimum);
        panel.state.followed = Some(followed);
        panel.state.light = Some(followed);
        panel
    }

    #[test]
    fn a_big_rise_is_followed_after_the_rise_confirmation_and_not_after_a_flash() {
        let mut panel = lit_panel(1, 100, 0.0);
        panel.read_for(Duration::from_millis(200), 12.0, false);
        panel.read(0.0, false);
        assert_eq!((panel.state.followed, panel.state.pending), (Some(0.0), None));
        panel.read_for(Duration::from_millis(300), 12.0, false);
        assert_eq!(panel.state.followed, Some(0.0));
        panel.read(12.0, false);
        assert_eq!(panel.state.followed, Some(perceived_level(12.0)));
        assert_eq!(panel.state.light, Some(perceived_level(12.0)));
    }

    #[test]
    fn a_big_fall_is_followed_only_after_the_fall_confirmation_and_the_filter_does_not_eat_it() {
        let mut panel = lit_panel(1, 100, 0.8);
        panel.read_for(FALL_CONFIRM, 3.0, false);
        assert_eq!(panel.state.followed, Some(0.8));
        assert!(panel.state.pending.is_some());
        panel.read(3.0, false);
        assert_eq!(panel.state.followed, Some(perceived_level(3.0)));
        assert!(panel.state.pending.is_none());
    }

    #[test]
    fn a_moderate_fall_waits_while_someone_is_near_and_for_the_confirmation_after_they_leave() {
        let mut panel = lit_panel(1, 100, 0.6);
        panel.read_for(Duration::from_secs(10), lux_of(0.4), true);
        assert_eq!(panel.state.followed, Some(0.6));
        panel.read_for(Duration::from_millis(2900), lux_of(0.4), false);
        assert_eq!(panel.state.followed, Some(0.6));
        panel.read(lux_of(0.4), false);
        assert!(panel.state.followed.unwrap() < 0.45);
    }

    #[test]
    fn a_moderate_fall_waits_after_a_touch() {
        let mut panel = lit_panel(1, 100, 0.6);
        panel.state.touch(panel.now);
        panel.read_for(Duration::from_millis(4800), lux_of(0.4), false);
        assert_eq!(panel.state.followed, Some(0.6));
        panel.read_for(Duration::from_millis(200), lux_of(0.4), false);
        assert!(panel.state.followed.unwrap() < 0.45);
    }

    #[test]
    fn a_light_switched_off_is_followed_even_while_someone_is_near() {
        let mut panel = lit_panel(1, 100, 0.8);
        panel.state.touch(panel.now);
        panel.read_for(FALL_CONFIRM, lux_of(0.2), true);
        assert_eq!(panel.state.followed, Some(0.8));
        panel.read(lux_of(0.2), true);
        assert!(panel.state.followed.unwrap() < 0.25);
    }

    #[test]
    fn a_few_counts_of_noise_near_darkness_never_jump() {
        let mut panel = lit_panel(1, 100, 0.0);
        for _ in 0..100 {
            for lux in [0.8, 2.4, 1.6, 0.0] {
                panel.read(lux, false);
                assert!(panel.state.pending.is_none());
            }
        }
        assert!(panel.state.followed.unwrap() < 0.1);
        let mut panel = lit_panel(1, 100, 0.0);
        panel.read_for(Duration::from_secs(1), 2.4, false);
        assert!(panel.state.followed.unwrap() < 0.06);
    }

    #[test]
    fn a_rise_right_after_a_fall_waits_for_the_reversal_confirmation() {
        let mut panel = lit_panel(1, 100, 0.8);
        panel.read_for(FALL_CONFIRM, 3.0, false);
        panel.read(3.0, false);
        assert_eq!(panel.state.followed, Some(perceived_level(3.0)));
        panel.read_for(Duration::from_secs(3), 150.0, false);
        assert_eq!(panel.state.followed, Some(perceived_level(3.0)));
        panel.read(150.0, false);
        assert_eq!(panel.state.followed, Some(perceived_level(150.0)));
        panel.read_for(BACK_OFF, 150.0, false);
        panel.read_for(FALL_CONFIRM, 3.0, false);
        panel.read(3.0, false);
        panel.read_for(BACK_OFF, 3.0, false);
        panel.read_for(Duration::from_millis(300), 150.0, false);
        assert_eq!(panel.state.followed, Some(perceived_level(3.0)));
        panel.read(150.0, false);
        assert_eq!(panel.state.followed, Some(perceived_level(150.0)));
    }

    #[test]
    fn a_slow_drift_is_filtered_and_follows_past_the_hysteresis() {
        let mut panel = lit_panel(1, 100, 0.5);
        panel.read_for(Duration::from_secs(1), lux_of(0.6), false);
        assert_eq!(panel.state.followed, Some(0.5));
        assert!(panel.state.pending.is_none());
        panel.read_for(Duration::from_secs(30), lux_of(0.6), false);
        assert!((panel.state.followed.unwrap() - 0.6).abs() < 0.05);
    }

    #[test]
    fn a_pending_change_is_dropped_after_a_gap_in_the_readings() {
        let mut panel = lit_panel(1, 100, 0.0);
        panel.read_for(Duration::from_millis(200), 12.0, false);
        assert!(panel.state.pending.is_some());
        panel.now += Duration::from_secs(2);
        panel.read(12.0, false);
        assert_eq!(panel.state.followed, Some(0.0));
        assert_eq!(panel.state.pending.map(|pending| pending.since), Some(panel.now));
    }

    #[test]
    fn the_first_reading_is_followed_at_once() {
        let mut panel = Panel::before_the_first_reading(50);
        panel.read(12.0, false);
        assert_eq!(panel.state.followed, Some(perceived_level(12.0)));
        assert!(panel.state.pending.is_none());
    }

    #[test]
    fn turning_auto_off_or_changing_a_limit_drops_a_pending_change() {
        let mut panel = lit_panel(1, 100, 0.0);
        panel.read(12.0, false);
        assert!(panel.state.pending.is_some());
        panel.state.set_maximum(90);
        assert!(panel.state.pending.is_none());
        panel.read(12.0, false);
        panel.state.set_auto(false);
        assert!(panel.state.pending.is_none());
    }

    #[test]
    fn the_motion_starts_within_a_few_frames_and_lands_exactly() {
        let mut panel = lit_panel(1, 100, 0.1);
        panel.settle();
        panel.shine(0.9);
        let mut frames = 0;
        while !panel.moves_once() {
            frames += 1;
            assert!(frames < 15);
        }
        assert_eq!(panel.settle(), 90);
        assert!(panel.state.motion.is_none());
        assert!(!panel.step());
    }

    #[test]
    fn a_rise_takes_about_two_seconds_and_a_fall_about_three_and_a_half() {
        for (from, to, low, high) in [(0.1, 0.9, 1.8, 2.0), (0.9, 0.1, 3.5, 3.8)] {
            let mut panel = lit_panel(1, 100, from);
            panel.settle();
            let start = panel.perceived_now();
            panel.shine(to);
            let goal = panel.state.ramp_goal(&panel.backlight, false).unwrap();
            let target = start + (goal - start) * 0.95;
            let began = panel.now;
            while (panel.perceived_now() - target) * (start - target).signum() > 0.0 {
                panel.now += FRAME;
                panel.step();
            }
            let seconds = (panel.now - began).as_secs_f64();
            assert!(seconds > low && seconds < high, "{seconds}");
        }
    }

    #[test]
    fn a_new_goal_keeps_the_velocity_and_an_external_write_restarts_from_rest() {
        let mut panel = lit_panel(1, 100, 0.1);
        panel.settle();
        panel.shine(0.9);
        for _ in 0..30 {
            panel.now += FRAME;
            panel.step();
        }
        let before = panel.state.motion.unwrap();
        assert!(before.velocity > 0.0);
        panel.shine(0.2);
        panel.now += FRAME;
        panel.step();
        let after = panel.state.motion.unwrap();
        assert!(after.velocity > 0.0 && after.position > before.position);
        assert_eq!(after.speed, FALL_SPEED);
        panel.backlight.duty = duty_of_percent(50, MAX);
        panel.now += FRAME;
        panel.step();
        let restarted = panel.state.motion.unwrap();
        assert!(restarted.velocity.abs() < 0.01);
        assert!((restarted.position - panel.perceived(50)).abs() < 0.002);
    }

    #[test]
    fn a_motion_without_a_goal_ends_so_that_the_loop_goes_idle() {
        let mut panel = lit_panel(1, 100, 0.1);
        panel.settle();
        panel.shine(0.9);
        panel.now += FRAME;
        panel.step();
        assert!(panel.state.moving());
        panel.state.set_auto(false);
        panel.step();
        assert!(!panel.state.moving());
    }

    #[test]
    fn the_clock_in_a_dark_room_rises_from_the_minimum_as_soon_as_a_lamp_is_on() {
        let mut panel = Panel::at(50);
        panel.dark = true;
        panel.dim();
        assert_eq!(panel.backlight.duty, duty_of_percent(5, MAX));
        panel.read_for(Duration::from_millis(300), 12.0, false);
        panel.read(12.0, false);
        assert!(panel.moves());
        assert!(panel.backlight.duty > duty_of_percent(5, MAX));
    }

    #[test]
    fn the_clock_in_a_dark_room_leaves_the_minimum_after_light_stays_on_and_returns_after_the_dark() {
        let mut panel = Panel::at(50);
        panel.dark = true;
        panel.dim();
        assert_eq!(panel.shown(), 5);
        panel.read_for(Duration::from_millis(300), 12.0, false);
        assert!(panel.state.dark_for_clock(true));
        panel.read(12.0, false);
        assert!(!panel.state.dark_for_clock(true));
        let day = panel.state.ramp_goal(&panel.backlight, true).unwrap();
        assert_eq!(duty(day, MAX, Curve::Linear), duty_of_percent(35, MAX));
        panel.read_for(Duration::from_millis(3000), 2.0, false);
        assert!(!panel.state.dark_for_clock(true));
        panel.read(2.0, false);
        assert!(panel.state.dark_for_clock(true));
        assert_eq!(panel.settle(), 5);
    }

    #[test]
    fn a_flash_or_a_reading_between_the_thresholds_does_not_light_the_clock() {
        let mut panel = Panel::at(50);
        panel.read_for(Duration::from_millis(200), 12.0, false);
        panel.read(1.0, false);
        panel.read_for(Duration::from_secs(5), 3.0, false);
        assert!(!panel.state.lit.on);
    }

    #[test]
    fn a_stale_lit_clock_is_forgotten_after_a_gap_in_the_readings() {
        let mut panel = Panel::at(50);
        panel.read_for(Duration::from_secs(1), 12.0, false);
        assert!(panel.state.lit.on);
        panel.now += Duration::from_secs(2);
        panel.dark = true;
        assert_eq!(panel.dim(), 5);
        assert!(!panel.state.lit.on);
    }
}
