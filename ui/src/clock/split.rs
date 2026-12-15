use tiny_skia::{FillRule, Pixmap, Rect, Stroke, Transform};

use super::{label, solid, Centre, Reading};
use crate::paint::{rgb, rounded_rect_path, Canvas};
use crate::screens::{NIGHT_TEXT, NIGHT_TEXT_AMBIENT, PRIMARY};
use crate::svgpath;
use crate::text::{Style, Weight};

const DIGITS: [&str; 10] = [
    "M0 -124 C26 -124 33 -109 33 -77 L33 77 C33 109 26 124 0 124 C-26 124 -33 109 -33 77 L-33 -77 C-33 -109 -26 -124 0 -124Z",
    "M-8 -134 H14 V123 H-8 V-97 L-29 -77 L-40 -94 Z M-36.5 112 H40.5 V134 H-36.5 Z",
    "M-33 -68 L-33 -80 C-33 -110 -21 -124 0 -124 C24 -124 33 -106 33 -82 L33 -62 C33 -36 24 -14 11 8 L-15 54 C-28 77 -33 91 -33 123 L44 123",
    "M-33 -82 C-33 -108 -23 -124 0 -124 C24 -124 32 -105 32 -80 L32 -48 C32 -17 22 -2 -1 -2 L-15 -2 M-1 -2 C25 -2 33 11 33 43 L33 79 C33 109 21 124 0 124 C-23 124 -33 107 -33 77",
    "M19 136 L19 -123 L11 -123 L-34 38 L-34 48 L44 48",
    "M42 -123 L-29 -123 L-32 3 M-32 -8 C-20 -17 -11 -26 6 -26 C25 -26 33 -10 33 15 L33 78 C33 111 19 124 0 124 C-22 124 -33 106 -33 78",
    "M30 -81 C30 -110 21 -124 0 -124 C-24 -124 -33 -103 -33 -76 L-33 78 C-33 108 -22 124 0 124 C23 124 33 107 33 78 L33 33 C33 6 22 -9 0 -9 C-19 -9 -33 6 -33 30",
    "M-44 -123 L32 -123 L32 -112 C32 -57 -17 -11 -17 91 L-17 136",
    "M0 -5 C27 -5 32 -19 32 -46 L32 -83 C32 -108 22 -124 0 -124 C-22 -124 -32 -108 -32 -83 L-32 -46 C-32 -19 -27 -5 0 -5 C-27 -5 -33 10 -33 39 L-33 80 C-33 110 -23 124 0 124 C23 124 33 110 33 80 L33 39 C33 10 27 -5 0 -5Z",
    "M-31 81 C-31 110 -21 124 0 124 C24 124 33 103 33 76 L33 -78 C33 -108 22 -124 0 -124 C-23 -124 -33 -107 -33 -78 L-33 -33 C-33 -6 -22 9 0 9 C19 9 33 -6 33 -30",
];

const NIGHT_ONE: &str = "M-5 -131 H11 V123 H-5 V-97 L-29 -77 L-40 -94 Z M-36.5 115 H40.5 V131 H-36.5 Z";

fn digit(pixmap: &mut Pixmap, value: u32, x: i32, y: i32, color: u32, night: bool) {
    let source = if night && value == 1 { NIGHT_ONE } else { DIGITS[value as usize] };
    let path = svgpath::parse(source).expect("a digit");
    let transform = Transform::from_translate(x as f32, y as f32);
    let paint = solid(color);
    if value == 1 {
        pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
        return;
    }
    let stroke = Stroke { width: if night { 16.0 } else { 22.0 }, ..Stroke::default() };
    pixmap.stroke_path(&path, &paint, &stroke, transform, None);
    if value == 5 {
        let shoulder = if night { "M-40 3 H-32 L-24 -2 L-19 -22 L-31 -13 Z" } else { "M-43 3 H-32 L-21 -2 L-19 -22 L-31 -13 Z" };
        let path = svgpath::parse(shoulder).unwrap();
        pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
    }
}

fn positions(time: Reading) -> [(Option<u32>, i32); 4] {
    let pair = time.hour >= 10;
    [
        (pair.then_some(time.hour / 10), -174),
        (Some(time.hour % 10), if pair { -66 } else { -120 }),
        (Some(time.minute / 10), 66),
        (Some(time.minute % 10), 174),
    ]
}

pub(super) fn draw(canvas: &mut Canvas, time: Reading, centre: Centre, night: bool) {
    let (cx, cy) = centre;
    let (hour, minute) = if night {
        canvas.pixmap.fill(rgb(0));
        let seam = rounded_rect_path(cx as f32 - 1.0, cy as f32 - 136.0, 2.0, 272.0, 1.0).unwrap();
        canvas.pixmap.fill_path(&seam, &solid(0x243550), FillRule::Winding, Transform::identity(), None);
        (NIGHT_TEXT_AMBIENT, NIGHT_TEXT)
    } else {
        canvas.pixmap.fill(rgb(0x071B38));
        let half = Rect::from_xywh(0.0, 0.0, cx as f32, 480.0).unwrap();
        canvas.pixmap.fill_rect(half, &solid(PRIMARY), Transform::identity(), None);
        (0x061934, 0x9DD4FF)
    };
    for (number, dx) in positions(time) {
        if let Some(value) = number {
            digit(&mut canvas.pixmap, value, cx + dx, cy, if dx < 0 { hour } else { minute }, night);
        }
    }
    if let Some(period) = time.period {
        label(canvas, period, &Style::new(Weight::SemiBold, 25.0, 28.0), 120.0, 426.0, hour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_hour_is_centred_and_minutes_always_have_two_places() {
        for hour in 0..24 {
            let slots = positions(Reading { hour, minute: 5, period: None });
            assert_eq!(slots[0].0.is_some(), hour >= 10);
            assert_eq!(slots[1], (Some(hour % 10), if hour < 10 { -120 } else { -66 }));
            assert_eq!(slots[2..], [(Some(0), 66), (Some(5), 174)]);
        }
    }

    #[test]
    fn each_stroked_digit_fits_its_cell_in_both_weights() {
        for night in [false, true] {
            for value in 0..10 {
                let mut pixmap = Pixmap::new(108, 290).unwrap();
                digit(&mut pixmap, value, 54, 145, 0xFFFFFF, night);
                let mut ink = 0;
                for (i, pixel) in pixmap.pixels().iter().enumerate() {
                    if pixel.alpha() > 0 {
                        assert!((8..100).contains(&(i % 108)) && (7..283).contains(&(i / 108)), "digit {value}, pixel {i}");
                        ink += 1;
                    }
                }
                assert!(ink > 3000);
            }
        }
    }
}
