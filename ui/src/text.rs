use std::io;
use std::path::Path;
use std::str::FromStr;

use rustybuzz::ttf_parser::{GlyphId, OutlineBuilder};
use rustybuzz::{Face, Feature, UnicodeBuffer};
use tiny_skia::PathBuilder;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Weight {
    Light,
    Regular,
    Medium,
    SemiBold,
}

const FILES: [(Weight, &str); 4] = [
    (Weight::Light, "Inter-Light.ttf"),
    (Weight::Regular, "Inter-Regular.ttf"),
    (Weight::Medium, "Inter-Medium.ttf"),
    (Weight::SemiBold, "Inter-SemiBold.ttf"),
];

pub struct Fonts {
    faces: Vec<(Weight, Face<'static>)>,
}

impl Fonts {
    pub fn load(directory: &Path) -> io::Result<Fonts> {
        let mut faces = Vec::new();
        for (weight, file) in FILES {
            let data: &'static [u8] = Box::leak(std::fs::read(directory.join(file))?.into_boxed_slice());
            let face =
                Face::from_slice(data, 0).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("{file} is not a font")))?;
            faces.push((weight, face));
        }
        Ok(Fonts { faces })
    }

    #[cfg(test)]
    pub fn empty() -> Fonts {
        Fonts { faces: Vec::new() }
    }

    fn face(&self, weight: Weight) -> &Face<'static> {
        &self.faces.iter().find(|(candidate, _)| *candidate == weight).expect("every weight is loaded").1
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Centre,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub weight: Weight,
    pub size: f32,
    pub line_height: f32,
    pub tracking: f32,
    pub tabular: bool,
    pub align: Align,
}

impl Style {
    pub fn new(weight: Weight, size: f32, line_height: f32) -> Style {
        Style { weight, size, line_height, tracking: 0.0, tabular: false, align: Align::Left }
    }

    pub fn align(self, align: Align) -> Style {
        Style { align, ..self }
    }

