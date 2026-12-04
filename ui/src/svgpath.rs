use std::f32::consts::{FRAC_PI_2, TAU};

use tiny_skia::{Path, PathBuilder};

pub fn parse(data: &str) -> Option<Path> {
    let mut parser = Parser { bytes: data.as_bytes(), at: 0 };
    let mut builder = PathBuilder::new();
    let mut pen = (0.0f32, 0.0f32);
    let mut start = pen;
    let mut previous = None;
    while let Some(command) = parser.command(previous)? {
        let relative = command.is_ascii_lowercase();
        let origin = if relative { pen } else { (0.0, 0.0) };
        previous = Some(command);
        match command.to_ascii_uppercase() {
            b'M' => {
                pen = parser.point(origin)?;
                start = pen;
                builder.move_to(pen.0, pen.1);
                previous = Some(if relative { b'l' } else { b'L' });
            }
            b'L' => {
                pen = parser.point(origin)?;
                builder.line_to(pen.0, pen.1);
            }
            b'H' => {
                pen.0 = origin.0 + parser.number()?;
                builder.line_to(pen.0, pen.1);
            }
            b'V' => {
                pen.1 = origin.1 + parser.number()?;
                builder.line_to(pen.0, pen.1);
            }
            b'Q' => {
                let control = parser.point(origin)?;
                pen = parser.point(origin)?;
                builder.quad_to(control.0, control.1, pen.0, pen.1);
            }
            b'C' => {
                let first = parser.point(origin)?;
                let second = parser.point(origin)?;
                pen = parser.point(origin)?;
                builder.cubic_to(first.0, first.1, second.0, second.1, pen.0, pen.1);
            }
            b'A' => {
                let radii = (parser.number()?, parser.number()?);
                let rotation = parser.number()?;
                let large = parser.flag()?;
                let sweep = parser.flag()?;
                let end = parser.point(origin)?;
                arc(&mut builder, pen, radii, rotation, large, sweep, end);
                pen = end;
            }
            b'Z' => {
                builder.close();
                pen = start;
                previous = None;
            }
            _ => return None,
        }
    }
    builder.finish()
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn skip_separators(&mut self) {
        while self.at < self.bytes.len() && (self.bytes[self.at].is_ascii_whitespace() || self.bytes[self.at] == b',') {
            self.at += 1;
        }
    }

    fn command(&mut self, previous: Option<u8>) -> Option<Option<u8>> {
        self.skip_separators();
        let Some(&next) = self.bytes.get(self.at) else {
            return Some(None);
        };
        if next.is_ascii_alphabetic() {
            self.at += 1;
            return Some(Some(next));
        }
        previous.map(Some)
    }

    fn number(&mut self) -> Option<f32> {
        self.skip_separators();
        let begin = self.at;
        if matches!(self.bytes.get(self.at), Some(b'-' | b'+')) {
            self.at += 1;
        }
        let mut dot = false;
        while let Some(&byte) = self.bytes.get(self.at) {
            match byte {
                b'0'..=b'9' => self.at += 1,
                b'.' if !dot => {
                    dot = true;
                    self.at += 1;
                }
                _ => break,
            }
        }
        std::str::from_utf8(&self.bytes[begin..self.at]).ok()?.parse().ok()
    }

    fn flag(&mut self) -> Option<bool> {
        self.skip_separators();
        let flag = match self.bytes.get(self.at)? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.at += 1;
        Some(flag)
    }

    fn point(&mut self, origin: (f32, f32)) -> Option<(f32, f32)> {
        Some((origin.0 + self.number()?, origin.1 + self.number()?))
    }
}

fn arc(builder: &mut PathBuilder, from: (f32, f32), radii: (f32, f32), rotation: f32, large: bool, sweep: bool, to: (f32, f32)) {
    if from == to {
        return;
    }
    let (mut rx, mut ry) = (radii.0.abs(), radii.1.abs());
    if rx == 0.0 || ry == 0.0 {
        builder.line_to(to.0, to.1);
        return;
    }
    let (sin, cos) = rotation.to_radians().sin_cos();
    let half = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
    let x1 = cos * half.0 + sin * half.1;
    let y1 = -sin * half.0 + cos * half.1;
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let numerator = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let denominator = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coefficient = (numerator / denominator).max(0.0).sqrt();
    if large == sweep {
        coefficient = -coefficient;
    }
    let centre_x1 = coefficient * rx * y1 / ry;
    let centre_y1 = -coefficient * ry * x1 / rx;
    let centre = (cos * centre_x1 - sin * centre_y1 + (from.0 + to.0) / 2.0, sin * centre_x1 + cos * centre_y1 + (from.1 + to.1) / 2.0);
    let start_vector = ((x1 - centre_x1) / rx, (y1 - centre_y1) / ry);
    let end_vector = ((-x1 - centre_x1) / rx, (-y1 - centre_y1) / ry);
    let start_angle = angle_between((1.0, 0.0), start_vector);
    let mut delta = angle_between(start_vector, end_vector);
    if !sweep && delta > 0.0 {
        delta -= TAU;
    } else if sweep && delta < 0.0 {
        delta += TAU;
    }
    let segments = (delta.abs() / FRAC_PI_2).ceil().max(1.0);
    let step = delta / segments;
    let handle = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |angle: f32| {
        let (s, c) = angle.sin_cos();
        (centre.0 + rx * c * cos - ry * s * sin, centre.1 + rx * c * sin + ry * s * cos)
    };
    let tangent = |angle: f32| {
        let (s, c) = angle.sin_cos();
        (-rx * s * cos - ry * c * sin, -rx * s * sin + ry * c * cos)
    };
    for index in 0..segments as usize {
        let a1 = start_angle + step * index as f32;
        let a2 = a1 + step;
        let (p1, d1, p2, d2) = (point(a1), tangent(a1), point(a2), tangent(a2));
        builder.cubic_to(p1.0 + handle * d1.0, p1.1 + handle * d1.1, p2.0 - handle * d2.0, p2.1 - handle * d2.1, p2.0, p2.1);
    }
}

fn angle_between(u: (f32, f32), v: (f32, f32)) -> f32 {
    (u.0 * v.1 - u.1 * v.0).atan2(u.0 * v.0 + u.1 * v.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relative_commands_and_implicit_lines() {
        let bounds = parse("M2 2l20 20 0-10h-4v4z").unwrap().bounds();
        assert_eq!((bounds.left(), bounds.top(), bounds.right(), bounds.bottom()), (2.0, 2.0, 22.0, 22.0));
    }

    #[test]
    fn a_half_circle_arc_reaches_its_radius() {
        let bounds = parse("M0 10A10 10 0 0 1 20 10").unwrap().bounds();
        assert!((bounds.top() - 0.0).abs() < 0.01);
        assert!((bounds.right() - 20.0).abs() < 0.01);
    }

    #[test]
    fn reads_compact_numbers() {
        let bounds = parse("M12 7.5h.01L1.7-3").unwrap().bounds();
        assert!((bounds.right() - 12.01).abs() < 0.001);
        assert_eq!(bounds.top(), -3.0);
    }

    #[test]
    fn rejects_unknown_commands() {
        assert!(parse("M0 0X1 1").is_none());
    }
}
