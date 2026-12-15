use std::io;
use std::path::Path;
use std::str::FromStr;

use rustybuzz::ttf_parser::{GlyphId, OutlineBuilder};
use rustybuzz::{Face, Feature, UnicodeBuffer};
use tiny_skia::PathBuilder;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Weight {
    ExtraLight,
    Light,
    Regular,
    Medium,
    SemiBold,
}

const FILES: [(Weight, &str); 5] = [
    (Weight::ExtraLight, "Inter-ExtraLightDigits.ttf"),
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
    pub break_after: &'static [char],
}

impl Style {
    pub fn new(weight: Weight, size: f32, line_height: f32) -> Style {
        Style { weight, size, line_height, tracking: 0.0, tabular: false, align: Align::Left, break_after: &[] }
    }

    pub fn align(self, align: Align) -> Style {
        Style { align, ..self }
    }

    pub fn tabular(self, tracking: f32) -> Style {
        Style { tabular: true, tracking, ..self }
    }

    pub fn break_after(self, break_after: &'static [char]) -> Style {
        Style { break_after, ..self }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub emphasis: bool,
    pub runtime: bool,
}

const ELLIPSIS: char = '\u{2026}';
const LEAST_KEPT_CLUSTERS: usize = 4;

pub fn plain(text: &str) -> Vec<Span> {
    vec![Span { text: text.to_string(), emphasis: false, runtime: false }]
}

pub fn runtime(text: &str) -> Vec<Span> {
    vec![Span { text: text.to_string(), emphasis: false, runtime: true }]
}

pub fn spans(template: &str, values: &[(&str, &str)]) -> Vec<Span> {
    fill(template, values, false)
}

pub fn runtime_spans(template: &str, values: &[(&str, &str)]) -> Vec<Span> {
    fill(template, values, true)
}

fn fill(template: &str, values: &[(&str, &str)], runtime: bool) -> Vec<Span> {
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
            Some((_, value)) if runtime => {
                push_span(&mut result, &mut current, emphasis);
                result.push(Span { text: value.to_string(), emphasis, runtime: true });
            }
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
        result.push(Span { text: std::mem::take(current), emphasis, runtime: false });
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
    pub shortened: bool,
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
        let layout = self.wrap(spans, style, width, max_lines);
        let Some(index) = spans.iter().rposition(|span| span.runtime) else {
            return layout;
        };
        if !layout.clipped {
            return layout;
        }
        let text = &spans[index].text;
        let ends = self.cluster_starts(text, style);
        let mut cuts = (0..ends.len())
            .rev()
            .filter(|&kept| readable_cut(text, &ends, kept))
            .map(|kept| (kept, self.wrap(&shortened(spans, index, ends[kept]), style, width, max_lines)));
        match cuts.find(|(_, layout)| !layout.clipped) {
            Some((kept, layout)) => Layout { clipped: kept < least_kept(text, &ends), shortened: true, ..layout },
            None => Layout { shortened: true, ..self.wrap(&shortened(spans, index, 0), style, width, max_lines) },
        }
    }

    fn cluster_starts(&self, text: &str, style: &Style) -> Vec<usize> {
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        let shaped = rustybuzz::shape(self.face(style.weight), &[], buffer);
        let mut starts: Vec<usize> = shaped.glyph_infos().iter().map(|info| info.cluster as usize).chain([0]).collect();
        starts.sort_unstable();
        starts.dedup();
        starts
    }

    fn wrap(&self, spans: &[Span], style: &Style, width: f32, max_lines: usize) -> Layout {
        let space = self.shape(" ", style).1;
        let mut lines = vec![Line::default()];
        let mut clipped = false;
        for word in words(spans) {
            let whole = self.shape_word(&word, style);
            let pieces = if whole.1 > width && !style.break_after.is_empty() {
                pieces(&word, style.break_after).iter().map(|piece| self.shape_word(piece, style)).collect()
            } else {
                vec![whole]
            };
            for (index, (runs, piece_width)) in pieces.into_iter().enumerate() {
                let line = lines.last_mut().expect("at least one line");
                let gap = if line.runs.is_empty() || index > 0 { 0.0 } else { space };
                if !line.runs.is_empty() && line.width + gap + piece_width > width + 0.01 {
                    lines.push(Line::default());
                }
                let line = lines.last_mut().expect("at least one line");
                let offset = if line.runs.is_empty() { 0.0 } else { line.width + gap };
                for mut run in runs {
                    run.x += offset;
                    line.runs.push(run);
                }
                line.width = offset + piece_width;
                if line.width > width + 0.01 {
                    clipped = true;
                }
            }
        }
        if lines.len() > max_lines {
            clipped = true;
            lines.truncate(max_lines);
        }
        Layout { lines, clipped, shortened: false }
    }

