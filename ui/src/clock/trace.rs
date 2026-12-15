use tiny_skia::{FillRule, PathBuilder, Pixmap, Transform};

use super::{capsule, label, solid, Centre, Reading};
use crate::damage::Damage;
use crate::paint::{rgb, Canvas};
use crate::screens::{LocalTime, NIGHT_TEXT_AMBIENT, TEXT};
use crate::strings::Strings;
use crate::text::{spans, Style, Weight};
use crate::voice_render::Area;

const AMBER: u32 = 0xFFB967;
const HEIGHT: f32 = 97.0;
const ADVANCE: f32 = 0.84 * HEIGHT;

fn date(strings: &Strings, time: LocalTime, period: Option<&str>) -> String {
    let day = time.day.to_string();
    let values = [("weekday", strings.weekdays[time.weekday]), ("day", &day), ("month", strings.months[time.month])];
    let mut text: String = spans(strings.date, &values).into_iter().map(|s| s.text.to_uppercase()).collect();
    if let Some(period) = period {
        text.push_str(" · ");
        text.push_str(period);
    }
    text
}

pub(super) fn draw(canvas: &mut Canvas, strings: &Strings, time: LocalTime, reading: Reading, centre: Centre, night: bool) {
    canvas.pixmap.fill(rgb(0));
    let color = if night { NIGHT_TEXT_AMBIENT } else { TEXT };
    let weight = if night { Weight::Regular } else { Weight::Medium };
    let style = Style::new(weight, HEIGHT / 0.72754, 140.0).tabular(0.0);
    let hour = reading.hour.to_string();
    let minute = format!("{:02}", reading.minute);
    let shift = if hour.len() == 1 { -ADVANCE / 2.0 } else { 0.0 };
    for (sign, digits) in [(-1.0, hour.as_str()), (1.0, minute.as_str())] {
        for (i, ch) in digits.chars().enumerate() {
            let index = if sign < 0.0 { digits.len() - 1 - i } else { i };
            let dx = HEIGHT * 0.395 / 2.0 + (index as f32 + 0.5) * ADVANCE;
            label(canvas, &ch.to_string(), &style, 240.0 + shift + sign * dx, 224.0, color);
        }
    }
    let radius = HEIGHT * if night { 0.07 } else { 0.08 };
    for sign in [-1.0, 1.0] {
        let y = centre.1 as f32 - 16.0 + HEIGHT * (0.213 * sign + 0.018);
        let point = PathBuilder::from_circle(centre.0 as f32 + shift, y, radius).unwrap();
        canvas.pixmap.fill_path(&point, &solid(color), FillRule::Winding, Transform::identity(), None);
    }
    let text = date(strings, time, reading.period);
    let style = |factor| Style { tracking: 0.65 * factor, ..Style::new(Weight::Medium, 23.0 * factor, 28.0) };
    let width = canvas.fonts.ink_box(&text, &style(1.0)).unwrap().width();
    let scale = (352.0 / width).min(1.0);
    if scale < 0.75 {
        canvas.clipped.push(text.clone());
    }
    label(canvas, &text, &style(scale), 240.0, 321.0, if night { NIGHT_TEXT_AMBIENT } else { AMBER });
}

fn mark(centre: Centre, i: usize) -> (Area, (f32, f32), (f32, f32)) {
    let offset = i as i32 % 15 - 7;
    let length = if offset % 5 == 0 { 23.0 } else { 14.0 };
    let x = offset as f32 * 26.0;
    let y = -218.0 + (offset * offset) as f32 * 0.245;
    let point = |x: f32, y: f32| {
        let (u, v) = match i / 15 {
            0 => (x, y),
            1 => (-y, x),
            2 => (-x, -y),
            _ => (y, -x),
        };
        (centre.0 as f32 + u, centre.1 as f32 + v)
    };
    let a = point(x, y);
    let b = point(x * 0.955, y + length);
    let left = a.0.min(b.0).floor() as i32 - 4;
    let top = a.1.min(b.1).floor() as i32 - 4;
    let right = a.0.max(b.0).ceil() as i32 + 4;
    let bottom = a.1.max(b.1).ceil() as i32 + 4;
    (Area::around(left, top, right - left, bottom - top), a, b)
}

