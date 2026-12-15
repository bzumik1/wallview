#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tiny_skia::{FillRule, Paint, Pixmap, Stroke, Transform};

mod beam;
mod ripple;
mod split;
mod steps;
mod trace;

pub use steps::Sweeper;

use crate::analog;
use crate::paint::{rgb, Canvas};
use crate::screens::{pixel_shift, LocalTime, View};
use crate::text::Style;
use crate::voice_render::{Area, SIDE};
use crate::{svgpath, voice_screen};

pub const SWEEP_BUSY_RETRY: Duration = Duration::from_millis(4);
const ANALOG_STEP: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Minute {
    pub epoch: u64,
    pub local: LocalTime,
}

#[derive(Clone, Copy)]
pub struct WallTime(Duration);

impl WallTime {
    pub fn now() -> Self {
        Self(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default())
    }

    pub fn epoch_minute(self) -> u64 {
        self.0.as_secs() / 60
    }

    pub fn second(self) -> f32 {
        (self.0.as_millis() % 60_000) as f32 / 1000.0
    }

    pub fn until_minute(self) -> Duration {
        Duration::from_secs(60) - Duration::from_millis((self.0.as_millis() % 60_000) as u64)
    }

    pub fn local(self, zone: &str) -> Option<Minute> {
        let local = crate::local_time(zone, self.0.as_secs())?;
        Some(Minute { epoch: self.epoch_minute(), local })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ClockStyle {
    #[default]
    Digits,
    Analog,
    Beam,
    Split,
    Trace,
    Ripple,
}

impl ClockStyle {
    pub const ALL: [ClockStyle; 6] =
        [ClockStyle::Digits, ClockStyle::Analog, ClockStyle::Beam, ClockStyle::Split, ClockStyle::Trace, ClockStyle::Ripple];

    pub fn key(self) -> &'static str {
        match self {
            ClockStyle::Digits => "digits",
            ClockStyle::Analog => "analog",
            ClockStyle::Beam => "beam",
            ClockStyle::Split => "split",
            ClockStyle::Trace => "trace",
            ClockStyle::Ripple => "ripple",
        }
    }

    pub fn name(self, night: bool) -> &'static str {
        match (self, night) {
            (Self::Digits, false) => "clock",
            (Self::Digits, true) => "night clock",
            (Self::Analog, false) => "analog clock",
            (Self::Analog, true) => "night analog clock",
            (Self::Beam, false) => "beam clock",
            (Self::Beam, true) => "night beam clock",
            (Self::Split, false) => "split clock",
            (Self::Split, true) => "night split clock",
            (Self::Trace, false) => "trace clock",
            (Self::Trace, true) => "night trace clock",
            (Self::Ripple, false) => "ripple clock",
            (Self::Ripple, true) => "night ripple clock",
        }
    }

    pub fn from_key(key: &str) -> ClockStyle {
        ClockStyle::ALL.into_iter().find(|style| style.key() == key).unwrap_or_default()
    }

    pub fn start(self, base: Pixmap, time: LocalTime, minute: u64, second: f32) -> Sweeper {
        match self {
            Self::Analog => Sweeper::Analog(analog::Sweeper::new(base, time, minute, second)),
            Self::Beam | Self::Trace | Self::Ripple => Sweeper::stepped(self, base, time, minute, second),
            Self::Digits | Self::Split => unreachable!("a stationary face has no timer"),
        }
    }

    fn wall_step_ms(self) -> Option<u64> {
        match self {
            Self::Beam => Some(beam::STEP_MS),
            Self::Trace | Self::Ripple => Some(1000),
            Self::Analog | Self::Digits | Self::Split => None,
        }
    }

    pub fn ready_after_commit(self, now: Instant, previous: Option<Instant>) -> Instant {
        if self == Self::Analog {
            (previous.unwrap_or(now) + ANALOG_STEP).max(now)
        } else {
            now
        }
    }

