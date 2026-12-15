use std::f32::consts::TAU;
use std::sync::OnceLock;

use tiny_skia::{FillRule, Path, PathBuilder, Pixmap, Stroke, Transform};

use super::{capsule, hand, solid, Centre};
use crate::analog::hand_angles;
use crate::paint::rgb;
use crate::screens::{LocalTime, PRIMARY};
use crate::voice_render::Area;

const HOUR: &str = "M-14 0 L-20 -79 C-21 -98 -16 -110 0 -110 C16 -110 21 -98 20 -79 L14 0 Z";
const MINUTE: &str = "M-13 0 L-8 -169 C-8 -174 -6 -177 -2 -177 L2 -177 C6 -177 8 -174 8 -169 L13 0 Z";
const ICE: u32 = 0xE9F5FF;

fn radius(angle: f32) -> f32 {
    let (sin, cos) = angle.sin_cos();
    let power = 2.95;
    (215.0 + 8.0 * (angle * 8.0).cos()) / (sin.abs().powf(power) + cos.abs().powf(power)).powf(1.0 / power)
}

fn outline() -> &'static Path {
    static SHAPE: OnceLock<Path> = OnceLock::new();
    SHAPE.get_or_init(|| {
        let mut path = PathBuilder::new();
        path.move_to(0.0, -radius(0.0));
        for i in 1..360 {
            let angle = i as f32 * TAU / 360.0;
            let (sin, cos) = angle.sin_cos();
            let r = radius(angle);
            path.line_to(r * sin, -r * cos);
        }
        path.close();
        path.finish().unwrap()
    })
}

pub(super) fn dial(pixmap: &mut Pixmap, time: LocalTime, centre: Centre, night: bool) {
    let transform = Transform::from_translate(centre.0 as f32, centre.1 as f32);
    let (field, hour, minute) = if night {
        pixmap.fill(rgb(0));
        pixmap.stroke_path(outline(), &solid(0x354C68), &Stroke { width: 3.0, ..Stroke::default() }, transform, None);
        (0, 0x5E7695, 0x95A6BE)
    } else {
        pixmap.fill(rgb(0x081A35));
        pixmap.fill_path(outline(), &solid(PRIMARY), FillRule::Winding, transform, None);
        (PRIMARY, 0x061A3C, ICE)
    };
    let angles = hand_angles(time.hour, time.minute);
    hand(pixmap, centre, angles.1, MINUTE, minute, None);
    hand(pixmap, centre, angles.0, HOUR, hour, Some((field, 6.0)));
    for (r, color) in [(25.0, field), (21.0, hour)].into_iter().chain(night.then_some((12.0, field))) {
        let circle = PathBuilder::from_circle(0.0, 0.0, r).unwrap();
        pixmap.fill_path(&circle, &solid(color), FillRule::Winding, transform, None);
    }
}

pub(super) fn pivot(centre: Centre) -> Area {
    Area::around(centre.0 - 19, centre.1 - 19, 38, 38)
}

pub(super) fn seconds(pixmap: &mut Pixmap, centre: Centre, second: usize) {
    let (sin, cos) = (TAU * second as f32 / 60.0).sin_cos();
    let point = |r: f32| (centre.0 as f32 + sin * r, centre.1 as f32 - cos * r);
    capsule(pixmap, pivot(centre), point(6.0), point(16.0), 2.5, ICE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::SIZE;

    #[test]
    fn eight_equal_waves_clear_the_frame_and_the_minute_hand() {
        for i in 0..360 {
            let angle = (i as f32).to_radians();
            let (sin, cos) = angle.sin_cos();
            let r = radius(angle);
            assert!(r > 200.0 && r * sin.abs().max(cos.abs()) < 224.0);
            assert!((r - radius(angle + TAU / 4.0)).abs() < 0.001);
        }
    }

    #[test]
    fn both_hands_remain_visible_when_they_overlap() {
        for night in [false, true] {
            for (hour, minute) in [(0, 0), (12, 0), (3, 16), (6, 32), (10, 10), (3, 15), (6, 30)] {
                let time = LocalTime { hour, minute, weekday: 0, month: 0, day: 1, second: None };
                let mut pixmap = Pixmap::new(SIZE, SIZE).unwrap();
                dial(&mut pixmap, time, (240, 240), night);
                let pixel = |degrees: f32, distance: f32| {
                    let (sin, cos) = degrees.to_radians().sin_cos();
                    let x = (240.0 + distance * sin) as u32;
                    let y = (240.0 - distance * cos) as u32;
                    pixmap.pixel(x, y).unwrap().demultiply().red()
                };
                let angles = hand_angles(hour, minute);
                assert_eq!(pixel(angles.0, 80.0), if night { 0x5E } else { 6 });
                assert_eq!(pixel(angles.1, 150.0), if night { 0x95 } else { 0xE9 });
            }
        }
    }
}