pub(super) fn damage(centre: Centre, old: usize, new: usize) -> Damage {
    let mut changed = Damage::empty();
    for i in old.min(new)..=old.max(new) {
        let edge = &mut changed.0[i / 15];
        *edge = edge.union(mark(centre, i).0);
    }
    changed
}

pub(super) fn ticks(pixmap: &mut Pixmap, centre: Centre, phase: usize, damage: &Damage) {
    for i in 0..60 {
        let (area, a, b) = mark(centre, i);
        let edge = damage.0[i / 15];
        if damage.0[0] != Area::WHOLE
            && (edge.left > area.left || edge.right < area.right || edge.top > area.top || edge.bottom < area.bottom)
        {
            continue;
        }
        let color = match i.cmp(&phase) {
            std::cmp::Ordering::Less => AMBER,
            std::cmp::Ordering::Equal => TEXT,
            std::cmp::Ordering::Greater => 0x393C42,
        };
        capsule(pixmap, area, a, b, 4.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::Language;

    #[test]
    fn trace_bows_towards_the_corners_and_tilts_inwards() {
        let centre = (240, 240);
        let (_, a, b) = mark(centre, 7);
        assert_eq!((a, b), ((240.0, 22.0), (240.0, 45.0)));
        let (_, left, inner) = mark(centre, 0);
        let (_, right, opposite) = mark(centre, 14);
        assert!(left.1 > a.1 + 11.0 && left.0 < inner.0);
        assert_eq!(left.1, right.1);
        assert_eq!(inner.0 + opposite.0, 480.0);
    }

    #[test]
    fn four_distinct_quarters_leave_the_badge_free() {
        for i in 0..60 {
            let (area, _, _) = mark((242, 238), i);
            assert!(area.right < 432 || area.top > 48);
            assert!((8..=17).contains(&area.width().min(area.height())));
            assert!(area.width().max(area.height()) <= 35);
        }
        for last in [14, 29, 44] {
            assert_eq!(damage((240, 240), last, last + 1).areas().count(), 2);
        }
    }

    #[test]
    fn a_month_jump_with_the_same_day_and_time_changes_the_localised_date() {
        let november = LocalTime { hour: 10, minute: 5, weekday: 6, day: 15, month: 10, second: None };
        let december = LocalTime { month: 11, weekday: 1, ..november };
        for (strings, first, second) in [
            (Language::from_code("cs").unwrap().strings(), "NEDĚLE 15. LISTOPADU", "ÚTERÝ 15. PROSINCE"),
            (Language::ENGLISH.strings(), "SUNDAY, 15 NOVEMBER", "TUESDAY, 15 DECEMBER"),
        ] {
            for (time, expected) in [(november, first), (december, second), (november, first)] {
                assert_eq!(date(strings, time, None).replace('\u{a0}', " "), expected);
            }
        }
    }

    #[test]
    fn midnight_switches_the_date_and_the_period_together() {
        let cs = Language::from_code("cs").unwrap().strings();
        let before = LocalTime { hour: 23, minute: 59, weekday: 2, day: 30, month: 11, second: Some(59) };
        let after = LocalTime { hour: 0, minute: 0, weekday: 3, day: 31, month: 11, second: Some(0) };
        let formatted = |t| date(cs, t, Reading::new(t, true).period).replace('\u{a0}', " ");
        assert_eq!(formatted(before), "STŘEDA 30. PROSINCE · PM");
        assert_eq!(formatted(after), "ČTVRTEK 31. PROSINCE · AM");
    }
}