    fn shape_word(&self, word: &[(String, bool)], style: &Style) -> (Vec<Run>, f32) {
        let mut runs = Vec::new();
        let mut word_width = 0.0;
        for (text, emphasis) in word {
            let (glyphs, run_width) = self.shape(text, style);
            runs.push(Run { glyphs, x: word_width, emphasis: *emphasis });
            word_width += run_width;
        }
        (runs, word_width)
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

    pub fn ink_box(&self, text: &str, style: &Style) -> Option<InkBox> {
        let face = self.face(style.weight);
        let scale = style.size / face.units_per_em() as f32;
        let (glyphs, _) = self.shape(text, style);
        glyphs
            .iter()
            .filter_map(|glyph| {
                face.glyph_bounding_box(GlyphId(glyph.id)).map(|bounds| InkBox {
                    left: glyph.x + bounds.x_min as f32 * scale,
                    right: glyph.x + bounds.x_max as f32 * scale,
                    top: glyph.y - bounds.y_max as f32 * scale,
                    bottom: glyph.y - bounds.y_min as f32 * scale,
                })
            })
            .reduce(InkBox::union)
    }

    pub fn ink(&self, text: &str, style: &Style) -> Option<(f32, f32)> {
        let face = self.face(style.weight);
        let scale = style.size / face.units_per_em() as f32;
        let (glyphs, _) = self.shape(text, style);
        let edges = |glyph: &Glyph| {
            face.glyph_bounding_box(GlyphId(glyph.id))
                .map(|bounds| (glyph.x + bounds.x_min as f32 * scale, glyph.x + bounds.x_max as f32 * scale))
        };
        Some((glyphs.iter().find_map(edges)?.0, glyphs.iter().rev().find_map(edges)?.1))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct InkBox {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

impl InkBox {
    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    fn union(self, other: InkBox) -> InkBox {
        InkBox {
            left: self.left.min(other.left),
            right: self.right.max(other.right),
            top: self.top.min(other.top),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

fn readable_cut(text: &str, ends: &[usize], kept: usize) -> bool {
    let ends_in_space = |count: usize| text[..ends[count]].ends_with(char::is_whitespace);
    !ends_in_space(kept) && !(kept >= 1 && ends_in_space(kept - 1)) && !text[..ends[kept]].ends_with(ELLIPSIS)
}

fn least_kept(text: &str, ends: &[usize]) -> usize {
    let start = text.len() - text.trim_start().len();
    let first_word = text[start..].find(char::is_whitespace).map_or(text.len(), |index| start + index);
    let leading = ends.iter().filter(|&&end| end < start).count();
    let word = ends.iter().filter(|&&end| (start..first_word).contains(&end)).count();
    leading + LEAST_KEPT_CLUSTERS.min(word).max(1)
}

fn shortened(spans: &[Span], index: usize, end: usize) -> Vec<Span> {
    let ellipsis_follows = spans.get(index + 1).is_some_and(|next| next.text.starts_with(ELLIPSIS));
    let mut result = spans.to_vec();
    let text = &mut result[index].text;
    text.truncate(end);
    text.truncate(text.trim_end().len());
    if !ellipsis_follows {
        text.push(ELLIPSIS);
    }
    result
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

fn pieces(word: &[(String, bool)], break_after: &[char]) -> Vec<Vec<(String, bool)>> {
    let characters: Vec<(char, bool)> =
        word.iter().flat_map(|(text, emphasis)| text.chars().map(|character| (character, *emphasis))).collect();
    let mut pieces: Vec<Vec<(String, bool)>> = vec![Vec::new()];
    for (index, &(character, emphasis)) in characters.iter().enumerate() {
        let piece = pieces.last_mut().expect("at least one piece");
        match piece.last_mut() {
            Some((text, last_emphasis)) if *last_emphasis == emphasis => text.push(character),
            _ => piece.push((character.to_string(), emphasis)),
        }
        let next_breaks = characters.get(index + 1).is_some_and(|(next, _)| break_after.contains(next));
        if break_after.contains(&character) && !next_breaks {
            pieces.push(Vec::new());
        }
    }
    pieces.retain(|piece| !piece.is_empty());
    pieces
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
                Span { text: "Choose ".into(), emphasis: false, runtime: false },
                Span { text: "a *star* {x}".into(), emphasis: true, runtime: false },
                Span { text: " now".into(), emphasis: false, runtime: false },
            ]
        );
    }

    #[test]
    fn runtime_values_are_spans_of_their_own() {
        let result = runtime_spans("No Wi-Fi · *{ssid}*!", &[("ssid", "Home")]);
        assert_eq!(
            result,
            vec![
                Span { text: "No Wi-Fi · ".into(), emphasis: false, runtime: false },
                Span { text: "Home".into(), emphasis: true, runtime: true },
                Span { text: "!".into(), emphasis: false, runtime: false },
            ]
        );
    }

    #[test]
    fn a_shortened_value_ends_in_one_ellipsis() {
        let texts = |spans: Vec<Span>| spans.into_iter().map(|span| span.text).collect::<Vec<_>>();
        let template = runtime_spans("Wi-Fi {ssid}", &[("ssid", "Novak 2.4G")]);
        assert_eq!(texts(shortened(&template, 1, 6)), ["Wi-Fi ", "Novak\u{2026}"]);
        let template = runtime_spans("Connecting to {ssid}\u{2026}", &[("ssid", "Vodafone-ABCD")]);
        assert_eq!(texts(shortened(&template, 1, 8)), ["Connecting to ", "Vodafone", "\u{2026}"]);
    }

    #[test]
    fn a_cut_never_ends_in_a_space_or_a_lone_letter() {
        let text = "Abc Defgh";
        let ends: Vec<usize> = (0..text.len()).collect();
        let readable: Vec<usize> = (0..ends.len()).filter(|&kept| readable_cut(text, &ends, kept)).collect();
        assert_eq!(readable, [0, 1, 2, 3, 6, 7, 8]);
        let text = "A   Bcdef";
        let ends: Vec<usize> = (0..text.len()).collect();
        assert!((2..=5).all(|kept| !readable_cut(text, &ends, kept)));
        let text = "Síť\u{a0}Nováků";
        let ends: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
        assert!(readable_cut(text, &ends, 3));
        assert!(!readable_cut(text, &ends, 4));
        assert!(!readable_cut(text, &ends, 5));
        assert!(readable_cut(text, &ends, 6));
    }

    #[test]
    fn a_short_first_word_lowers_the_minimum() {
        let ends = |text: &str| -> Vec<usize> { text.char_indices().map(|(index, _)| index).collect() };
        assert_eq!(least_kept("Ab Cdefgh", &ends("Ab Cdefgh")), 2);
        assert_eq!(least_kept("Vodafone-Homebox", &ends("Vodafone-Homebox")), LEAST_KEPT_CLUSTERS);
    }

    #[test]
    fn leading_whitespace_does_not_count_as_kept() {
        let ends = |text: &str| -> Vec<usize> { text.char_indices().map(|(index, _)| index).collect() };
        assert_eq!(least_kept("  Vodafone", &ends("  Vodafone")), 2 + LEAST_KEPT_CLUSTERS);
        assert_eq!(least_kept("\u{a0}Ab Cdefgh", &ends("\u{a0}Ab Cdefgh")), 1 + 2);
        assert_eq!(least_kept(" ", &ends(" ")), 2);
        assert_eq!(least_kept("", &ends("")), 1);
    }

    #[test]
    fn a_cut_never_ends_in_an_ellipsis() {
        let text = "Ab\u{2026}cdef";
        let ends: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
        assert!(readable_cut(text, &ends, 2));
        assert!(!readable_cut(text, &ends, 3));
        assert!(readable_cut(text, &ends, 4));
    }

    #[test]
    fn unknown_placeholders_stay_visible() {
        assert_eq!(spans("{missing}", &[]), plain("{missing}"));
    }

    #[test]
    fn a_word_breaks_after_each_separator() {
        let word = vec![("2001:db8:".to_string(), false), ("1.2+g9".to_string(), true)];
        let texts: Vec<Vec<String>> =
            pieces(&word, &[':', '.', '+']).into_iter().map(|piece| piece.into_iter().map(|(text, _)| text).collect()).collect();
        assert_eq!(texts, [vec!["2001:"], vec!["db8:"], vec!["1."], vec!["2+"], vec!["g9"]]);
        assert_eq!(pieces(&word, &[':', '.', '+'])[4], vec![("g9".to_string(), true)]);
        let word = vec![("ab".to_string(), false), ("cd:".to_string(), true), ("ef".to_string(), false)];
        assert_eq!(pieces(&word, &[':']), [vec![("ab".to_string(), false), ("cd:".to_string(), true)], vec![("ef".to_string(), false)]]);
        assert_eq!(pieces(&word, &[]), vec![word]);
    }

    #[test]
    fn a_run_of_separators_stays_together() {
        let texts = |word: Vec<(String, bool)>| -> Vec<String> {
            pieces(&word, &[':', '.', '+']).into_iter().map(|piece| piece.into_iter().map(|(text, _)| text).collect()).collect()
        };
        assert_eq!(texts(vec![("2a02:c0::1".to_string(), false)]), ["2a02:", "c0::", "1"]);
        assert_eq!(texts(vec![("a:".to_string(), false), (":b".to_string(), true)]), ["a::", "b"]);
        assert_eq!(texts(vec![("::1".to_string(), false)]), ["::", "1"]);
    }

    #[test]
    fn words_keep_punctuation_after_emphasis_together() {
        let result = words(&spans("under *Discovered*.", &[]));
        assert_eq!(result.len(), 2);
        assert_eq!(result[1], vec![("Discovered".to_string(), true), (".".to_string(), false)]);
    }
}
