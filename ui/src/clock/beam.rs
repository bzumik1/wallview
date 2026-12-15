use std::f32::consts::TAU;
use std::sync::OnceLock;

use tiny_skia::{FillRule, LineCap, PathBuilder, Pixmap, Stroke, Transform};

use super::{hand, label, solid, Centre};
use crate::analog::hand_angles;
use crate::damage::{Damage, BAND};
use crate::paint::{rgb, rounded_rect_path, Canvas};
use crate::screens::LocalTime;
use crate::text::{Style, Weight};
use crate::voice_render::{Area, SIDE};

pub(super) const STEP_MS: u64 = 80;
pub(super) const STEPS: usize = 60_000 / STEP_MS as usize;
const TRAIL: usize = STEPS / 10;
const GROUND: u32 = 0x061E45;
const HOUR: &str = "M-15 3 L-13 -72 C-12 -79 -11 -81 -7 -87 L-3 -93 C-1 -96 1 -96 3 -93 L7 -87 C11 -81 12 -79 13 -72 L15 3 Z";
const MINUTE: &str = "M-9 2 L-5.5 -150 C-5 -154 -3 -157 0 -161 C3 -157 5 -154 5.5 -150 L9 2 Z";

fn radius(sin: f32, cos: f32) -> f32 {
    let (x, y) = (sin.abs(), cos.abs());
    let t = 219.0 / x.max(y);
    let b = 164.0;
    if x.min(y) * t <= b {
        t
    } else {
        b * (x + y) + (55.0_f32.powi(2) - b * b * (x - y).powi(2)).sqrt()
    }
}

pub(super) fn dial(canvas: &mut Canvas, time: LocalTime, centre: Centre, night: bool) {
    let (hour, minute, ticks, numbers, edge) =
        if night { (0x577697, 0x86A0BF, 0x31517A, 0x57799F, 0) } else { (0xCDE8FF, 0xE5F4FF, 0x77B4F2, 0xC3E2FF, GROUND) };
    canvas.pixmap.fill(if night { rgb(0) } else { tiny_skia::Color::TRANSPARENT });
    let style = Style::new(Weight::Medium, 21.0, 24.0).tabular(0.0);
    for i in 1..=60 {
        let degrees = i as f32 * 6.0;
        let (sin, cos) = degrees.to_radians().sin_cos();
        let r = radius(sin, cos);
        let (outer, inner, width, color) = if i % 5 == 0 {
            label(canvas, &format!("{i:02}"), &style, 240.0 + sin * (r - 10.0), 240.0 - cos * (r - 10.0), numbers);
            (r - 39.0, r - 83.0, 4.0, if night { ticks } else { hour })
        } else if night {
            continue;
        } else {
            (r, r - 20.0, 2.5, ticks)
        };
        let mut path = PathBuilder::new();
        path.move_to(0.0, -outer);
        path.line_to(0.0, -inner);
        let transform = Transform::from_translate(centre.0 as f32, centre.1 as f32).pre_rotate(degrees);
        let stroke = Stroke { width, line_cap: LineCap::Round, ..Stroke::default() };
        canvas.pixmap.stroke_path(&path.finish().unwrap(), &solid(color), &stroke, transform, None);
    }
    let angles = hand_angles(time.hour, time.minute);
    hand(&mut canvas.pixmap, centre, angles.0, HOUR, hour, Some((edge, 5.0)));
    hand(&mut canvas.pixmap, centre, angles.1, MINUTE, minute, Some((edge, 5.0)));
    for (r, color) in [(16.0, hour), (8.0, edge)] {
        let path = rounded_rect_path(centre.0 as f32 - r, centre.1 as f32 - r, 2.0 * r, 2.0 * r, r * 0.625).unwrap();
        canvas.pixmap.fill_path(&path, &solid(color), FillRule::Winding, Transform::identity(), None);
    }
}

fn direction(step: usize) -> (f32, f32) {
    (step as f32 * TAU / STEPS as f32).sin_cos()
}

fn extent(centre: Centre, step: usize, damage: &mut Damage) {
    let (x, y) = (centre.0 as f32, centre.1 as f32);
    let end = |i| {
        let (sin, cos) = direction(i);
        (x + 370.0 * sin, y - 370.0 * cos)
    };
    let a = end(step);
    let b = end((step + STEPS - TRAIL) % STEPS);
    for (index, band) in damage.0.iter_mut().enumerate() {
        let top = (index * BAND) as f32;
        let (lo, hi) = (top - 2.0, top + BAND as f32 + 2.0);
        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
        for (start, end) in [((x, y), a), (a, b), (b, (x, y))] {
            if start.1 >= lo && start.1 <= hi {
                left = left.min(start.0);
                right = right.max(start.0);
            }
            for cut in [lo, hi] {
                if (start.1 < cut) != (end.1 < cut) {
                    let u = (cut - start.1) / (end.1 - start.1);
                    let edge = start.0 + (end.0 - start.0) * u;
                    left = left.min(edge);
                    right = right.max(edge);
                }
            }
        }
        if left <= right {
            let from = left.floor() as i32 - 2;
            *band = band.union(Area::around(from, top as i32, right.ceil() as i32 + 2 - from, BAND as i32));
        }
    }
}

