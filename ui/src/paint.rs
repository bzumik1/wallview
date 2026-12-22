use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Mask, Paint, PathBuilder, Pixmap, Point, PremultipliedColorU8,
    RadialGradient, Rect, Shader, SpreadMode, Stroke, Transform,
};

use crate::svgpath;
use crate::text::{plain, Align, Fonts, Span, Style};

pub const SIZE: u32 = 480;
pub const SCALE: f32 = 1.5;

pub fn rgb(hex: u32) -> Color {
    rgba(hex, 1.0)
}

pub fn rgba(hex: u32, alpha: f32) -> Color {
    Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, (alpha * 255.0).round() as u8)
}

pub struct Canvas<'a> {
    pub pixmap: Pixmap,
    pub fonts: &'a Fonts,
    pub clipped: Vec<String>,
    pub shortened: Vec<String>,
    transform: Transform,
}

pub struct Icon(pub &'static [&'static str]);

pub struct Glow {
    pub centre: (f64, f64),
    pub radii: (f64, f64),
    pub color: u32,
    pub alpha: f64,
    pub fade_at: f64,
}

pub struct Background {
    pub base: [(f64, u32); 3],
    pub glows: [Glow; 3],
}

impl Background {
    pub fn render(&self) -> Pixmap {
        let mut pixmap = Pixmap::new(SIZE, SIZE).expect("a valid size");
        let mut dither = Dither(1);
        let size = SIZE as f64;
        let glows = self.glows.each_ref().map(Light::new);
        for (y, row) in pixmap.pixels_mut().chunks_mut(SIZE as usize).enumerate() {
            let v = y as f64 / size;
            let base = self.base_at(v);
            let rows = glows.each_ref().map(|glow| glow.row(v));
            for (x, pixel) in row.iter_mut().enumerate() {
                let u = x as f64 / size;
                let mut color = base;
                for (glow, dy_squared) in glows.iter().zip(rows) {
                    let dx = (u - glow.centre.0) * glow.inverse.0;
                    let squared = dx * dx + dy_squared;
                    if squared < 1.0 {
                        let alpha = glow.alpha * (1.0 - squared.sqrt());
                        for (channel, target) in color.iter_mut().zip(glow.color) {
                            *channel += (target - *channel) * alpha;
                        }
                    }
                }
                let [red, green, blue] = color.map(|channel| (channel + dither.next()).floor().clamp(0.0, 255.0) as u8);
                *pixel = PremultipliedColorU8::from_rgba(red, green, blue, 255).expect("an opaque colour");
            }
        }
        pixmap
    }

    fn base_at(&self, v: f64) -> [f64; 3] {
        let segment = self.base.windows(2).find(|pair| v < pair[1].0).unwrap_or(&self.base[1..]);
        let ((from_at, from), (to_at, to)) = (segment[0], segment[1]);
        let t = (v - from_at) / (to_at - from_at);
        let (from, to) = (channels(from), channels(to));
        [0, 1, 2].map(|index| from[index] + (to[index] - from[index]) * t)
    }
}

struct Light {
    centre: (f64, f64),
    inverse: (f64, f64),
    color: [f64; 3],
    alpha: f64,
}

impl Light {
    fn new(glow: &Glow) -> Light {
        Light {
            centre: glow.centre,
            inverse: (1.0 / (glow.radii.0 * glow.fade_at), 1.0 / (glow.radii.1 * glow.fade_at)),
            color: channels(glow.color),
            alpha: glow.alpha,
        }
    }

    fn row(&self, v: f64) -> f64 {
        let dy = (v - self.centre.1) * self.inverse.1;
        dy * dy
    }
}

fn channels(hex: u32) -> [f64; 3] {
    [(hex >> 16) as u8 as f64, (hex >> 8) as u8 as f64, hex as u8 as f64]
}

struct Dither(u32);

impl Dither {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
        self.0 as f64 / (1u32 << 31) as f64
    }
}

