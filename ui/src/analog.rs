#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::paint::{rgb, rounded_rect_path, Canvas, SIZE};
use crate::screens::{pixel_shift, LocalTime, View, NIGHT_BACKGROUND, NIGHT_TEXT, NIGHT_TEXT_AMBIENT, PRIMARY, SURFACE, TEXT};
use crate::strings::Strings;
use crate::text::{spans, Style, Weight};
use crate::voice_render::{Area, BUFFER_BYTES, SIDE};
use crate::voice_screen;

pub const CENTRE: f32 = SIDE as f32 / 2.0;
const NUMERAL_SIZE: f32 = 255.66;
const NUMERAL_WEIGHT: Weight = Weight::ExtraLight;
const GAP_VERTICAL: f32 = 12.0;
const GAP_SIDE: f32 = 70.0;
const OPTICAL_TWELVE: f32 = -3.0;
const OPTICAL_SIX: f32 = 2.0;
const DATE_SIZE: f32 = 22.0;
const DATE_LINE: f32 = 27.0;
const DATE_TRACKING: f32 = 1.0;
const DATE_LEFT: f32 = 40.0;
const DATE_BOTTOM: f32 = 440.0;
const DATE_RIGHT_LIMIT: f32 = 172.0;
const DATE_LEAST_SCALE: f32 = 0.8;
const KNOCK_OUT: f32 = 4.0;
const HOUR_HAND: Bar = Bar { half_width: 9.0, tip: 128.0, tail: 24.0 };
const MINUTE_HAND: Bar = Bar { half_width: 6.5, tip: 196.0, tail: 28.0 };
const SECOND_WIDTH: f32 = 2.6;
const SECOND_TIP: f32 = 186.0;
const SECOND_TAIL: f32 = 52.0;
const CAP_RADIUS: f32 = 9.5;
const CAP_DOT_RADIUS: f32 = 3.4;
const SMOOTHING_MARGIN: f32 = 3.0;

struct Bar {
    half_width: f32,
    tip: f32,
    tail: f32,
}

struct Palette {
    background: u32,
    numerals: u32,
    hands: u32,
    date: u32,
    cap_dot: u32,
}

fn palette(night: bool) -> Palette {
    if night {
        Palette {
            background: NIGHT_BACKGROUND,
            numerals: NIGHT_TEXT_AMBIENT,
            hands: NIGHT_TEXT,
            date: NIGHT_TEXT_AMBIENT,
            cap_dot: NIGHT_BACKGROUND,
        }
    } else {
        Palette { background: PRIMARY, numerals: SURFACE, hands: TEXT, date: SURFACE, cap_dot: SURFACE }
    }
}

pub fn hand_angles(hour: u32, minute: u32) -> (f32, f32) {
    ((hour % 12) as f32 * 30.0 + minute as f32 * 0.5, minute as f32 * 6.0)
}

pub fn second_angle(seconds: f32) -> f32 {
    seconds * 6.0
}

pub fn draw(canvas: &mut Canvas, view: &View, night: bool) {
    let Some(time) = view.time else {
        return;
    };
    base(canvas, view, night, time);
    if !night {
        if let Some(second) = time.second {
            let (dx, dy) = canvas.offset();
            moving_parts(&mut canvas.pixmap, (CENTRE + dx, CENTRE + dy), second_angle(second as f32));
        }
    }
    canvas.shift(0, 0);
    voice_screen::badge_over_clock(canvas, view.overlay, night);
}

fn base(canvas: &mut Canvas, view: &View, night: bool, time: LocalTime) {
    let colors = palette(night);
    canvas.pixmap.fill(rgb(colors.background));
    let (x, y) = pixel_shift(time);
    canvas.shift(x, y);
    numerals(canvas, rgb(colors.numerals));
    date(canvas, view.strings, time, rgb(colors.date));
    let (dx, dy) = canvas.offset();
    let centre = (CENTRE + dx, CENTRE + dy);
    let (hour, minute) = hand_angles(time.hour, time.minute);
    let background = rgb(colors.background);
    let hands = rgb(colors.hands);
    bar(&mut canvas.pixmap, centre, &HOUR_HAND, hour, hands, background);
    bar(&mut canvas.pixmap, centre, &MINUTE_HAND, minute, hands, background);
    if night {
        cap(&mut canvas.pixmap, centre, hands, rgb(colors.cap_dot));
    }
}

fn numerals(canvas: &mut Canvas, color: Color) {
    let style = Style::new(NUMERAL_WEIGHT, NUMERAL_SIZE, NUMERAL_SIZE);
    for (text, left, top) in numeral_boxes(canvas, &style) {
        let ink = canvas.fonts.ink_box(text, &style).expect("a numeral has ink");
        canvas.pixel_text(text, &style, left - ink.left, top - ink.top, color);
    }
}