pub(super) fn damage(centre: Centre, old: usize, new: usize) -> Damage {
    let mut damage = Damage::empty();
    extent(centre, old, &mut damage);
    extent(centre, new, &mut damage);
    damage
}

const PAD: usize = 2;
const WIDTH: usize = SIDE + PAD * 2;

fn angles() -> &'static [u16] {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut bins = vec![0; WIDTH * WIDTH];
        let half = WIDTH / 2;
        for y in 0..half {
            for x in 0..half {
                let angle = (x as f32 + 0.5).atan2(y as f32 + 0.5);
                let bin = (angle * STEPS as f32 / TAU) as u16;
                let top = (half - 1 - y) * WIDTH;
                let bottom = (half + y) * WIDTH;
                bins[top + half + x] = bin;
                bins[top + half - 1 - x] = STEPS as u16 - 1 - bin;
                bins[bottom + half + x] = STEPS as u16 / 2 - 1 - bin;
                bins[bottom + half - 1 - x] = STEPS as u16 / 2 + bin;
            }
        }
        bins
    })
}

fn palette() -> [[u8; 4]; 26] {
    std::array::from_fn(|level| {
        let channel = |a: usize, b: usize| (a + ((b - a) * level + 12) / 25) as u8;
        [channel(6, 10), channel(30, 107), channel(69, 204), 255]
    })
}

pub(super) fn light(live: &mut Pixmap, centre: Centre, step: usize, damage: &Damage) {
    let bins = angles();
    let colors = palette();
    let (sin, cos) = direction(step);
    let reach = radius(sin, cos) - 31.0;
    let pixels = live.data_mut().as_chunks_mut::<4>().0;
    let (cx, cy) = (centre.0 as usize, centre.1 as usize);
    for area in damage.areas() {
        for y in area.top..area.bottom {
            let row = (y + WIDTH / 2 - cy) * WIDTH + WIDTH / 2 - cx;
            let dy = cy as f32 - y as f32 - 0.5;
            let source = &bins[row + area.left..row + area.right];
            let line = &mut pixels[y * SIDE + area.left..y * SIDE + area.right];
            for (i, (pixel, &bin)) in line.iter_mut().zip(source).enumerate() {
                if pixel[3] == 255 {
                    continue;
                }
                let age = (step + STEPS - 1 - bin as usize) % STEPS;
                let mut background = if age < TRAIL { colors[25 - age / 3] } else { colors[0] };
                if !(16..STEPS - 16).contains(&age) {
                    let dx = (area.left + i) as f32 + 0.5 - cx as f32;
                    let across = (dx * cos - dy * sin).abs();
                    let along = dx * sin + dy * cos;
                    let coverage = (1.8 - across).min(reach + 0.5 - along).clamp(0.0, 1.0);
                    if coverage > 0.0 {
                        for (out, color) in background.iter_mut().zip([137.0, 199.0, 255.0]) {
                            *out = (*out as f32 + coverage * (color - *out as f32) + 0.5) as u8;
                        }
                    }
                }
                let opacity = pixel[3];
                if opacity == 0 {
                    *pixel = background;
                } else {
                    for (out, back) in pixel.iter_mut().zip(background) {
                        *out += ((u16::from(back) * u16::from(255 - opacity) + 127) / 255) as u8;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_quadrant_tracks_the_clockwise_angle_from_twelve() {
        let mid = WIDTH as f64 / 2.0;
        for (i, bin) in angles().iter().enumerate() {
            let dx = (i % WIDTH) as f64 + 0.5 - mid;
            let dy = mid - (i / WIDTH) as f64 - 0.5;
            let phase = dx.atan2(dy).rem_euclid(std::f64::consts::TAU) * STEPS as f64 / std::f64::consts::TAU;
            assert!((phase - (*bin as f64 + 0.5)).abs() <= 0.5001);
        }
    }

    #[test]
    fn scale_follows_a_square_with_rounded_corners() {
        assert_eq!(radius(0.0, 1.0), 219.0);
        for i in 0..STEPS {
            let (s, c) = direction(i);
            let r = radius(s, c);
            assert!((219.0..288.0).contains(&r));
            assert_eq!(radius(-c, s), r);
            assert!(s.abs().max(c.abs()) * r <= 219.01);
        }
    }

    #[test]
    fn damage_stays_local_for_a_whole_revolution() {
        for step in 0..STEPS {
            let bounds = damage((242, 238), step, (step + 1) % STEPS);
            let area: usize = bounds.areas().map(|area| area.width() * area.height()).sum();
            assert!(area < 40_000, "{step} touched {area} pixels");
        }
    }
}