    pub fn sweeps(self, night: bool) -> bool {
        !night && (self == Self::Analog || self.wall_step_ms().is_some())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Reading {
    hour: u32,
    minute: u32,
    period: Option<&'static str>,
}

impl Reading {
    fn new(time: LocalTime, twelve_hour: bool) -> Self {
        let hour = if twelve_hour { (time.hour + 11) % 12 + 1 } else { time.hour };
        let period = twelve_hour.then_some(if time.hour < 12 { "AM" } else { "PM" });
        Self { hour, minute: time.minute, period }
    }
}

pub fn draw(canvas: &mut Canvas, view: &View, style: ClockStyle, night: bool, twelve_hour: bool) {
    let Some(time) = view.time else {
        return;
    };
    let (x, y) = pixel_shift(time);
    canvas.shift(x, y);
    let centre = (240 + x, 240 + y);
    match style {
        ClockStyle::Ripple => ripple::dial(&mut canvas.pixmap, time, centre, night),
        ClockStyle::Trace => trace::draw(canvas, view.strings, time, Reading::new(time, twelve_hour), centre, night),
        ClockStyle::Beam => beam::dial(canvas, time, centre, night),
        ClockStyle::Split => split::draw(canvas, Reading::new(time, twelve_hour), centre, night),
        _ => unreachable!("the face has its own drawing function"),
    }
    canvas.shift(0, 0);
    voice_screen::badge_over_clock(canvas, view.overlay, night);
    if let Some(second) = time.second.filter(|_| style.sweeps(night)) {
        steps::initial(style, &mut canvas.pixmap, centre, second as f32);
    }
}

type Centre = (i32, i32);

fn solid(color: u32) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(rgb(color));
    paint
}

fn label(canvas: &mut Canvas, text: &str, style: &Style, x: f32, y: f32, color: u32) {
    if let Some(ink) = canvas.fonts.ink_box(text, style) {
        canvas.pixel_text(text, style, x - ink.left - ink.width() / 2.0, y - ink.top - ink.height() / 2.0, rgb(color));
    }
}

fn hand(pixmap: &mut Pixmap, centre: Centre, degrees: f32, data: &str, color: u32, edge: Option<(u32, f32)>) {
    let path = svgpath::parse(data).expect("a clock hand");
    let transform = Transform::from_translate(centre.0 as f32, centre.1 as f32).pre_rotate(degrees);
    if let Some((outline, width)) = edge {
        pixmap.stroke_path(&path, &solid(outline), &Stroke { width, ..Stroke::default() }, transform, None);
    }
    pixmap.fill_path(&path, &solid(color), FillRule::Winding, transform, None);
}

fn capsule(pixmap: &mut Pixmap, area: Area, a: (f32, f32), b: (f32, f32), radius: f32, color: u32) {
    let (u, v) = (b.0 - a.0, b.1 - a.1);
    let inverse = 1.0 / (u * u + v * v);
    let ink = [(color >> 16) as u8, (color >> 8) as u8, color as u8];
    let pixels = pixmap.data_mut().as_chunks_mut::<4>().0;
    for y in area.top..area.bottom {
        for x in area.left..area.right {
            let (dx, dy) = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
            let t = ((dx * u + dy * v) * inverse).clamp(0.0, 1.0);
            let distance = ((dx - u * t).powi(2) + (dy - v * t).powi(2)).sqrt();
            let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
            let pixel = &mut pixels[y * SIDE + x];
            for (out, channel) in pixel.iter_mut().zip(ink) {
                *out = (*out as f32 + coverage * (channel as f32 - *out as f32) + 0.5) as u8;
            }
        }
    }
}

fn until_step(elapsed: Duration, period_ms: u64) -> Duration {
    let period = period_ms * 1_000_000;
    Duration::from_nanos(period - (elapsed.as_nanos() % period as u128) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analog_keeps_its_anchor_and_stepped_faces_wake_on_wall_clock_boundaries() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(ClockStyle::Analog.ready_after_commit(start, None), start + ms(50));
        assert_eq!(ClockStyle::Analog.ready_after_commit(start + ms(8), Some(start)), start + ms(50));
        assert_eq!(ClockStyle::Analog.ready_after_commit(start + ms(68), Some(start)), start + ms(68));
        assert_eq!(ClockStyle::Trace.wall_step_ms(), Some(1000));
        assert_eq!(ClockStyle::Ripple.wall_step_ms(), Some(1000));
        assert_eq!(ClockStyle::Beam.wall_step_ms(), Some(80));
        assert_eq!(until_step(ms(59_999), 1000), ms(1));
        assert_eq!(until_step(ms(60_000) - Duration::from_nanos(1), 1000), Duration::from_nanos(1));
        assert_eq!(until_step(ms(60_000), 1000), ms(1000));
        assert_eq!(until_step(ms(60_012), 1000), ms(988));
        assert_eq!(until_step(ms(12_723), 80), ms(77));
        assert_eq!(until_step(ms(59_999), 80), ms(1));
    }

    #[test]
    fn every_style_is_found_by_its_key() {
        for style in ClockStyle::ALL {
            assert_eq!(ClockStyle::from_key(style.key()), style);
        }
    }

    #[test]
    fn an_unknown_key_is_the_digits() {
        assert_eq!(ClockStyle::from_key("roman"), ClockStyle::Digits);
        assert_eq!(ClockStyle::from_key(""), ClockStyle::Digits);
        assert_eq!(ClockStyle::default(), ClockStyle::Digits);
    }

    #[test]
    fn digital_clocks_distinguish_midnight_and_noon_in_both_hour_cycles() {
        for hour in 0..24 {
            let time = LocalTime { hour, minute: 5, weekday: 0, month: 0, day: 1, second: None };
            let twelve = Reading::new(time, true);
            assert_eq!(
                twelve.hour,
                match hour {
                    0 => 12,
                    1..=12 => hour,
                    _ => hour - 12,
                }
            );
            assert_eq!(twelve.period, Some(if hour < 12 { "AM" } else { "PM" }));
            assert_eq!(Reading::new(time, false), Reading { hour, minute: 5, period: None });
        }
    }

    #[test]
    fn motion_is_day_only() {
        assert!(ClockStyle::Analog.sweeps(false));
        assert!(!ClockStyle::Analog.sweeps(true));
        assert!(!ClockStyle::Digits.sweeps(false));
        assert!(!ClockStyle::Digits.sweeps(true));
        assert!(ClockStyle::Beam.sweeps(false));
        assert!(ClockStyle::Trace.sweeps(false));
        assert!(ClockStyle::Ripple.sweeps(false));
        assert!(!ClockStyle::Split.sweeps(false));
        assert!(ClockStyle::ALL.iter().all(|style| !style.sweeps(true)));
    }
}