fn numeral_boxes(canvas: &Canvas, style: &Style) -> [(&'static str, f32, f32); 4] {
    let ink = |text: &str| canvas.fonts.ink_box(text, style).expect("a numeral has ink");
    let (twelve, three, six, nine) = (ink("12"), ink("3"), ink("6"), ink("9"));
    [
        ("12", CENTRE - twelve.width() / 2.0 + OPTICAL_TWELVE, CENTRE - GAP_VERTICAL - twelve.height()),
        ("3", CENTRE + GAP_SIDE, CENTRE - three.height() / 2.0),
        ("6", CENTRE - six.width() / 2.0 + OPTICAL_SIX, CENTRE + GAP_VERTICAL),
        ("9", CENTRE - GAP_SIDE - nine.width(), CENTRE - nine.height() / 2.0),
    ]
}

pub fn date_lines(strings: &Strings, time: LocalTime) -> Vec<String> {
    let day = time.day.to_string();
    let month = (time.month + 1).to_string();
    let values = [("weekday", strings.weekdays[time.weekday]), ("day", day.as_str()), ("month_number", month.as_str())];
    let text: String = spans(strings.date_analog, &values).iter().map(|span| span.text.as_str()).collect();
    text.to_uppercase().split('\n').map(str::to_string).collect()
}

fn date_style(scale: f32) -> Style {
    Style { tracking: DATE_TRACKING * scale, ..Style::new(Weight::Medium, DATE_SIZE * scale, DATE_LINE) }
}

fn date_scale(canvas: &Canvas, lines: &[String]) -> f32 {
    let style = date_style(1.0);
    let widest = lines.iter().map(|line| canvas.ink(line, &style)).map(|(left, right)| right - left).fold(0.0, f32::max);
    ((DATE_RIGHT_LIMIT - DATE_LEFT) / widest).min(1.0)
}

fn date(canvas: &mut Canvas, strings: &Strings, time: LocalTime, color: Color) {
    let lines = date_lines(strings, time);
    let scale = date_scale(canvas, &lines);
    if scale < DATE_LEAST_SCALE {
        canvas.clipped.push(lines.join(" "));
    }
    let style = date_style(scale);
    for (index, line) in lines.iter().enumerate() {
        let x = DATE_LEFT - canvas.ink(line, &style).0;
        let baseline = DATE_BOTTOM - (lines.len() - 1 - index) as f32 * DATE_LINE;
        canvas.pixel_text(line, &style, x, baseline, color);
    }
}

fn solid(color: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    paint
}

fn bar(pixmap: &mut Pixmap, centre: (f32, f32), hand: &Bar, angle: f32, color: Color, knock_out: Color) {
    let Some(path) = rounded_rect_path(-hand.half_width, -hand.tip, hand.half_width * 2.0, hand.tip + hand.tail, hand.half_width) else {
        return;
    };
    let transform = Transform::from_translate(centre.0, centre.1).pre_rotate(angle);
    let outline = Stroke { width: KNOCK_OUT * 2.0, line_join: LineJoin::Round, ..Stroke::default() };
    pixmap.stroke_path(&path, &solid(knock_out), &outline, transform, None);
    pixmap.fill_path(&path, &solid(color), FillRule::Winding, transform, None);
}

fn cap(pixmap: &mut Pixmap, centre: (f32, f32), color: Color, dot: Color) {
    for (radius, fill) in [(CAP_RADIUS, color), (CAP_DOT_RADIUS, dot)] {
        if let Some(path) = PathBuilder::from_circle(centre.0, centre.1, radius) {
            pixmap.fill_path(&path, &solid(fill), FillRule::Winding, Transform::identity(), None);
        }
    }
}

pub fn moving_parts(pixmap: &mut Pixmap, centre: (f32, f32), second: f32) {
    let colors = palette(false);
    let mut builder = PathBuilder::new();
    builder.move_to(0.0, SECOND_TAIL);
    builder.line_to(0.0, -SECOND_TIP);
    if let Some(path) = builder.finish() {
        let transform = Transform::from_translate(centre.0, centre.1).pre_rotate(second);
        let stroke = Stroke { width: SECOND_WIDTH, line_cap: LineCap::Round, ..Stroke::default() };
        pixmap.stroke_path(&path, &solid(rgb(colors.hands)), &stroke, transform, None);
    }
    cap(pixmap, centre, rgb(colors.hands), rgb(colors.cap_dot));
}

fn hand_area(centre: (f32, f32), second: f32) -> Area {
    let (sin, cos) = second.to_radians().sin_cos();
    let tip = (centre.0 + sin * SECOND_TIP, centre.1 - cos * SECOND_TIP);
    let tail = (centre.0 - sin * SECOND_TAIL, centre.1 + cos * SECOND_TAIL);
    let margin = SMOOTHING_MARGIN + SECOND_WIDTH / 2.0;
    let left = tip.0.min(tail.0).min(centre.0 - CAP_RADIUS) - margin;
    let top = tip.1.min(tail.1).min(centre.1 - CAP_RADIUS) - margin;
    let right = tip.0.max(tail.0).max(centre.0 + CAP_RADIUS) + margin;
    let bottom = tip.1.max(tail.1).max(centre.1 + CAP_RADIUS) + margin;
    let (left, top) = (left.floor() as i32, top.floor() as i32);
    Area::around(left, top, right.ceil() as i32 - left, bottom.ceil() as i32 - top)
}

pub const BUFFERS: usize = 2;

pub struct Sweeper {
    base: Pixmap,
    live: Pixmap,
    centre: (f32, f32),
    minute: u64,
    shown: Area,
    drawn: [Area; BUFFERS],
    filled: [bool; BUFFERS],
}

impl Sweeper {
    pub fn new(base: Pixmap, time: LocalTime, minute: u64, second: f32) -> Sweeper {
        let (x, y) = pixel_shift(time);
        let centre = (CENTRE + x as f32, CENTRE + y as f32);
        let mut live = base.clone();
        moving_parts(&mut live, centre, second_angle(second));
        Sweeper {
            base,
            live,
            centre,
            minute,
            shown: hand_area(centre, second_angle(second)),
            drawn: [Area::EMPTY; BUFFERS],
            filled: [false; BUFFERS],
        }
    }

    pub fn live(&self) -> &Pixmap {
        &self.live
    }

    pub fn minute(&self) -> u64 {
        self.minute
    }

    pub fn forget_buffers(&mut self) {
        self.filled = [false; BUFFERS];
    }

    pub fn frame(&mut self, second: f32) -> &Pixmap {
        self.advance(second_angle(second));
        &self.live
    }

    pub fn into_live(self) -> Pixmap {
        self.live
    }

    pub fn paint(&mut self, index: usize, target: &mut [u8], second: f32) -> Area {
        let previous = self.shown;
        let angle = second_angle(second);
        let current = self.advance(angle);
        let repaint = if self.filled[index] { current.union(self.drawn[index]) } else { Area::WHOLE };
        swizzle(self.live.data(), target, repaint);
        self.drawn[index] = current;
        self.filled[index] = true;
        current.union(previous)
    }

    fn advance(&mut self, angle: f32) -> Area {
        let current = hand_area(self.centre, angle);
        let touched = current.union(self.shown);
        restore(self.base.data(), self.live.data_mut(), touched);
        moving_parts(&mut self.live, self.centre, angle);
        self.shown = current;
        current
    }
}

pub(super) fn restore(from: &[u8], to: &mut [u8], area: Area) {
    for y in area.top..area.bottom {
        let range = (y * SIDE + area.left) * 4..(y * SIDE + area.right) * 4;
        to[range.clone()].copy_from_slice(&from[range]);
    }
}

pub(super) fn swizzle(from: &[u8], to: &mut [u8], area: Area) {
    debug_assert_eq!(to.len(), BUFFER_BYTES);
    for y in area.top..area.bottom {
        let range = (y * SIDE + area.left) * 4..(y * SIDE + area.right) * 4;
        for (target, source) in to[range.clone()].as_chunks_mut::<4>().0.iter_mut().zip(from[range].as_chunks::<4>().0) {
            *target = [source[2], source[1], source[0], source[3]];
        }
    }
}

const _: () = assert!(SIZE as usize == SIDE);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::Language;

    fn time(hour: u32, minute: u32) -> LocalTime {
        LocalTime { hour, minute, second: None, weekday: 1, day: 15, month: 11 }
    }

    fn backdrop() -> Pixmap {
        let mut pixmap = Pixmap::new(SIZE, SIZE).expect("a valid size");
        for (index, pixel) in pixmap.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *pixel = [(index % 251) as u8, (index / 480 % 241) as u8, 90, 255];
        }
        pixmap
    }

    fn fresh(base: &Pixmap, centre: (f32, f32), second: f32) -> Vec<u8> {
        let mut live = base.clone();
        moving_parts(&mut live, centre, second_angle(second));
        let mut bytes = vec![0; BUFFER_BYTES];
        swizzle(live.data(), &mut bytes, Area::WHOLE);
        bytes
    }

    #[test]
    fn the_hour_and_minute_hands_stand_where_a_clock_has_them() {
        assert_eq!(hand_angles(0, 0), (0.0, 0.0));
        assert_eq!(hand_angles(12, 0), (0.0, 0.0));
        assert_eq!(hand_angles(3, 0), (90.0, 0.0));
        assert_eq!(hand_angles(6, 30), (195.0, 180.0));
        assert_eq!(hand_angles(9, 0), (270.0, 0.0));
        assert_eq!(hand_angles(11, 58), (359.0, 348.0));
        assert_eq!(hand_angles(23, 59), (359.5, 354.0));
    }

    #[test]
    fn the_date_is_the_weekday_over_the_numbers_in_capitals() {
        let tuesday = LocalTime { hour: 10, minute: 9, second: None, weekday: 1, day: 15, month: 11 };
        let czech = Language::from_code("cs").expect("Czech is there");
        assert_eq!(date_lines(czech.strings(), tuesday), ["ÚTERÝ", "15.\u{a0}12."]);
        assert_eq!(date_lines(Language::ENGLISH.strings(), tuesday), ["TUESDAY", "15/12"]);
    }

    #[test]
    fn the_second_hand_turns_six_degrees_a_second() {
        assert_eq!(second_angle(0.0), 0.0);
        assert_eq!(second_angle(15.0), 90.0);
        assert_eq!(second_angle(30.0), 180.0);
        assert!((second_angle(59.95) - 359.7).abs() < 0.001);
    }

    #[test]
    fn the_damage_area_holds_every_pixel_the_hand_touches() {
        let blank = Pixmap::new(SIZE, SIZE).expect("a valid size");
        for centre in [(CENTRE, CENTRE), (CENTRE - 2.0, CENTRE + 2.0), (CENTRE + 2.0, CENTRE - 2.0)] {
            for step in 0..720 {
                let second = step as f32 / 12.0;
                let mut live = blank.clone();
                moving_parts(&mut live, centre, second_angle(second));
                let area = hand_area(centre, second_angle(second));
                for (index, pixel) in live.pixels().iter().enumerate() {
                    let (x, y) = (index % SIDE, index / SIDE);
                    let inside = (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y);
                    assert!(inside || pixel.alpha() == 0, "second {second}: pixel {x},{y} is outside {area:?}");
                }
            }
        }
    }

    #[test]
    fn two_buffers_painted_in_turn_show_what_a_fresh_one_would() {
        let base = backdrop();
        let centre = (CENTRE - 2.0, CENTRE - 2.0);
        let mut sweeper = Sweeper::new(base.clone(), time(10, 9), 0, 0.0);
        let mut buffers = [vec![7; BUFFER_BYTES], vec![9; BUFFER_BYTES]];
        let mut shown = fresh(&base, centre, 0.0);
        let order = [0, 1, 0, 1, 1, 0, 0, 1, 0, 1, 0, 1, 1, 1, 0, 0, 1, 0];
        for (step, index) in order.into_iter().enumerate() {
            if step == 9 {
                sweeper.forget_buffers();
            }
            let second = 1.0 + step as f32 * 0.37;
            let damage = sweeper.paint(index, &mut buffers[index], second);
            let expected = fresh(&base, centre, second);
            assert!(buffers[index] == expected, "step {step}: the buffer differs from a fresh one");
            for (position, (before, after)) in shown.chunks(4).zip(buffers[index].chunks(4)).enumerate() {
                let (x, y) = (position % SIDE, position / SIDE);
                let inside = (damage.left..damage.right).contains(&x) && (damage.top..damage.bottom).contains(&y);
                assert!(inside || before == after, "step {step}: pixel {x},{y} changed outside {damage:?}");
            }
            shown = buffers[index].clone();
        }
    }

    #[test]
    fn a_buffer_that_was_never_painted_is_painted_whole() {
        let base = backdrop();
        let mut sweeper = Sweeper::new(base.clone(), time(10, 9), 0, 0.0);
        let mut buffer = vec![7; BUFFER_BYTES];
        sweeper.paint(0, &mut buffer, 20.0);
        assert_eq!(buffer, fresh(&base, (CENTRE - 2.0, CENTRE - 2.0), 20.0));
        let mut again = vec![9; BUFFER_BYTES];
        sweeper.paint(1, &mut again, 20.1);
        assert_eq!(again, fresh(&base, (CENTRE - 2.0, CENTRE - 2.0), 20.1));
    }

    #[test]
    fn the_frame_for_a_fade_step_carries_the_hand_where_it_is_now() {
        let base = backdrop();
        let mut sweeper = Sweeper::new(base.clone(), time(10, 9), 0, 0.0);
        let mut want = base.clone();
        moving_parts(&mut want, (CENTRE - 2.0, CENTRE - 2.0), second_angle(41.5));
        assert_eq!(sweeper.frame(41.5).data(), want.data());
        let mut want = base;
        moving_parts(&mut want, (CENTRE - 2.0, CENTRE - 2.0), second_angle(3.25));
        assert_eq!(sweeper.frame(3.25).data(), want.data());
    }
}
