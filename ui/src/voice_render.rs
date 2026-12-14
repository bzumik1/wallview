#![cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]

use std::sync::OnceLock;

use tiny_skia::{Color, Pixmap};

use crate::motion::{Eye, Figure, CENTRE, ERROR_SQUINT, EYE_HEIGHT, LINE_HEIGHT};

mod masks {
    include!(concat!(env!("OUT_DIR"), "/masks.rs"));
}

pub const SIDE: usize = 480;
pub const BUFFER_BYTES: usize = SIDE * SIDE * 4;
const HALO_CORE_ALPHA: f32 = 0.18;
const HALO_OUTER_ALPHA: f32 = 0.09;
const DITHER: [[u16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
const VISIBLE: f32 = 0.002;
const UPRIGHT: f32 = 0.05;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Area {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}

impl Area {
    pub const EMPTY: Area = Area { left: 0, top: 0, right: 0, bottom: 0 };
    pub const WHOLE: Area = Area { left: 0, top: 0, right: SIDE, bottom: SIDE };

    pub fn around(x: i32, y: i32, width: i32, height: i32) -> Area {
        let clamp = |value: i32| value.clamp(0, SIDE as i32) as usize;
        Area { left: clamp(x), top: clamp(y), right: clamp(x + width), bottom: clamp(y + height) }
    }

    pub fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    pub fn union(self, other: Area) -> Area {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Area {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn within(self, other: Area) -> Area {
        Area {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    pub fn width(&self) -> usize {
        self.right.saturating_sub(self.left)
    }

    pub fn height(&self) -> usize {
        self.bottom.saturating_sub(self.top)
    }
}

fn bgra(pixmap: &Pixmap) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(pixmap.data().len());
    for pixel in pixmap.data().as_chunks::<4>().0 {
        bytes.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    bytes
}

fn backdrop() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| bgra(crate::voice_screen::background()))
}

#[cfg(target_os = "linux")]
pub fn prepare() {
    backdrop();
}

#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    area: Area,
    pixels: Vec<u8>,
}

impl Label {
    pub fn cut(pixmap: &Pixmap) -> Option<Label> {
        let data = pixmap.data().as_chunks::<4>().0;
        let mut area = Area::EMPTY;
        for (y, row) in data.chunks(SIDE).enumerate() {
            let Some(first) = row.iter().position(|pixel| pixel[3] != 0) else {
                continue;
            };
            let last = row.iter().rposition(|pixel| pixel[3] != 0).unwrap_or(first);
            area = area.union(Area { left: first, top: y, right: last + 1, bottom: y + 1 });
        }
        if area.is_empty() {
            return None;
        }
        let mut pixels = Vec::with_capacity(area.width() * area.height() * 4);
        for y in area.top..area.bottom {
            for pixel in &data[y * SIDE + area.left..y * SIDE + area.right] {
                pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        Some(Label { area, pixels })
    }
}

#[derive(Clone, Copy)]
struct Sprite {
    mask: &'static [u8],
    columns: usize,
    rows: usize,
    left: i32,
    top: i32,
    weight: u16,
    mirrored: bool,
}

impl Sprite {
    fn centred((columns, rows, mask): (usize, usize, &'static [u8]), x: f32, y: f32, alpha: f32) -> Sprite {
        Sprite {
            mask,
            columns,
            rows,
            left: (x - columns as f32 / 2.0).round() as i32,
            top: (y - rows as f32 / 2.0).round() as i32,
            weight: (alpha.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16,
            mirrored: false,
        }
    }

    fn area(&self) -> Area {
        Area::around(self.left, self.top, self.columns as i32, self.rows as i32)
    }

    fn add(&self, y: usize, left: usize, light: &mut [u16]) -> Option<(usize, usize)> {
        let row = y as i32 - self.top;
        if row < 0 || row >= self.rows as i32 {
            return None;
        }
        let start = (self.left.max(left as i32)) as usize;
        let end = (self.left + self.columns as i32).min((left + light.len()) as i32);
        if end <= start as i32 {
            return None;
        }
        let end = end as usize;
        let line = &self.mask[row as usize * self.columns..(row as usize + 1) * self.columns];
        let from = (start as i32 - self.left) as usize;
        let into = &mut light[start - left..end - left];
        let weight = self.weight;
        let screen = |(target, level): (&mut u16, &u8)| {
            let added = high(u16::from(*level) * 257, weight);
            *target = target.saturating_add(added - high(*target, added));
        };
        if self.mirrored {
            into.iter_mut().zip(line.iter().rev().skip(from)).for_each(screen);
        } else {
            into.iter_mut().zip(&line[from..]).for_each(screen);
        }
        Some((start - left, end - left))
    }
}

fn high(a: u16, b: u16) -> u16 {
    ((u32::from(a) * u32::from(b)) >> 16) as u16
}

fn glows(figure: &Figure) -> Vec<Sprite> {
    let mut sprites = Vec::with_capacity(10);
    if figure.halo > VISIBLE {
        sprites.push(Sprite::centred(masks::CORE, CENTRE.0, CENTRE.1, figure.halo * HALO_CORE_ALPHA));
        sprites.push(Sprite::centred(masks::OUTER, CENTRE.0, CENTRE.1, figure.halo * figure.halo_outer * HALO_OUTER_ALPHA));
    }
    if figure.glow_alpha <= VISIBLE {
        return sprites;
    }
    for (side, eye) in figure.eyes.iter().enumerate() {
        let open = ((eye.height - LINE_HEIGHT) / (0.7 * EYE_HEIGHT * ERROR_SQUINT - LINE_HEIGHT)).clamp(0.0, 1.0);
        let tilted = figure.glow_alpha * figure.tilted * open;
        let upright = figure.glow_alpha - tilted;
        if upright > VISIBLE {
            let upper = masks::GLOWS.iter().position(|(height, ..)| *height >= eye.height).unwrap_or(masks::GLOWS.len() - 1);
            let lower = upper.saturating_sub(1);
            let (low, high) = (masks::GLOWS[lower].0, masks::GLOWS[upper].0);
            let share = if high > low { ((eye.height - low) / (high - low)).clamp(0.0, 1.0) } else { 1.0 };
            for (index, weight) in [(lower, 1.0 - share), (upper, share)] {
                let (_, columns, rows, mask) = masks::GLOWS[index];
                if upright * weight > VISIBLE {
                    sprites.push(Sprite::centred((columns, rows, mask), eye.x, eye.y, upright * weight));
                }
            }
        }
        if tilted > VISIBLE {
            let mut sprite = Sprite::centred(masks::TILTED, eye.x, eye.y, tilted);
            sprite.mirrored = side == 0;
            sprites.push(sprite);
        }
    }
    sprites
}

fn eye_area(eye: &Eye) -> Area {
    let (sine, cosine) = eye.tilt.to_radians().sin_cos();
    let half_width = (eye.width * cosine.abs() + eye.height * sine.abs()) / 2.0 + 1.0;
    let half_height = (eye.width * sine.abs() + eye.height * cosine.abs()) / 2.0 + 1.0;
    let left = (eye.x - half_width).floor() as i32;
    let top = (eye.y - half_height).floor() as i32;
    Area::around(left, top, (eye.x + half_width).ceil() as i32 - left, (eye.y + half_height).ceil() as i32 - top)
}

pub fn content(figure: &Figure, label: Option<&Label>) -> Area {
    let mut area = label.map_or(Area::EMPTY, |label| label.area);
    for sprite in glows(figure) {
        area = area.union(sprite.area());
    }
    if figure.opacity > VISIBLE {
        for eye in &figure.eyes {
            area = area.union(eye_area(eye));
        }
    }
    area
}

fn lerp(from: u8, to: u8, share: u32) -> u8 {
    ((u32::from(from) * (256 - share) + u32::from(to) * share) >> 8) as u8
}

fn fade_row(row: &mut [u8], under: Option<&[u8]>, base: &[u8], share: u16) {
    let rest = 256 - share;
    match under {
        Some(under) => {
            for ((pixel, under), base) in row.iter_mut().zip(under).zip(base) {
                *pixel = ((u16::from(*under) * rest + u16::from(*base) * share) >> 8) as u8;
            }
        }
        None => {
            for (pixel, base) in row.iter_mut().zip(base) {
                *pixel = ((u16::from(*base) * share) >> 8) as u8;
            }
        }
    }
}

fn shine(pixels: &mut [[u8; 4]], light: &[u16], color: [u8; 3], dither: &[u16]) {
    let color = color.map(|color| u16::from(color) << 8);
    for ((pixel, light), dither) in pixels.iter_mut().zip(light).zip(dither) {
        let [blue, green, red] = color.map(|color| (high(*light, color).saturating_add(*dither) >> 8) as u8);
        let blue = pixel[0].saturating_add(blue);
        let green = pixel[1].saturating_add(green);
        let red = pixel[2].saturating_add(red);
        let lit = if *light == 0 { 0 } else { blue.max(green).max(red) };
        *pixel = [blue, green, red, pixel[3].max(lit)];
    }
}

fn paint_light(figure: &Figure, under: Option<&[u8]>, area: Area, target: &mut [u8]) {
    let sprites = glows(figure);
    let fade = (figure.backdrop.clamp(0.0, 1.0) * 256.0) as u16;
    let base = backdrop();
    let color = [figure.glow[2], figure.glow[1], figure.glow[0]];
    let dither: [Vec<u16>; 4] = std::array::from_fn(|row| (area.left..area.right).map(|x| DITHER[row][x % 4] * 16 + 8).collect());
    let mut light = vec![0_u16; area.width()];
    for y in area.top..area.bottom {
        light.fill(0);
        let (mut first, mut last) = (area.width(), 0);
        for (start, end) in sprites.iter().filter_map(|sprite| sprite.add(y, area.left, &mut light)) {
            (first, last) = (first.min(start), last.max(end));
        }
        let start = (y * SIDE + area.left) * 4;
        let end = start + area.width() * 4;
        let row = &mut target[start..end];
        if fade == 256 {
            row.copy_from_slice(&base[start..end]);
        } else {
            fade_row(row, under.map(|under| &under[start..end]), &base[start..end], fade);
        }
        if first < last {
            shine(&mut row.as_chunks_mut::<4>().0[first..last], &light[first..last], color, &dither[y % 4][first..last]);
        }
    }
}

fn shade(figure: &Figure, along: f32) -> [u8; 4] {
    let along = along.clamp(0.0, 1.0);
    let band = figure.band.clamp(0.05, 0.95);
    let (from, to, share) = if along < band { (0, 1, along / band) } else { (1, 2, (along - band) / (1.0 - band)) };
    let share = (share * 256.0) as u32;
    let [red, green, blue] = std::array::from_fn(|channel| lerp(figure.colors[from][channel], figure.colors[to][channel], share));
    [blue, green, red, 255]
}

struct Capsule {
    straight: (f32, f32),
    radius: f32,
    opacity: f32,
}

impl Capsule {
    fn cover(&self, across: f32, along: f32) -> u16 {
        let outside = (across.abs() - self.straight.0, along.abs() - self.straight.1);
        let corner = outside.0.max(0.0).powi(2) + outside.1.max(0.0).powi(2);
        let distance = if corner > 0.0 { corner.sqrt() } else { outside.0.max(outside.1).min(0.0) } - self.radius;
        ((0.5 - distance).clamp(0.0, 1.0) * self.opacity) as u16
    }

    fn half_width(&self, along: f32, reach: f32) -> Option<f32> {
        let cap = (along.abs() - self.straight.1).max(0.0);
        (cap < reach).then(|| self.straight.0 + (reach * reach - cap * cap).sqrt())
    }
}

fn over(pixel: &mut [u8; 4], color: [u8; 4], alpha: u16) {
    for (channel, color) in pixel.iter_mut().zip(color) {
        *channel = ((u16::from(color) * alpha + u16::from(*channel) * (256 - alpha) + 128) >> 8) as u8;
    }
}

fn paint_upright(figure: &Figure, eye: &Eye, capsule: &Capsule, area: Area, target: &mut [u8]) {
    let columns = |reach: f32| {
        let first = (eye.x - reach - 0.5).ceil().max(area.left as f32) as usize;
        let end = (eye.x + reach - 0.5).floor() as i32 + 1;
        (first, (end.max(0) as usize).min(area.right))
    };
    for y in area.top..area.bottom {
        let along = y as f32 + 0.5 - eye.y;
        let Some(outer) = capsule.half_width(along, capsule.radius + 0.5) else {
            continue;
        };
        let (first, end) = columns(outer);
        if first >= end {
            continue;
        }
        let color = shade(figure, along / eye.height + 0.5);
        let (inner_first, inner_end) = capsule.half_width(along, capsule.radius - 0.5).map_or((end, end), columns);
        let inner_first = inner_first.clamp(first, end);
        let inner_end = inner_end.clamp(inner_first, end);
        let row = &mut target[y * SIDE * 4..(y + 1) * SIDE * 4];
        let pixels = row.as_chunks_mut::<4>().0;
        for (from, to) in [(first, inner_first), (inner_end, end)] {
            for (x, pixel) in (from..to).zip(&mut pixels[from..to]) {
                over(pixel, color, capsule.cover(x as f32 + 0.5 - eye.x, along));
            }
        }
        let inner = &mut pixels[inner_first..inner_end];
        let opacity = capsule.opacity as u16;
        if opacity >= 256 {
            inner.fill(color);
        } else {
            inner.iter_mut().for_each(|pixel| over(pixel, color, opacity));
        }
    }
}

fn paint_tilted(figure: &Figure, eye: &Eye, capsule: &Capsule, area: Area, target: &mut [u8]) {
    let (sine, cosine) = eye.tilt.to_radians().sin_cos();
    for y in area.top..area.bottom {
        let dy = y as f32 + 0.5 - eye.y;
        let row = &mut target[(y * SIDE + area.left) * 4..(y * SIDE + area.right) * 4];
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let dx = (area.left + x) as f32 + 0.5 - eye.x;
            let (across, along) = (dx * cosine + dy * sine, dy * cosine - dx * sine);
            let cover = capsule.cover(across, along);
            if cover > 0 {
                over(pixel, shade(figure, along / eye.height + 0.5), cover);
            }
        }
    }
}

fn paint_eye(figure: &Figure, eye: &Eye, area: Area, target: &mut [u8]) {
    let area = eye_area(eye).within(area);
    if area.is_empty() || figure.opacity <= VISIBLE {
        return;
    }
    let radius = eye.width.min(eye.height) / 2.0;
    let straight = (eye.width / 2.0 - radius, eye.height / 2.0 - radius);
    let capsule = Capsule { straight, radius, opacity: figure.opacity * 256.0 };
    if eye.tilt.abs() < UPRIGHT {
        paint_upright(figure, eye, &capsule, area, target);
    } else {
        paint_tilted(figure, eye, &capsule, area, target);
    }
}

fn paint_label(label: &Label, alpha: f32, area: Area, target: &mut [u8]) {
    let shared = label.area.within(area);
    let alpha = (alpha.clamp(0.0, 1.0) * 256.0) as u16;
    if shared.is_empty() || alpha == 0 {
        return;
    }
    for y in shared.top..shared.bottom {
        let from = ((y - label.area.top) * label.area.width() + shared.left - label.area.left) * 4;
        let source = &label.pixels[from..from + shared.width() * 4];
        let row = &mut target[(y * SIDE + shared.left) * 4..(y * SIDE + shared.right) * 4];
        for (pixel, source) in row.as_chunks_mut::<4>().0.iter_mut().zip(source.as_chunks::<4>().0) {
            let cover = (u16::from(source[3]) * alpha + 127) >> 8;
            for (channel, source) in pixel.iter_mut().zip(source) {
                let top = (u16::from(*source) * alpha) >> 8;
                let below = u16::from(*channel) * (255 - cover) + 127;
                *channel = (top + ((below + (below >> 8) + 1) >> 8)).min(255) as u8;
            }
        }
    }
}

pub fn paint(figure: &Figure, label: Option<(&Label, f32)>, under: Option<&[u8]>, area: Area, target: &mut [u8]) {
    if area.is_empty() {
        return;
    }
    paint_light(figure, under, area, target);
    for eye in &figure.eyes {
        paint_eye(figure, eye, area, target);
    }
    if let Some((label, alpha)) = label {
        paint_label(label, alpha, area, target);
    }
}

pub fn stamp(label: &Label, alpha: f32, area: Area, target: &mut [u8]) {
    paint_label(label, alpha, area, target);
}

pub fn pixmap(bytes: &[u8]) -> Pixmap {
    let mut pixmap = Pixmap::new(SIDE as u32, SIDE as u32).expect("a valid size");
    pixmap.fill(Color::TRANSPARENT);
    for (target, source) in pixmap.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *target = [source[2], source[1], source[0], source[3]];
    }
    pixmap
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::Motion;
    use crate::voice::Pose;

    fn painted(figure: &Figure, under: Option<&[u8]>) -> Vec<u8> {
        let mut target = vec![0; BUFFER_BYTES];
        paint(figure, None, under, Area::WHOLE, &mut target);
        target
    }

    fn at(bytes: &[u8], x: usize, y: usize) -> [u8; 4] {
        let start = (y * SIDE + x) * 4;
        bytes[start..start + 4].try_into().expect("inside")
    }

    #[test]
    fn a_hidden_figure_over_the_dashboard_is_clear_and_over_a_picture_is_the_picture() {
        let mut motion = Motion::new(Pose::Wake, 1, 1_000);
        let first = motion.figure(1_000);
        assert!(painted(&first, None).iter().all(|byte| *byte == 0));
        let clock = [10, 20, 30, 255].repeat(SIDE * SIDE);
        assert_eq!(painted(&first, Some(&clock)), clock);
    }

    #[test]
    fn a_half_faded_backdrop_stays_premultiplied() {
        let mut figure = Motion::still(Pose::Listening);
        figure.backdrop = 0.5;
        figure.halo = 1.0;
        for pixel in painted(&figure, None).as_chunks::<4>().0 {
            assert!(pixel[..3].iter().all(|channel| *channel <= pixel[3]), "{pixel:?}");
        }
    }

    #[test]
    fn a_partial_repaint_matches_a_whole_one() {
        let mut motion = Motion::new(Pose::Speaking, 4, 1_000);
        let mut buffer = painted(&motion.figure(2_000), None);
        let mut before = content(&motion.figure(2_000), None);
        for step in 1..40 {
            let figure = motion.figure(2_000 + step * 33);
            let area = content(&figure, None);
            paint(&figure, None, None, area.union(before), &mut buffer);
            before = area;
            assert!(buffer == painted(&figure, None), "frame {step}");
        }
    }

    #[test]
    fn the_damage_stays_small_once_the_screen_is_up() {
        for pose in [Pose::Listening, Pose::Speaking, Pose::Error] {
            let mut motion = Motion::new(pose, 1, 1_000);
            let area = content(&motion.figure(3_000), None);
            assert!(area.width() * area.height() < 320 * 320, "{pose:?} {area:?}");
        }
    }

    #[test]
    fn a_label_is_cut_to_its_ink_and_drawn_at_full_strength_from_the_first_frame() {
        let mut ink = Pixmap::new(SIDE as u32, SIDE as u32).unwrap();
        ink.fill_rect(tiny_skia::Rect::from_xywh(100.0, 380.0, 8.0, 4.0).unwrap(), &white(), tiny_skia::Transform::identity(), None);
        let label = Label::cut(&ink).expect("ink");
        assert_eq!(label.area, Area { left: 100, top: 380, right: 108, bottom: 384 });
        let mut motion = Motion::new(Pose::Wake, 1, 1_000);
        let first = motion.figure(1_000);
        let mut target = vec![0; BUFFER_BYTES];
        paint(&first, Some((&label, first.label)), None, content(&first, Some(&label)), &mut target);
        assert_eq!(at(&target, 104, 382), [255, 255, 255, 255]);
    }

    fn white() -> tiny_skia::Paint<'static> {
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(Color::WHITE);
        paint
    }

    #[test]
    fn the_eyes_stand_at_the_prototype_positions() {
        let empty = painted(&Figure { opacity: 0.0, glow_alpha: 0.0, ..Motion::still(Pose::Wake) }, None);
        let wake = painted(&Motion::still(Pose::Wake), None);
        assert_ne!(at(&wake, 180, 210), at(&empty, 180, 210));
        assert_ne!(at(&wake, 300, 210), at(&empty, 300, 210));
        assert_eq!(at(&wake, 240, 60), at(&empty, 240, 60));
        let off = painted(&Figure { glow_alpha: 0.0, halo: 0.0, ..Motion::still(Pose::MicrophoneOff) }, None);
        let body = |y: usize| at(&off, 180, y) != at(&empty, 180, y);
        assert!(body(210) && body(207) && !body(190) && !body(230));
    }

    #[test]
    fn the_error_eyes_droop_to_the_outside() {
        let error = painted(&Motion::still(Pose::Error), None);
        let ink = |x: usize, y: usize| at(&error, x, y)[2] > 150;
        assert!(ink(160, 232) && !ink(160, 188));
        assert!(ink(320, 232) && !ink(320, 188));
    }

    fn luminance(pixel: [u8; 4]) -> f32 {
        let linear = |value: u8| {
            let value = f32::from(value) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(pixel[2]) + 0.7152 * linear(pixel[1]) + 0.0722 * linear(pixel[0])
    }

    #[test]
    fn the_level_driven_halo_can_never_flash() {
        for (pose, quiet, loud) in
            [(Pose::Listening, (0.25, 0.6), (1.0, 1.0)), (Pose::Speaking, (0.15, 1.0), (0.75, 1.0)), (Pose::Timer, (0.2, 1.0), (0.65, 1.0))]
        {
            let mut figure = Motion::still(pose);
            let eyes = figure.eyes.map(|eye| eye_area(&eye));
            (figure.halo, figure.halo_outer) = quiet;
            let dark = painted(&figure, None);
            (figure.halo, figure.halo_outer) = loud;
            let lit = painted(&figure, None);
            let mut most = 0.0_f32;
            for (index, (dark, lit)) in dark.as_chunks::<4>().0.iter().zip(lit.as_chunks::<4>().0).enumerate() {
                let (x, y) = (index % SIDE, index / SIDE);
                if !eyes.iter().any(|eye| x >= eye.left && x < eye.right && y >= eye.top && y < eye.bottom) {
                    most = most.max(luminance(*lit) - luminance(*dark));
                }
            }
            assert!(most <= 0.08, "{pose:?}: {most}");
        }
    }
}
