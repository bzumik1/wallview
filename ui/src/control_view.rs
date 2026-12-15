use tiny_skia::{Color, Pixmap};

use crate::control::{self, Area, Layout, SHEET};
use crate::paint::{rgb, rgba, Canvas, Frame, Icon};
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
const GRABBER: u32 = 0x566680;
const RADIUS: f32 = 14.0;
const INNER_RADIUS: f32 = 10.0;
const LABEL_PADDING: f32 = 8.0;
const MIN_FILL: f32 = 48.0;
const ICON: f32 = 20.0;

const SUN: Icon = Icon(&[
    "circle 12 12 4",
    "M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41",
]);
const AUTO: Icon = Icon(&["circle 12 12 9", "M9 16l3-8 3 8M10.1 13.5h3.8"]);
const SPEAKER: Icon = Icon(&["M11 5 6 9H2v6h4l5 4V5Z", "M15.54 8.46a5 5 0 0 1 0 7.07M19.07 4.93a10 10 0 0 1 0 14.14"]);
const MIC: Icon = Icon(&["M9 5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0Z", "M19 10v2a7 7 0 0 1-14 0v-2M12 19v3"]);
const MIC_OFF: Icon = Icon(&[
    "M2 2l20 20M18.89 13.23A7.12 7.12 0 0 0 19 12v-2M5 10v2a7 7 0 0 0 12 5M15 9.34V5a3 3 0 0 0-5.68-1.33M9 9v3a3 3 0 0 0 5.12 2.12M12 19v3",
]);
const INFO: Icon = Icon(&["circle 12 12 9.5", "M12 11v5.5", "M12 7.5h.01"]);
const CHEVRON: Icon = Icon(&["M0.5 14l11.5-6 11.5 6"]);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Voice {
    Off,
    Button,
    WakeWord,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Controls {
    pub brightness: u8,
    pub auto: bool,
    pub volume: u8,
    pub voice: Voice,
    pub muted: bool,
}

impl Default for Controls {
    fn default() -> Controls {
        Controls { brightness: 34, auto: true, volume: 32, voice: Voice::Button, muted: false }
    }
}

fn label(weight: Weight, size: f32) -> Style {
    Style::new(weight, size, size * 1.25)
}

fn fill_width(track: f32, percent: u8) -> f32 {
    if percent == 0 {
        0.0
    } else {
        MIN_FILL + (track - MIN_FILL) * (f32::from(percent.min(100)) - 1.0) / 99.0
    }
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

fn slider(canvas: &mut Canvas, area: Area, percent: u8, icon: &Icon) {
    track(canvas, area);
    let (x, y, width, height) = (area.x as f32, area.y as f32, area.width as f32, area.height as f32);
    let fill = fill_width(width, percent);
    if fill > 0.0 {
        canvas.rounded_rect(x, y, fill, height, RADIUS, rgb(PRIMARY_FILL), None);
        if fill < width - RADIUS {
            canvas.rounded_rect(x + fill - RADIUS, y, RADIUS, height, 0.0, rgb(PRIMARY_FILL), None);
        }
    }
    let colour = if percent == 0 { rgb(TEXT_3) } else { rgb(TEXT) };
    canvas.icon(icon, x + 16.0, y + (height - ICON) / 2.0, ICON, colour, 1.6);
}

fn value(canvas: &mut Canvas, area: Area, percent: u8) {
    let style = label(Weight::Medium, 16.0).tabular(0.0).align(Align::Right);
    let text = format!("{percent}\u{a0}%");
    let frame =
        Frame::new(area.x as f32 + 16.0, area.y as f32 + (area.height as f32 - style.line_height) / 2.0, area.width as f32 - 32.0, 1);
    canvas.text(&plain(&text), style, frame, (rgb(TEXT), rgb(TEXT)));
}

fn header(canvas: &mut Canvas, controls: &Controls, strings: &Strings) {
    let style = label(Weight::Medium, 16.0);
    let frame = Frame::new(control::MARGIN as f32, 6.0 + (44.0 - style.line_height) / 2.0, 200.0, 1);
    canvas.text(&plain(strings.cc_brightness), style, frame, (rgb(TEXT), rgb(TEXT)));
    let chip = Area { x: 224.0, y: 12.0, width: 84.0, height: 32.0 };
    let (fill, border) = if controls.auto { (rgb(PRIMARY_FILL), None) } else { (rgb(ELEVATED), Some(rgb(BORDER))) };
    canvas.rounded_rect(chip.x as f32, chip.y as f32, chip.width as f32, chip.height as f32, INNER_RADIUS, fill, border);
    let colour = if controls.auto { rgb(TEXT) } else { rgb(TEXT_2) };
    with_icon(canvas, &AUTO, 16.0, strings.cc_auto, chip, label(Weight::Medium, 14.0), colour);
}

fn voice(canvas: &mut Canvas, controls: &Controls, strings: &Strings) -> Layout {
    let area = control::VOICE;
    if controls.muted {
        canvas.rounded_rect(area.x as f32, area.y as f32, area.width as f32, area.height as f32, RADIUS, blend(ERROR, 0.10), None);
        with_icon(canvas, &MIC_OFF, 20.0, strings.cc_mic_off, area, label(Weight::Medium, 14.0), rgb(ERROR_PALE));
        return Layout::without_segments();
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
        let colour = if index == active { rgb(TEXT) } else { rgb(TEXT_2) };
        centred(canvas, name, cell, label(weight, 14.0), colour);
    }
    Layout::segments(cells)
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
        let shape_area = Area { height: 48.0, ..area };
        let style = label(Weight::Medium, 14.0);
        if shape == 0 {
            let (icon, text, colour) =
                if muted { (&MIC_OFF, strings.cc_muted, rgb(ERROR_PALE)) } else { (&MIC, strings.cc_mute, rgb(TEXT)) };
            with_icon(canvas, icon, ICON, text, shape_area, style, colour);
        } else {
            centred(canvas, strings.cc_display_off, shape_area, style, rgb(TEXT));
        }
    }
}

fn foot(canvas: &mut Canvas, strings: &Strings) {
    canvas.icon(&CHEVRON, 146.0, 273.0, 28.0, rgb(GRABBER), 2.0);
    let close = Area { y: 291.0, height: 20.0, ..control::CLOSE };
    centred(canvas, strings.cc_close, close, label(Weight::Medium, 14.0), rgb(TEXT_2));
    canvas.icon(&INFO, 288.0, 288.0, ICON, rgb(TEXT_3), 1.6);
}

pub struct Sheet {
    pub pixmap: Pixmap,
    pub layout: Layout,
    pub clipped: Vec<String>,
    pub shortened: Vec<String>,
}

pub fn draw(fonts: &Fonts, strings: &Strings, controls: &Controls) -> Sheet {
    let mut canvas = Canvas::new(fonts, rgb(SURFACE));
    header(&mut canvas, controls, strings);
    slider(&mut canvas, control::BRIGHTNESS, controls.brightness, &SUN);
    value(&mut canvas, control::BRIGHTNESS, controls.brightness);
    slider(&mut canvas, control::VOLUME, controls.volume, &SPEAKER);
    value(&mut canvas, control::VOLUME, controls.volume);
    let layout = voice(&mut canvas, controls, strings);
    buttons(&mut canvas, controls, strings);
    foot(&mut canvas, strings);
    let edge = rgba(BORDER, 1.0);
    canvas.rounded_rect(0.0, SHEET as f32 - 1.0, 480.0 / 1.5, 1.0, 0.0, edge, None);
    Sheet { pixmap: canvas.pixmap, layout, clipped: canvas.clipped, shortened: canvas.shortened }
}

#[cfg(target_os = "linux")]
pub fn into_sheet_buffer(pixmap: &Pixmap, target: &mut [u8]) {
    let bytes = pixmap.data().len();
    crate::fade::premultiply(pixmap.data(), 255, &mut target[..bytes]);
    target[bytes..].fill(0);
}

pub fn fixtures() -> Vec<(&'static str, Controls)> {
    let base = Controls::default();
    vec![
        ("control-centre", base),
        ("control-centre-manual", Controls { auto: false, brightness: 62, volume: 0, voice: Voice::WakeWord, ..base }),
        ("control-centre-muted", Controls { muted: true, brightness: 100, volume: 100, voice: Voice::Off, ..base }),
        ("control-centre-low", Controls { brightness: 1, volume: 1, voice: Voice::Off, ..base }),
    ]
}