    pub fn tabular(self, tracking: f32) -> Style {
        Style { tabular: true, tracking, ..self }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub emphasis: bool,
}

pub fn plain(text: &str) -> Vec<Span> {
    vec![Span { text: text.to_string(), emphasis: false }]
}

pub fn spans(template: &str, values: &[(&str, &str)]) -> Vec<Span> {
    let mut result: Vec<Span> = Vec::new();
    let mut emphasis = false;
    let mut current = String::new();
    let mut rest = template;
    while let Some(index) = rest.find(['*', '{']) {
        current.push_str(&rest[..index]);
        if rest[index..].starts_with('*') {
            push_span(&mut result, &mut current, emphasis);
            emphasis = !emphasis;
            rest = &rest[index + 1..];
            continue;
        }
        let Some(close) = rest[index..].find('}') else {
            current.push_str(&rest[index..]);
            rest = "";
            break;
        };
        let key = &rest[index + 1..index + close];
        match values.iter().find(|(name, _)| *name == key) {
            Some((_, value)) => current.push_str(value),
            None => current.push_str(&rest[index..=index + close]),
        }
        rest = &rest[index + close + 1..];
    }
    current.push_str(rest);
    push_span(&mut result, &mut current, emphasis);
    result
}

fn push_span(result: &mut Vec<Span>, current: &mut String, emphasis: bool) {
    if !current.is_empty() {
        result.push(Span { text: std::mem::take(current), emphasis });
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub id: u16,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub glyphs: Vec<Glyph>,
    pub x: f32,
    pub emphasis: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    pub runs: Vec<Run>,
    pub width: f32,
}

#[derive(Debug)]
pub struct Layout {
    pub lines: Vec<Line>,
    pub clipped: bool,
}

impl Layout {
    pub fn height(&self, style: &Style) -> f32 {
        self.lines.len() as f32 * style.line_height
    }

    pub fn width(&self) -> f32 {
        self.lines.iter().map(|line| line.width).fold(0.0, f32::max)
    }
}

impl Fonts {
    fn shape(&self, text: &str, style: &Style) -> (Vec<Glyph>, f32) {
        let face = self.face(style.weight);
        let scale = style.size / face.units_per_em() as f32;
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        let features: Vec<Feature> = if style.tabular { vec![Feature::from_str("tnum").expect("a valid feature")] } else { Vec::new() };
        let shaped = rustybuzz::shape(face, &features, buffer);
        let mut glyphs = Vec::new();
        let mut pen = 0.0;
        for (info, position) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
            glyphs.push(Glyph {
                id: info.glyph_id as u16,
                x: pen + position.x_offset as f32 * scale,
                y: -position.y_offset as f32 * scale,
            });
            pen += position.x_advance as f32 * scale + style.tracking;
        }
        let width = if glyphs.is_empty() { 0.0 } else { pen - style.tracking };
        (glyphs, width)
    }

    pub fn layout(&self, spans: &[Span], style: &Style, width: f32, max_lines: usize) -> Layout {
        let space = self.shape(" ", style).1;
        let mut lines = vec![Line::default()];
        let mut clipped = false;
        for word in words(spans) {
            let mut runs = Vec::new();
            let mut word_width = 0.0;
            for (text, emphasis) in word {
                let (glyphs, run_width) = self.shape(&text, style);
                runs.push(Run { glyphs, x: word_width, emphasis });
                word_width += run_width;
            }
            let line = lines.last_mut().expect("at least one line");
            let gap = if line.runs.is_empty() { 0.0 } else { space };
            if !line.runs.is_empty() && line.width + gap + word_width > width {
                lines.push(Line::default());
            }
            let line = lines.last_mut().expect("at least one line");
            let offset = if line.runs.is_empty() { 0.0 } else { line.width + space };
            for mut run in runs {
                run.x += offset;
                line.runs.push(run);
            }
            line.width = offset + word_width;
            if line.width > width + 0.01 {
                clipped = true;
            }
        }
        if lines.len() > max_lines {
            clipped = true;
            lines.truncate(max_lines);
        }
        Layout { lines, clipped }
    }

    pub fn outlines(&self, run: &Run, style: &Style, x: f32, baseline: f32) -> Option<tiny_skia::Path> {
        let face = self.face(style.weight);
        let scale = style.size / face.units_per_em() as f32;
        let mut outline = Outline { builder: PathBuilder::new(), scale, x: 0.0, y: 0.0 };
        for glyph in &run.glyphs {
            outline.x = x + run.x + glyph.x;
            outline.y = baseline + glyph.y;
            face.outline_glyph(GlyphId(glyph.id), &mut outline);
        }
        outline.builder.finish()
    }

    pub fn baseline(&self, style: &Style) -> f32 {
        let face = self.face(style.weight);
        let scale = style.size / face.units_per_em() as f32;
        let ascender = face.ascender() as f32 * scale;
        let content = (face.ascender() - face.descender()) as f32 * scale;
        (style.line_height - content) / 2.0 + ascender
    }
}

fn words(spans: &[Span]) -> Vec<Vec<(String, bool)>> {
    let mut words: Vec<Vec<(String, bool)>> = vec![Vec::new()];
    for span in spans {
        for (index, piece) in span.text.split(' ').enumerate() {
            if index > 0 && !words.last().expect("at least one word").is_empty() {
                words.push(Vec::new());
            }
            if !piece.is_empty() {
                words.last_mut().expect("at least one word").push((piece.to_string(), span.emphasis));
            }
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

struct Outline {
    builder: PathBuilder,
    scale: f32,
    x: f32,
    y: f32,
}

impl Outline {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.scale, self.y - y * self.scale)
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.builder.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.builder.line_to(x, y);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x, y) = self.point(x, y);
        self.builder.quad_to(x1, y1, x, y);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x2, y2) = self.point(x2, y2);
        let (x, y) = self.point(x, y);
        self.builder.cubic_to(x1, y1, x2, y2, x, y);
    }

    fn close(&mut self) {
        self.builder.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_emphasises_and_values_stay_literal() {
        let result = spans("Choose *{card}* now", &[("card", "a *star* {x}")]);
        assert_eq!(
            result,
            vec![
                Span { text: "Choose ".into(), emphasis: false },
                Span { text: "a *star* {x}".into(), emphasis: true },
                Span { text: " now".into(), emphasis: false },
            ]
        );
    }

    #[test]
    fn unknown_placeholders_stay_visible() {
        assert_eq!(spans("{missing}", &[]), plain("{missing}"));
    }

    #[test]
    fn words_keep_punctuation_after_emphasis_together() {
        let result = words(&spans("under *Discovered*.", &[]));
        assert_eq!(result.len(), 2);
        assert_eq!(result[1], vec![("Discovered".to_string(), true), (".".to_string(), false)]);
    }
}