impl<'a> Canvas<'a> {
    pub fn new(fonts: &'a Fonts, background: Color) -> Canvas<'a> {
        let mut pixmap = Pixmap::new(SIZE, SIZE).expect("a valid size");
        pixmap.fill(background);
        Canvas { pixmap, fonts, clipped: Vec::new(), shortened: Vec::new(), transform: Transform::from_scale(SCALE, SCALE) }
    }

    pub fn over(fonts: &'a Fonts, pixmap: Pixmap) -> Canvas<'a> {
        Canvas { pixmap, fonts, clipped: Vec::new(), shortened: Vec::new(), transform: Transform::from_scale(SCALE, SCALE) }
    }

    pub fn fill_rows(&mut self, top: u32, bottom: u32, color: Color) {
        if let Some(rows) = tiny_skia::Rect::from_xywh(0.0, top as f32, SIZE as f32, (bottom - top) as f32) {
            self.pixmap.fill_rect(rows, &Self::solid(color), Transform::identity(), None);
        }
    }

    pub fn shift(&mut self, x: i32, y: i32) {
        self.transform = Transform::from_scale(SCALE, SCALE).post_translate(x as f32, y as f32);
    }

    pub fn offset(&self) -> (f32, f32) {
        (self.transform.tx, self.transform.ty)
    }

    pub fn pixel_text(&mut self, text: &str, style: &Style, x: f32, baseline: f32, color: Color) {
        let layout = self.fonts.layout(&plain(text), style, f32::MAX, 1);
        let transform = Transform::from_translate(self.transform.tx, self.transform.ty);
        let paint = Self::solid(color);
        for run in layout.lines.iter().flat_map(|line| &line.runs) {
            if let Some(path) = self.fonts.outlines(run, style, x, baseline) {
                self.pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
            }
        }
    }

    pub fn cover(&mut self, picture: &Pixmap) {
        self.pixmap.data_mut().copy_from_slice(picture.data());
    }

    fn solid(color: Color) -> Paint<'static> {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        paint
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rounded_rect(&mut self, x: f32, y: f32, width: f32, height: f32, radius: f32, fill: Color, border: Option<Color>) {
        let top_left = self.device(x, y);
        let bottom_right = self.device(x + width, y + height);
        let (left, top) = (top_left.x.round(), top_left.y.round());
        let width = bottom_right.x.round() - left;
        let height = bottom_right.y.round() - top;
        let radius = radius * self.transform.sx;
        let Some(path) = rounded_rect_path(left, top, width, height, radius) else {
            return;
        };
        self.pixmap.fill_path(&path, &Self::solid(fill), FillRule::Winding, Transform::identity(), None);
        if let Some(border) = border {
            let inset = rounded_rect_path(left + 0.5, top + 0.5, width - 1.0, height - 1.0, (radius - 0.5).max(0.0));
            if let Some(inset) = inset {
                let stroke = Stroke { width: 1.0, ..Stroke::default() };
                self.pixmap.stroke_path(&inset, &Self::solid(border), &stroke, Transform::identity(), None);
            }
        }
    }

    pub fn circle(&mut self, x: f32, y: f32, radius: f32, fill: Option<Color>, border: Option<(Color, f32)>) {
        if let Some(path) = PathBuilder::from_circle(x, y, radius) {
            if let Some(fill) = fill {
                self.pixmap.fill_path(&path, &Self::solid(fill), FillRule::Winding, self.transform, None);
            }
            if let Some((color, width)) = border {
                let inner = PathBuilder::from_circle(x, y, radius - width / 2.0).unwrap_or(path);
                let stroke = Stroke { width, ..Stroke::default() };
                self.pixmap.stroke_path(&inner, &Self::solid(color), &stroke, self.transform, None);
            }
        }
    }

    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, color: Color) {
        let (start, end) = hairline(self.device(x1, y1), self.device(x2, y2));
        let mut builder = PathBuilder::new();
        builder.move_to(start.x, start.y);
        builder.line_to(end.x, end.y);
        if let Some(path) = builder.finish() {
            let stroke = Stroke { width: 1.0, ..Stroke::default() };
            self.pixmap.stroke_path(&path, &Self::solid(color), &stroke, Transform::identity(), None);
        }
    }

    fn device(&self, x: f32, y: f32) -> Point {
        debug_assert!(self.transform.is_scale_translate());
        let mut point = Point::from_xy(x, y);
        self.transform.map_point(&mut point);
        point
    }

    pub fn icon(&mut self, icon: &Icon, x: f32, y: f32, size: f32, color: Color, stroke_width: f32) {
        let transform = self.transform.pre_translate(x, y).pre_scale(size / 24.0, size / 24.0);
        let stroke = Stroke { width: stroke_width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        for data in icon.0 {
            if let Some(dot) = data.strip_prefix("dot ") {
                let numbers: Vec<f32> = dot.split(' ').filter_map(|value| value.parse().ok()).collect();
                if let [cx, cy, radius] = numbers[..] {
                    if let Some(path) = PathBuilder::from_circle(cx, cy, radius) {
                        self.pixmap.fill_path(&path, &Self::solid(color), FillRule::Winding, transform, None);
                    }
                }
                continue;
            }
            if let Some(circle) = data.strip_prefix("circle ") {
                let numbers: Vec<f32> = circle.split(' ').filter_map(|value| value.parse().ok()).collect();
                if let [cx, cy, radius] = numbers[..] {
                    if let Some(path) = PathBuilder::from_circle(cx, cy, radius) {
                        self.pixmap.stroke_path(&path, &Self::solid(color), &stroke, transform, None);
                    }
                }
                continue;
            }
            let path = svgpath::parse(data).unwrap_or_else(|| panic!("icon path {data} is valid"));
            self.pixmap.stroke_path(&path, &Self::solid(color), &stroke, transform, None);
        }
    }

    pub fn logo(&mut self, x: f32, y: f32, width: f32, opacity: f32) {
        let transform = self.transform.pre_translate(x, y).pre_scale(width / 404.0, width / 404.0).pre_translate(2.0, 0.0);
        for stroke in LOGO {
            let path = svgpath::parse(stroke.path).expect("logo path is valid");
            let stops = stroke.stops.iter().map(|(at, hex)| GradientStop::new(*at, rgba(*hex, opacity))).collect();
            let shader = LinearGradient::new(
                Point::from_xy(stroke.from.0, stroke.from.1),
                Point::from_xy(stroke.to.0, stroke.to.1),
                stops,
                SpreadMode::Pad,
                Transform::identity(),
            )
            .expect("logo gradient is valid");
            let paint = Paint { shader, anti_alias: true, ..Paint::default() };
            self.pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
        }
    }

    pub fn glow(&mut self, centre: (f32, f32), radii: (f32, f32), stops: &[(f32, Color)]) {
        let stops = stops.iter().map(|(at, color)| GradientStop::new(*at, *color)).collect();
        let shader = RadialGradient::new(
            Point::zero(),
            Point::zero(),
            1.0,
            stops,
            SpreadMode::Pad,
            Transform::from_row(radii.0, 0.0, 0.0, radii.1, centre.0, centre.1),
        );
        let Some(shader) = shader else {
            return;
        };
        let area = Rect::from_xywh(centre.0 - radii.0, centre.1 - radii.1, radii.0 * 2.0, radii.1 * 2.0);
        if let Some(area) = area {
            let paint = Paint { shader, anti_alias: true, ..Paint::default() };
            self.pixmap.fill_rect(area, &paint, self.transform, None);
        }
    }

    pub fn text(&mut self, spans: &[Span], style: Style, frame: Frame, colors: (Color, Color)) -> f32 {
        let layout = self.fonts.layout(spans, &style, frame.width, frame.max_lines);
        let text = || spans.iter().map(|span| span.text.as_str()).collect::<String>();
        if layout.shortened {
            self.shortened.push(text());
        }
        let mask = if layout.clipped {
            self.clipped.push(text());
            frame_mask(&frame, style.line_height, self.transform)
        } else {
            None
        };
        let baseline = self.fonts.baseline(&style);
        for (index, line) in layout.lines.iter().enumerate() {
            let left = match style.align {
                Align::Left => frame.x,
                Align::Centre => frame.x + (frame.width - line.width) / 2.0,
                Align::Right => frame.x + frame.width - line.width,
            };
            let line_baseline = whole_pixel(self.transform, frame.y + index as f32 * style.line_height + baseline);
            for run in &line.runs {
                if let Some(path) = self.fonts.outlines(run, &style, left, line_baseline) {
                    let color = if run.emphasis { colors.1 } else { colors.0 };
                    let paint = Shader::SolidColor(color);
                    let paint = Paint { shader: paint, anti_alias: true, ..Paint::default() };
                    self.pixmap.fill_path(&path, &paint, FillRule::Winding, self.transform, mask.as_ref());
                }
            }
        }
        layout.height(&style)
    }

    pub fn measure(&self, spans: &[Span], style: &Style) -> f32 {
        self.fonts.layout(spans, style, f32::MAX, 1).width()
    }

    pub fn ink(&self, text: &str, style: &Style) -> (f32, f32) {
        self.fonts.ink(text, style).unwrap_or((0.0, 0.0))
    }
}

fn hairline(mut start: Point, mut end: Point) -> (Point, Point) {
    if start.y == end.y {
        start.y = start.y.floor() + 0.5;
        end.y = start.y;
    }
    if start.x == end.x {
        start.x = start.x.floor() + 0.5;
        end.x = start.x;
    }
    (start, end)
}

fn whole_pixel(transform: Transform, y: f32) -> f32 {
    debug_assert!(transform.is_scale_translate());
    ((y * transform.sy + transform.ty).round() - transform.ty) / transform.sy
}

fn frame_mask(frame: &Frame, line_height: f32, transform: Transform) -> Option<Mask> {
    let height = (frame.max_lines + 1) as f32 * line_height;
    let area = Rect::from_xywh(frame.x, frame.y - line_height / 2.0, frame.width, height)?;
    let mut mask = Mask::new(SIZE, SIZE)?;
    mask.fill_path(&PathBuilder::from_rect(area), FillRule::Winding, false, transform);
    Some(mask)
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub max_lines: usize,
}

impl Frame {
    pub fn new(x: f32, y: f32, width: f32, max_lines: usize) -> Frame {
        Frame { x, y, width, max_lines }
    }
}

pub(crate) fn rounded_rect_path(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Option<tiny_skia::Path> {
    let radius = radius.min(width / 2.0).min(height / 2.0);
    let handle = radius * 0.447_715;
    let mut builder = PathBuilder::new();
    builder.move_to(x + radius, y);
    builder.line_to(x + width - radius, y);
    builder.cubic_to(x + width - handle, y, x + width, y + handle, x + width, y + radius);
    builder.line_to(x + width, y + height - radius);
    builder.cubic_to(x + width, y + height - handle, x + width - handle, y + height, x + width - radius, y + height);
    builder.line_to(x + radius, y + height);
    builder.cubic_to(x + handle, y + height, x, y + height - handle, x, y + height - radius);
    builder.line_to(x, y + radius);
    builder.cubic_to(x, y + handle, x + handle, y, x + radius, y);
    builder.close();
    builder.finish()
}

struct LogoStroke {
    path: &'static str,
    from: (f32, f32),
    to: (f32, f32),
    stops: &'static [(f32, u32)],
}

const LOGO: [LogoStroke; 4] = [
    LogoStroke {
        path: "M220.13 0L179.39 0Q155.39 0 145.01 21.64L85.94 144.69A40 40 0 0 0 158.06 179.31L233.74 21.64Q244.13 0 220.13 0Z",
        from: (130.0, 190.0),
        to: (200.0, 10.0),
        stops: &[(0.0, 0x004CD2), (1.0, 0x0032A2)],
    },
    LogoStroke {
        path: "M376.13 0L335.39 0Q311.39 0 301.01 21.64L241.94 144.69A40 40 0 0 0 314.06 179.31L389.74 21.64Q400.13 0 376.13 0Z",
        from: (285.0, 170.0),
        to: (395.0, 0.0),
        stops: &[(0.0, 0x0042C4), (0.4, 0x0066EA), (0.72, 0x1DA6FC), (1.0, 0x7AEFFD)],
    },
    LogoStroke {
        path: "M179.87 0L220.61 0Q244.61 0 254.99 21.64L314.06 144.69A40 40 0 0 1 241.94 179.31L166.26 21.64Q155.87 0 179.87 0Z",
        from: (200.0, 0.0),
        to: (280.0, 202.0),
        stops: &[(0.0, 0x0054F4), (0.62, 0x0074FD), (1.0, 0x10B2FD)],
    },
    LogoStroke {
        path: "M23.87 0L64.61 0Q88.61 0 98.99 21.64L158.06 144.69A40 40 0 0 1 85.94 179.31L10.26 21.64Q-0.13 0 23.87 0Z",
        from: (20.0, 0.0),
        to: (130.0, 202.0),
        stops: &[(0.0, 0x78F4FC), (0.3, 0x2BB8FD), (0.62, 0x0880FD), (1.0, 0x22C0FD)],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clipped_frame_masks_everything_beside_it() {
        let mask = frame_mask(&Frame::new(10.0, 20.0, 100.0, 1), 20.0, Transform::from_scale(SCALE, SCALE)).unwrap();
        let at = |x: f32, y: f32| mask.data()[(y * SCALE) as usize * SIZE as usize + (x * SCALE) as usize];
        assert_eq!(at(50.0, 25.0), 255);
        assert_eq!(at(109.0, 25.0), 255);
        assert_eq!(at(111.0, 25.0), 0);
        assert_eq!(at(9.0, 25.0), 0);
        assert_eq!(at(50.0, 55.0), 0);
    }

    #[test]
    fn hairlines_sit_on_pixel_centres() {
        let (start, end) = hairline(Point::from_xy(0.0, 84.75), Point::from_xy(480.0, 84.75));
        assert_eq!((start.y, end.y, start.x, end.x), (84.5, 84.5, 0.0, 480.0));
        let (start, end) = hairline(Point::from_xy(27.0, 0.0), Point::from_xy(27.0, 30.0));
        assert_eq!((start.x, end.x), (27.5, 27.5));
    }

    #[test]
    fn baselines_land_on_whole_pixels() {
        let scaled = Transform::from_scale(SCALE, SCALE);
        assert!((whole_pixel(scaled, 13.5) * SCALE - 20.0).abs() < 1e-4);
        let shifted = scaled.post_translate(0.0, 0.3);
        assert!((whole_pixel(shifted, 13.5) * SCALE + 0.3 - 21.0).abs() < 1e-4);
    }

    fn alpha_column(canvas: &Canvas, x: u32, rows: std::ops::Range<u32>) -> Vec<u8> {
        rows.map(|y| canvas.pixmap.pixel(x, y).expect("inside the pixmap").alpha()).collect()
    }

    fn alpha_row(canvas: &Canvas, y: u32, columns: std::ops::Range<u32>) -> Vec<u8> {
        columns.map(|x| canvas.pixmap.pixel(x, y).expect("inside the pixmap").alpha()).collect()
    }

    #[test]
    fn a_divider_covers_one_pixel_row() {
        let fonts = Fonts::empty();
        for (y, row) in [(56.5, 84), (57.5, 86)] {
            let mut canvas = Canvas::new(&fonts, Color::TRANSPARENT);
            canvas.line(0.0, y, 320.0, y, Color::WHITE);
            assert_eq!(alpha_column(&canvas, 200, row - 1..row + 2), [0, 255, 0]);
        }
    }

    #[test]
    fn a_border_covers_one_pixel_row_and_column() {
        let fonts = Fonts::empty();
        let mut canvas = Canvas::new(&fonts, Color::TRANSPARENT);
        canvas.rounded_rect(12.0, 9.5, 100.0, 29.0, 10.0, Color::TRANSPARENT, Some(Color::WHITE));
        assert_eq!(alpha_column(&canvas, 90, 12..17), [0, 0, 255, 0, 0]);
        assert_eq!(alpha_column(&canvas, 90, 55..60), [0, 0, 255, 0, 0]);
        assert_eq!(alpha_row(&canvas, 36, 16..21), [0, 0, 255, 0, 0]);
    }
}
