use tiny_skia::{Color, Pixmap};

use crate::control::{self, Area, Layout, SHEET};
use crate::paint::{rgb, rgba, Canvas, Frame, Icon};
pub use crate::reported::Voice;
use crate::reported::{Adjusted, Curve};
use crate::screens::ALERT;
use crate::slider::Scale;
use crate::strings::Strings;
use crate::text::{plain, Align, Fonts, Style, Weight};

const SURFACE: u32 = 0x0F172A;
const ELEVATED: u32 = 0x1E293B;
const BORDER: u32 = 0x2E3A4D;
const PRIMARY_FILL: u32 = 0x0066D6;
const TEXT: u32 = 0xF8FAFC;
const TEXT_2: u32 = 0xA3B1C6;
const TEXT_3: u32 = 0x8291A7;
const ERROR: u32 = 0xEF4444;
const ERROR_PALE: u32 = 0xFCA5A5;
const WARNING: u32 = 0xF59E0B;
const WARNING_PALE: u32 = 0xFDE68A;
const GRABBER: u32 = 0x566680;
const RADIUS: f32 = 14.0;
const INNER_RADIUS: f32 = 10.0;
const LABEL_PADDING: f32 = 8.0;
const ICON: f32 = 20.0;

const SUN: Icon = Icon(&[
    "circle 12 12 4",
    "M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41",
]);
const AUTO: Icon = Icon(&["circle 12 12 9", "M9 16l3-8 3 8M10.1 13.5h3.8"]);
const UP: Icon = Icon(&["M12 20V4M5 11l7-7 7 7"]);
const DOWN: Icon = Icon(&["M12 4v16M5 13l7 7 7-7"]);
const SPEAKER: Icon = Icon(&["M11 5 6 9H2v6h4l5 4V5Z", "M15.54 8.46a5 5 0 0 1 0 7.07M19.07 4.93a10 10 0 0 1 0 14.14"]);
const MIC: Icon = Icon(&["M9 5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0Z", "M19 10v2a7 7 0 0 1-14 0v-2M12 19v3"]);
const MIC_OFF: Icon = Icon(&[
    "M2 2l20 20M18.89 13.23A7.12 7.12 0 0 0 19 12v-2M5 10v2a7 7 0 0 0 12 5M15 9.34V5a3 3 0 0 0-5.68-1.33M9 9v3a3 3 0 0 0 5.12 2.12M12 19v3",
]);
const INFO: Icon = Icon(&["circle 12 12 9.5", "M12 11v5.5", "M12 7.5h.01"]);
const CHEVRON: Icon = Icon(&["M0.5 14l11.5-6 11.5 6"]);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Limit {
    Minimum,
    Maximum,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Header {
    Plain,
    Limit(Limit),
    NotSaved,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Unsaved {
    pub volume: bool,
    pub voice: bool,
    pub mute: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pressed {
    Brightness,
    Volume,
    Auto,
    Segment(usize),
    Mute,
    Close,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Controls {
    pub brightness: u8,
    pub curve: Curve,
    pub auto: bool,
    pub adjusted: Adjusted,
    pub volume: u8,
    pub voice: Voice,
    pub wake_word: bool,
    pub muted: bool,
    pub header: Header,
    pub unsaved: Unsaved,
    pub pressed: Option<Pressed>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Header,
    Brightness,
    Volume,
    Voice,
    Buttons,
    Foot,
}

pub const PARTS: [Part; 6] = [Part::Header, Part::Brightness, Part::Volume, Part::Voice, Part::Buttons, Part::Foot];

impl Part {
    pub fn rows(self) -> (u32, u32) {
        let (top, bottom) = match self {
            Part::Header => (0.0, 52.0),
            Part::Brightness => (52.0, 112.0),
            Part::Volume => (112.0, 168.0),
            Part::Voice => (168.0, 224.0),
            Part::Buttons => (224.0, 276.0),
            Part::Foot => (276.0, SHEET),
        };
        ((top * 1.5) as u32, (bottom * 1.5) as u32)
    }
}

impl Controls {
    fn presses(&self, wanted: Pressed) -> bool {
        self.pressed == Some(wanted)
    }

    fn segment(&self) -> Option<usize> {
        match self.pressed {
            Some(Pressed::Segment(index)) => Some(index),
            _ => None,
        }
    }

    pub fn differs(&self, other: &Controls, part: Part) -> bool {
        match part {
            Part::Header => {
                (self.auto, self.header, self.presses(Pressed::Auto)) != (other.auto, other.header, other.presses(Pressed::Auto))
            }
            Part::Brightness => {
                (self.brightness, self.curve, self.adjusted, self.presses(Pressed::Brightness))
                    != (other.brightness, other.curve, other.adjusted, other.presses(Pressed::Brightness))
            }
            Part::Volume => {
                (self.volume, self.unsaved.volume, self.presses(Pressed::Volume))
                    != (other.volume, other.unsaved.volume, other.presses(Pressed::Volume))
            }
            Part::Voice => {
                (self.voice, self.wake_word, self.muted, self.unsaved.voice, self.segment())
                    != (other.voice, other.wake_word, other.muted, other.unsaved.voice, other.segment())
            }
            Part::Buttons => {
                (self.muted, self.unsaved.mute, self.presses(Pressed::Mute))
                    != (other.muted, other.unsaved.mute, other.presses(Pressed::Mute))
            }
            Part::Foot => self.presses(Pressed::Close) != other.presses(Pressed::Close),
        }
    }
}

fn label(weight: Weight, size: f32) -> Style {
    Style::new(weight, size, size * 1.25)
}

fn centred(canvas: &mut Canvas, text: &str, area: Area, style: Style, color: Color) {
    let (x, y) = (area.x as f32 + LABEL_PADDING, area.y as f32 + (area.height as f32 - style.line_height) / 2.0);
    let frame = Frame::new(x, y, area.width as f32 - 2.0 * LABEL_PADDING, 1);
    canvas.text(&plain(text), style.align(Align::Centre), frame, (color, color));
}

fn with_icon(canvas: &mut Canvas, icon: &Icon, size: f32, text: &str, area: Area, style: Style, color: Color) {
    let gap = 6.0;
    let width = canvas.measure(&plain(text), &style);
    let left = area.x as f32 + (area.width as f32 - (size + gap + width)) / 2.0;
    let top = area.y as f32 + (area.height as f32 - size) / 2.0;
    canvas.icon(icon, left, top, size, color, 1.6);
    let words = Area { x: f64::from(left + size + gap - LABEL_PADDING), width: f64::from(width + 2.0 * LABEL_PADDING), ..area };
    centred(canvas, text, words, style, color);
}

fn track(canvas: &mut Canvas, area: Area) {
    let (x, y, width, height) = (area.x as f32, area.y as f32, area.width as f32, area.height as f32);
    canvas.rounded_rect(x, y, width, height, RADIUS, rgb(ELEVATED), Some(rgb(BORDER)));
}

fn overlay(canvas: &mut Canvas, x: f32, y: f32, width: f32, height: f32, radius: f32) {
    canvas.rounded_rect(x, y, width, height, radius, rgba(0xFFFFFF, 0.10), None);
}

fn slider(canvas: &mut Canvas, area: Area, fill: f64, icon: &Icon, pressed: bool) {
    track(canvas, area);
    let (x, y, width, height) = (area.x as f32, area.y as f32, area.width as f32, area.height as f32);
    let fill = fill as f32;
    if fill > 0.0 {
        canvas.rounded_rect(x, y, fill, height, RADIUS, rgb(PRIMARY_FILL), None);
        if fill < width - RADIUS {
            canvas.rounded_rect(x + fill - RADIUS, y, RADIUS, height, 0.0, rgb(PRIMARY_FILL), None);
        }
    }
    if pressed {
        overlay(canvas, x, y, width, height, RADIUS);
    }
    let colour = if fill == 0.0 { rgb(TEXT_3) } else { rgb(TEXT) };
    canvas.icon(icon, x + 16.0, y + (height - ICON) / 2.0, ICON, colour, 1.6);
}

fn value(canvas: &mut Canvas, area: Area, percent: u8, adjusted: Adjusted) {
    let style = label(Weight::Medium, 16.0).tabular(0.0).align(Align::Right);
    let text = format!("{percent}\u{a0}%");
    let frame =
        Frame::new(area.x as f32 + 16.0, area.y as f32 + (area.height as f32 - style.line_height) / 2.0, area.width as f32 - 32.0, 1);
    if adjusted != Adjusted::No {
        let icon = if adjusted == Adjusted::Up { &UP } else { &DOWN };
        let right = (area.x + area.width) as f32 - 16.0 - canvas.measure(&plain(&text), &style);
        canvas.icon(icon, right - 19.0, (area.y + area.height / 2.0) as f32 - 8.0, 16.0, rgb(TEXT), 2.0);
    }
    canvas.text(&plain(&text), style, frame, (rgb(TEXT), rgb(TEXT)));
}

fn not_saved_value(canvas: &mut Canvas, area: Area, strings: &Strings) {
    let style = label(Weight::Medium, 16.0);
    let width = canvas.measure(&plain(strings.cc_not_saved), &style);
    let glyph = 16.0;
    let right = area.x as f32 + area.width as f32 - 16.0;
    let top = area.y as f32 + (area.height as f32 - glyph) / 2.0;
    canvas.icon(&ALERT, right - width - 4.0 - glyph, top, glyph, rgb(WARNING_PALE), 1.6);
    let frame = Frame::new(right - width - 4.0, area.y as f32 + (area.height as f32 - style.line_height) / 2.0, width + 4.0, 1);
    canvas.text(&plain(strings.cc_not_saved), style.align(Align::Right), frame, (rgb(TEXT), rgb(TEXT)));
}

fn header(canvas: &mut Canvas, controls: &Controls, strings: &Strings) {
    let style = label(Weight::Medium, 16.0);
    let frame = Frame::new(control::MARGIN as f32, 6.0 + (44.0 - style.line_height) / 2.0, 200.0, 1);
    canvas.text(&plain(strings.cc_brightness), style, frame, (rgb(TEXT), rgb(TEXT)));
    let note = match controls.header {
        Header::Plain => None,
        Header::Limit(Limit::Minimum) => Some((strings.cc_minimum, TEXT_2)),
        Header::Limit(Limit::Maximum) => Some((strings.cc_maximum, TEXT_2)),
        Header::NotSaved => Some((strings.cc_not_saved, WARNING)),
    };
    if let Some((words, colour)) = note {
        let left = control::MARGIN as f32 + canvas.measure(&plain(strings.cc_brightness), &style) + 4.0;
        let words = format!("\u{b7} {words}");
        let note_style = label(Weight::Regular, 16.0);
        let frame = Frame::new(left, 6.0 + (44.0 - note_style.line_height) / 2.0, control::AUTO.x as f32 - 8.0 - left, 1);
        canvas.text(&plain(&words), note_style, frame, (rgb(colour), rgb(colour)));
    }
    let chip = Area { x: 224.0, y: 12.0, width: 84.0, height: 32.0 };
    let (fill, border) = if controls.auto { (rgb(PRIMARY_FILL), None) } else { (rgb(ELEVATED), Some(rgb(BORDER))) };
    canvas.rounded_rect(chip.x as f32, chip.y as f32, chip.width as f32, chip.height as f32, INNER_RADIUS, fill, border);
    if controls.presses(Pressed::Auto) {
        overlay(canvas, chip.x as f32, chip.y as f32, chip.width as f32, chip.height as f32, INNER_RADIUS);
    }
    let colour = if controls.auto { rgb(TEXT) } else { rgb(TEXT_2) };
    with_icon(canvas, &AUTO, 16.0, strings.cc_auto, chip, label(Weight::Medium, 14.0), colour);
}

fn voice(canvas: &mut Canvas, controls: &Controls, strings: &Strings) -> Layout {
    let area = control::VOICE;
    let strip = |canvas: &mut Canvas, fill: Color, icon: &Icon, words: &str, colour: u32| {
        canvas.rounded_rect(area.x as f32, area.y as f32, area.width as f32, area.height as f32, RADIUS, fill, None);
        with_icon(canvas, icon, 20.0, words, area, label(Weight::Medium, 14.0), rgb(colour));
        Layout::without_segments()
    };
    if controls.unsaved.voice {
        return strip(canvas, blend(WARNING, 0.10), &ALERT, strings.cc_not_saved, WARNING_PALE);
    }
    if controls.muted {
        return strip(canvas, blend(ERROR, 0.10), &MIC_OFF, strings.cc_mic_off, ERROR_PALE);
    }
    track(canvas, area);
    let names = [strings.cc_off, strings.cc_button, strings.cc_wake_word];
    let active = match controls.voice {
        Voice::Off => 0,
        Voice::Button => 1,
        Voice::WakeWord => 2,
    };
    let natural: Vec<f64> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let weight = if index == active { Weight::SemiBold } else { Weight::Medium };
            f64::from(canvas.measure(&plain(name), &label(weight, 14.0))) + 2.0 * f64::from(LABEL_PADDING)
        })
        .collect();
    let inner = area.width - 10.0 - 4.0 * (names.len() as f64 - 1.0);
    let share = (inner - natural.iter().sum::<f64>()) / names.len() as f64;
    let mut left = area.x + 5.0;
    let mut cells = [area; control::SEGMENTS];
    for (index, name) in names.iter().enumerate() {
        let width = natural[index] + share;
        let cell = Area { x: left, y: area.y + 5.0, width, height: area.height - 10.0 };
        cells[index] = cell;
        left += width + 4.0;
        let weight = if index == active { Weight::SemiBold } else { Weight::Medium };
        if index == active {
            canvas.rounded_rect(cell.x as f32, cell.y as f32, cell.width as f32, cell.height as f32, INNER_RADIUS, rgb(PRIMARY_FILL), None);
        }
        if controls.segment() == Some(index) {
            overlay(canvas, cell.x as f32, cell.y as f32, cell.width as f32, cell.height as f32, INNER_RADIUS);
        }
        let colour = if index == active {
            rgb(TEXT)
        } else if index == 2 && !controls.wake_word {
            rgb(TEXT_3)
        } else {
            rgb(TEXT_2)
        };
        centred(canvas, name, cell, label(weight, 14.0), colour);
    }
    let layout = Layout::segments(cells);
    if controls.wake_word {
        layout
    } else {
        layout.without_wake_word()
    }
}

fn blend(color: u32, alpha: f32) -> Color {
    let (base, over) = (rgb(SURFACE), rgb(color));
    let mix = |from: f32, to: f32| from + (to - from) * alpha;
    Color::from_rgba(mix(base.red(), over.red()), mix(base.green(), over.green()), mix(base.blue(), over.blue()), 1.0).unwrap_or(base)
}

fn buttons(canvas: &mut Canvas, controls: &Controls, strings: &Strings) {
    for (area, shape) in [(control::MUTE, 0), (control::DISPLAY_OFF, 1)] {
        let (x, y, width) = (area.x as f32, area.y as f32, area.width as f32);
        let muted = shape == 0 && controls.muted;
        let (fill, border) = if muted { (blend(ERROR, 0.24), Some(rgb(ERROR))) } else { (rgb(ELEVATED), Some(rgb(BORDER))) };
        canvas.rounded_rect(x, y, width, 48.0, RADIUS, fill, border);
        if shape == 0 && controls.presses(Pressed::Mute) {
            overlay(canvas, x, y, width, 48.0, RADIUS);
        }
        let shape_area = Area { height: 48.0, ..area };
        let style = label(Weight::Medium, 14.0);
        if shape == 0 {
            if controls.unsaved.mute {
                with_icon(canvas, &ALERT, 16.0, strings.cc_not_saved, shape_area, style, rgb(WARNING_PALE));
                continue;
            }
            let (icon, text, colour) =
                if muted { (&MIC_OFF, strings.cc_muted, rgb(ERROR_PALE)) } else { (&MIC, strings.cc_mute, rgb(TEXT)) };
            with_icon(canvas, icon, ICON, text, shape_area, style, colour);
        } else {
            centred(canvas, strings.cc_display_off, shape_area, style, rgb(TEXT));
        }
    }
}

fn foot(canvas: &mut Canvas, controls: &Controls, strings: &Strings) {
    if controls.presses(Pressed::Close) {
        overlay(
            canvas,
            control::CLOSE.x as f32 + 4.0,
            control::CLOSE.y as f32 + 4.0,
            control::CLOSE.width as f32 - 8.0,
            control::CLOSE.height as f32 - 8.0,
            INNER_RADIUS,
        );
    }
    canvas.icon(&CHEVRON, 146.0, 273.0, 28.0, rgb(GRABBER), 2.0);
    let close = Area { y: 291.0, height: 20.0, ..control::CLOSE };
    centred(canvas, strings.cc_close, close, label(Weight::Medium, 14.0), rgb(TEXT_2));
    canvas.icon(&INFO, 288.0, 288.0, ICON, rgb(TEXT_3), 1.6);
    let edge = rgba(BORDER, 1.0);
    canvas.rounded_rect(0.0, SHEET as f32 - 1.0, 480.0 / 1.5, 1.0, 0.0, edge, None);
}

pub struct Sheet {
    pub pixmap: Pixmap,
    pub clipped: Vec<String>,
    pub shortened: Vec<String>,
}

pub fn paint(canvas: &mut Canvas, part: Part, strings: &Strings, controls: &Controls) -> Option<Layout> {
    let (top, bottom) = part.rows();
    canvas.fill_rows(top, bottom, rgb(SURFACE));
    match part {
        Part::Header => header(canvas, controls, strings),
        Part::Brightness => {
            let fill = Scale::Brightness(controls.curve).fill(controls.brightness);
            slider(canvas, control::BRIGHTNESS, fill, &SUN, controls.presses(Pressed::Brightness));
            value(canvas, control::BRIGHTNESS, controls.brightness, controls.adjusted);
        }
        Part::Volume => {
            let fill = Scale::Volume.fill(controls.volume);
            slider(canvas, control::VOLUME, fill, &SPEAKER, controls.presses(Pressed::Volume));
            if controls.unsaved.volume {
                not_saved_value(canvas, control::VOLUME, strings);
            } else {
                value(canvas, control::VOLUME, controls.volume, Adjusted::No);
            }
        }
        Part::Voice => return Some(voice(canvas, controls, strings)),
        Part::Buttons => buttons(canvas, controls, strings),
        Part::Foot => foot(canvas, controls, strings),
    }
    None
}

pub fn blank(fonts: &Fonts) -> Canvas<'_> {
    Canvas::new(fonts, rgb(SURFACE))
}

pub fn draw(fonts: &Fonts, strings: &Strings, controls: &Controls) -> Sheet {
    let mut canvas = blank(fonts);
    for part in PARTS {
        paint(&mut canvas, part, strings, controls);
    }
    Sheet { pixmap: canvas.pixmap, clipped: canvas.clipped, shortened: canvas.shortened }
}

pub fn fixtures() -> Vec<(&'static str, Controls)> {
    let base = Controls {
        brightness: 34,
        curve: Curve::Linear,
        auto: true,
        adjusted: Adjusted::No,
        volume: 32,
        voice: Voice::Button,
        wake_word: true,
        muted: false,
        header: Header::Plain,
        unsaved: Unsaved::default(),
        pressed: None,
    };
    let manual = Controls { auto: false, brightness: 62, volume: 0, voice: Voice::WakeWord, ..base };
    vec![
        ("control-centre", base),
        ("control-centre-adjusted-up", Controls { adjusted: Adjusted::Up, ..base }),
        ("control-centre-adjusted-down", Controls { adjusted: Adjusted::Down, ..base }),
        ("control-centre-manual", manual),
        ("control-centre-muted", Controls { muted: true, brightness: 100, volume: 100, voice: Voice::Off, ..base }),
        ("control-centre-low", Controls { brightness: 1, volume: 1, voice: Voice::Off, ..base }),
        ("control-centre-perceptual", Controls { curve: Curve::Perceptual, brightness: 25, ..base }),
        ("control-centre-minimum", Controls { header: Header::Limit(Limit::Minimum), brightness: 5, ..base }),
        ("control-centre-maximum", Controls { header: Header::Limit(Limit::Maximum), brightness: 80, ..base }),
        ("control-centre-brightness-not-saved", Controls { header: Header::NotSaved, ..manual }),
        ("control-centre-volume-not-saved", Controls { unsaved: Unsaved { volume: true, ..Unsaved::default() }, ..manual }),
        ("control-centre-voice-not-saved", Controls { unsaved: Unsaved { voice: true, ..Unsaved::default() }, ..manual }),
        ("control-centre-mute-not-saved", Controls { unsaved: Unsaved { mute: true, ..Unsaved::default() }, ..manual }),
        ("control-centre-mute-not-saved-muted", Controls { muted: true, unsaved: Unsaved { mute: true, ..Unsaved::default() }, ..manual }),
        ("control-centre-pressed-brightness", Controls { pressed: Some(Pressed::Brightness), ..base }),
        ("control-centre-pressed-volume", Controls { pressed: Some(Pressed::Volume), ..base }),
        ("control-centre-pressed-auto", Controls { pressed: Some(Pressed::Auto), ..base }),
        ("control-centre-pressed-segment", Controls { pressed: Some(Pressed::Segment(2)), ..base }),
        ("control-centre-pressed-mute", Controls { pressed: Some(Pressed::Mute), ..base }),
        ("control-centre-pressed-close", Controls { pressed: Some(Pressed::Close), ..base }),
    ]
}

pub fn repaint_matches(fonts: &Fonts, strings: &Strings, before: &Controls, after: &Controls) -> Result<Vec<Part>, String> {
    let mut canvas = blank(fonts);
    for part in PARTS {
        paint(&mut canvas, part, strings, before);
    }
    let mut changed = Vec::new();
    for part in PARTS {
        if before.differs(after, part) {
            paint(&mut canvas, part, strings, after);
            changed.push(part);
        }
    }
    let full = draw(fonts, strings, after);
    if canvas.pixmap.data() == full.pixmap.data() {
        Ok(changed)
    } else {
        Err(format!("repainting {changed:?} does not give the whole sheet"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_cover_the_sheet_once() {
        let mut next = 0;
        for part in PARTS {
            let (top, bottom) = part.rows();
            assert_eq!(top, next);
            assert!(bottom > top);
            next = bottom;
        }
        assert_eq!(next, 480);
    }
}
