use crate::touch::Contact;

pub const WIDTH: i32 = 480;
pub const STRIP: i32 = 12;
pub const SCRIM_LEVELS: usize = 32;
pub const SCRIM_ALPHA: u8 = 115;

pub type Rows = (u32, u32);

pub fn joined(first: Option<Rows>, second: Option<Rows>) -> Option<Rows> {
    match (first, second) {
        (Some(first), Some(second)) => Some((first.0.min(second.0), first.1.max(second.1))),
        (rows, None) | (None, rows) => rows,
    }
}

const PULL_START: f64 = 9.0;
const OPEN_AT: f64 = 144.0;
const CLOSE_AT: f64 = 72.0;
const FLICK: f64 = 0.6;
const FLICK_FROM: f64 = 36.0;
const OPEN_MS: f64 = 220.0;
const CLOSE_MS: f64 = 150.0;
const ARMED_MS: f64 = 2000.0;
const SAMPLE_MS: f64 = 80.0;
const STEEP: f64 = 2.0;
const SLIDER_STEEP: f64 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn union(self, other: Rect) -> Rect {
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Rect { x: left, y: top, width: right - left, height: bottom - top }
    }

    fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x as f64 && x < (self.x + self.width) as f64 && y >= self.y as f64 && y < (self.y + self.height) as f64
    }
}

pub const SLIDERS: [Rect; 2] = [Rect { x: 30, y: 100, width: 420, height: 40 }, Rect { x: 30, y: 190, width: 420, height: 40 }];
pub const SLIDER_KNOB: i32 = 40;
pub const SLIDER_RANGE: i32 = 420 - SLIDER_KNOB;

pub fn knob(slider: usize, value: i32) -> Rect {
    let track = SLIDERS[slider];
    Rect { x: track.x + value.clamp(0, SLIDER_RANGE), y: track.y, width: SLIDER_KNOB, height: track.height }
}

pub fn slider_value(slider: usize, x: f64) -> i32 {
    ((x - SLIDERS[slider].x as f64 - SLIDER_KNOB as f64 / 2.0).round() as i32).clamp(0, SLIDER_RANGE)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub source_y: i32,
    pub height: i32,
}

pub fn crop(edge: i32) -> Crop {
    let edge = edge.clamp(0, WIDTH);
    if edge == 0 {
        Crop { source_y: WIDTH, height: 1 }
    } else {
        Crop { source_y: WIDTH - edge, height: edge }
    }
}

pub fn scrim_level(edge: i32) -> Option<usize> {
    if edge <= 0 || edge >= WIDTH {
        return None;
    }
    Some((edge as usize * SCRIM_LEVELS / WIDTH as usize).min(SCRIM_LEVELS - 1))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrim {
    pub level: usize,
    pub top: i32,
    pub height: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layers {
    pub crop: Crop,
    pub opaque_height: i32,
    pub scrim: Option<Scrim>,
    pub parent: Option<Rect>,
}

pub fn layers(edge: i32, full: bool, covering: bool) -> Layers {
    let edge = edge.clamp(0, WIDTH);
    let parent_height = if full { WIDTH } else { STRIP };
    Layers {
        crop: crop(edge),
        opaque_height: edge,
        scrim: scrim_level(edge).map(|level| Scrim { level, top: edge, height: WIDTH - edge }),
        parent: (!covering).then_some(Rect { x: 0, y: 0, width: WIDTH, height: parent_height }),
    }
}

pub fn scrim_alpha(level: usize) -> u8 {
    (SCRIM_ALPHA as usize * (level + 1) / SCRIM_LEVELS) as u8
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub edge: i32,
    pub full: bool,
    pub sliders: [i32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    Armed { x: f64, y: f64 },
    PullStarted { after_ms: f64 },
    Ended(&'static str),
    Released { edge: i32, velocity: f64, opens: bool },
    Caught { edge: i32 },
    ClosingStarted,
    SliderStarted(usize),
    Opened,
    Closed,
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Idle,
    Armed { id: i32, x: f64, y: f64, at: f64 },
    Pulling { id: i32, offset: f64 },
    Settling { from: f64, to: f64, at: f64 },
    Open,
    Pressed { id: i32, x: f64, y: f64 },
    Closing { id: i32, start: f64 },
    Slider { id: i32, index: usize, x: f64, y: f64, dragging: bool },
    Dead { id: i32 },
}

pub struct Recognizer {
    mode: Mode,
    edge: f64,
    sliders: [i32; 2],
    samples: Vec<(f64, f64)>,
    notes: Vec<Note>,
}

impl Default for Recognizer {
    fn default() -> Self {
        Recognizer { mode: Mode::Idle, edge: 0.0, sliders: [SLIDER_RANGE / 2, SLIDER_RANGE / 3], samples: Vec::new(), notes: Vec::new() }
    }
}

fn ease(progress: f64) -> f64 {
    1.0 - (1.0 - progress.clamp(0.0, 1.0)).powi(3)
}

impl Recognizer {
    pub fn frame(&self) -> Frame {
        let full = self.edge >= 1.0 || !matches!(self.mode, Mode::Idle | Mode::Dead { .. });
        Frame { edge: (self.edge.round() as i32).clamp(0, WIDTH), full, sliders: self.sliders }
    }

    pub fn animating(&self) -> bool {
        matches!(self.mode, Mode::Settling { .. })
    }

    pub fn holding(&self) -> bool {
        matches!(self.mode, Mode::Armed { .. } | Mode::Pressed { .. })
    }

    pub fn drain(&mut self) -> Vec<Note> {
        std::mem::take(&mut self.notes)
    }

    #[cfg(test)]
    pub fn slider_dragging(&self) -> bool {
        matches!(self.mode, Mode::Slider { dragging: true, .. })
    }

    fn sample(&mut self, now: f64, y: f64) {
        self.samples.retain(|(at, _)| now - at <= SAMPLE_MS);
        self.samples.push((now, y));
    }

    fn velocity(&self, now: f64) -> f64 {
        match (self.samples.first(), self.samples.last()) {
            (Some(first), Some(last)) if last.0 > first.0 && now - last.0 <= SAMPLE_MS => (last.1 - first.1) / (last.0 - first.0),
            _ => 0.0,
        }
    }

    fn settle(&mut self, to: f64, now: f64) {
        self.mode = Mode::Settling { from: self.edge, to, at: now };
    }

    fn id(&self) -> Option<i32> {
        match self.mode {
            Mode::Armed { id, .. }
            | Mode::Pulling { id, .. }
            | Mode::Pressed { id, .. }
            | Mode::Closing { id, .. }
            | Mode::Slider { id, .. }
            | Mode::Dead { id } => Some(id),
            Mode::Idle | Mode::Settling { .. } | Mode::Open => None,
        }
    }

    pub fn advance(&mut self, now: f64) {
        match self.mode {
            Mode::Armed { at, id, .. } if now - at >= ARMED_MS => {
                self.notes.push(Note::Ended("armed timeout"));
                self.mode = Mode::Dead { id };
            }
            Mode::Settling { from, to, at } => {
                let duration = if to > from { OPEN_MS } else { CLOSE_MS };
                let progress = (now - at) / duration;
                self.edge = from + (to - from) * ease(progress);
                if progress >= 1.0 {
                    self.edge = to;
                    if to >= WIDTH as f64 {
                        self.mode = Mode::Open;
                        self.notes.push(Note::Opened);
                    } else {
                        self.mode = Mode::Idle;
                        self.notes.push(Note::Closed);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn touch(&mut self, contact: Contact, now: f64) {
        match contact {
            Contact::Down { id, x, y } => self.down(id, x, y, now),
            Contact::Motion { id, x, y } => self.motion(id, x, y, now),
            Contact::Up { id } => self.up(id, now),
            Contact::Cancel => self.cancel(now),
        }
    }

    fn cancel(&mut self, now: f64) {
        match self.mode {
            Mode::Pulling { .. } | Mode::Closing { .. } => {
                self.notes.push(Note::Ended("cancel"));
                let to = if self.edge >= OPEN_AT { WIDTH as f64 } else { 0.0 };
                self.settle(to, now);
            }
            Mode::Idle | Mode::Settling { .. } | Mode::Open => {}
            _ => {
                self.notes.push(Note::Ended("cancel"));
                self.mode = if self.edge > 0.0 { Mode::Open } else { Mode::Idle };
            }
        }
    }

    fn down(&mut self, id: i32, x: f64, y: f64, now: f64) {
        if let Some(held) = self.id() {
            if held != id {
                if let Mode::Armed { .. } = self.mode {
                    self.notes.push(Note::Ended("second finger"));
                    self.mode = Mode::Dead { id: held };
                }
            }
            return;
        }
        match self.mode {
            Mode::Idle => {
                if y < STRIP as f64 {
                    self.mode = Mode::Armed { id, x, y, at: now };
                    self.samples.clear();
                    self.sample(now, y);
                    self.notes.push(Note::Armed { x, y });
                }
            }
            Mode::Settling { .. } => {
                self.mode = Mode::Pulling { id, offset: self.edge - y };
                self.samples.clear();
                self.sample(now, y);
                self.notes.push(Note::Caught { edge: self.edge.round() as i32 });
            }
            Mode::Open => {
                let slider = SLIDERS.iter().position(|track| track.contains(x, y));
                self.samples.clear();
                self.sample(now, y);
                self.mode = match slider {
                    Some(index) => Mode::Slider { id, index, x, y, dragging: false },
                    None => Mode::Pressed { id, x, y },
                };
            }
            _ => {}
        }
    }

    fn motion(&mut self, id: i32, x: f64, y: f64, now: f64) {
        if self.id() != Some(id) {
            return;
        }
        match self.mode {
            Mode::Armed { x: x0, y: y0, at, .. } => {
                let (dx, dy) = (x - x0, y - y0);
                self.sample(now, y);
                if dy >= PULL_START && dy >= STEEP * dx.abs() {
                    self.notes.push(Note::PullStarted { after_ms: now - at });
                    self.edge = y;
                    self.mode = Mode::Pulling { id, offset: 0.0 };
                } else if dx.abs() >= PULL_START || dy.abs() >= PULL_START {
                    self.notes.push(Note::Ended("not a pull"));
                    self.mode = Mode::Dead { id };
                }
            }
            Mode::Pulling { offset, .. } => {
                self.sample(now, y);
                self.edge = (y + offset).clamp(1.0, WIDTH as f64);
            }
            Mode::Pressed { x: x0, y: y0, .. } => {
                let (dx, dy) = (x - x0, y - y0);
                self.sample(now, y);
                if -dy >= PULL_START && -dy >= STEEP * dx.abs() {
                    self.notes.push(Note::ClosingStarted);
                    self.mode = Mode::Closing { id, start: y };
                } else if dx.abs() >= PULL_START || dy.abs() >= PULL_START {
                    self.mode = Mode::Dead { id };
                }
            }
            Mode::Closing { start, .. } => {
                self.sample(now, y);
                self.edge = (WIDTH as f64 + (y - start)).clamp(1.0, WIDTH as f64);
            }
            Mode::Slider { index, x: x0, y: y0, dragging, .. } => {
                if dragging {
                    self.sliders[index] = slider_value(index, x);
                } else {
                    let (dx, dy) = (x - x0, y - y0);
                    if dx.abs().max(dy.abs()) >= PULL_START {
                        if dy.abs() > SLIDER_STEEP * dx.abs() {
                            self.mode = Mode::Dead { id };
                        } else {
                            self.notes.push(Note::SliderStarted(index));
                            self.mode = Mode::Slider { id, index, x: x0, y: y0, dragging: true };
                            self.sliders[index] = slider_value(index, x);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn up(&mut self, id: i32, now: f64) {
        if self.id() != Some(id) {
            return;
        }
        let velocity = self.velocity(now);
        match self.mode {
            Mode::Armed { .. } => {
                self.notes.push(Note::Ended("lift without a pull"));
                self.mode = Mode::Idle;
            }
            Mode::Dead { .. } => {
                self.mode = if self.edge > 0.0 { Mode::Open } else { Mode::Idle };
            }
            Mode::Pulling { .. } => {
                let flick_down = velocity >= FLICK && self.edge >= FLICK_FROM;
                let flick_up = velocity <= -FLICK;
                let opens = flick_down || (!flick_up && self.edge >= OPEN_AT);
                self.notes.push(Note::Released { edge: self.edge.round() as i32, velocity, opens });
                self.settle(if opens { WIDTH as f64 } else { 0.0 }, now);
            }
            Mode::Pressed { .. } | Mode::Slider { .. } => self.mode = Mode::Open,
            Mode::Closing { .. } => {
                let travelled = WIDTH as f64 - self.edge;
                let closes = velocity <= -FLICK || (velocity < FLICK && travelled >= CLOSE_AT);
                self.notes.push(Note::Released { edge: self.edge.round() as i32, velocity, opens: !closes });
                self.settle(if closes { 0.0 } else { WIDTH as f64 }, now);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_join_into_the_smallest_range_that_holds_both() {
        assert_eq!(joined(None, None), None);
        assert_eq!(joined(Some((10, 20)), None), Some((10, 20)));
        assert_eq!(joined(None, Some((10, 20))), Some((10, 20)));
        assert_eq!(joined(Some((10, 20)), Some((40, 50))), Some((10, 50)));
        assert_eq!(joined(Some((10, 60)), Some((20, 30))), Some((10, 60)));
    }

    fn pull_to(recognizer: &mut Recognizer, y_end: f64, step_ms: f64) -> f64 {
        let mut now = 1000.0;
        recognizer.touch(Contact::Down { id: 1, x: 240.0, y: 3.0 }, now);
        let mut y = 3.0;
        while y < y_end {
            y = (y + 8.0).min(y_end);
            now += step_ms;
            recognizer.touch(Contact::Motion { id: 1, x: 240.0, y }, now);
        }
        now
    }

    fn settle(recognizer: &mut Recognizer, from: f64) {
        let mut now = from;
        while recognizer.animating() {
            now += 8.0;
            recognizer.advance(now);
        }
    }

    #[test]
    fn crop_never_leaves_the_buffer_and_keeps_one_pixel_at_rest() {
        for edge in -5..=WIDTH + 5 {
            let crop = crop(edge);
            assert!(crop.height >= 1);
            assert!(crop.source_y >= 0 && crop.source_y + crop.height <= WIDTH + 1);
        }
        assert_eq!(crop(0), Crop { source_y: 480, height: 1 });
        assert_eq!(crop(1), Crop { source_y: 479, height: 1 });
        assert_eq!(crop(480), Crop { source_y: 0, height: 480 });
    }

    #[test]
    fn the_scrim_steps_stay_in_range_and_vanish_at_the_ends() {
        assert_eq!(scrim_level(0), None);
        assert_eq!(scrim_level(480), None);
        assert_eq!(scrim_level(1), Some(0));
        assert_eq!(scrim_level(479), Some(31));
        assert!((1..480).all(|edge| scrim_level(edge).is_some_and(|level| level < SCRIM_LEVELS)));
        assert!(scrim_alpha(31) <= SCRIM_ALPHA);
    }

    #[test]
    fn a_pull_follows_the_finger_and_opens_past_the_threshold() {
        let mut recognizer = Recognizer::default();
        assert!(!recognizer.frame().full);
        let now = pull_to(&mut recognizer, 200.0, 8.0);
        assert!(recognizer.frame().full);
        assert_eq!(recognizer.frame().edge, 200);
        recognizer.touch(Contact::Up { id: 1 }, now + 400.0);
        settle(&mut recognizer, now + 400.0);
        assert_eq!(recognizer.frame().edge, 480);
        assert!(recognizer.drain().contains(&Note::Opened));
    }

    #[test]
    fn a_short_slow_pull_closes_again() {
        let mut recognizer = Recognizer::default();
        let now = pull_to(&mut recognizer, 100.0, 40.0);
        recognizer.touch(Contact::Up { id: 1 }, now + 100.0);
        settle(&mut recognizer, now + 100.0);
        assert_eq!(recognizer.frame(), Frame { edge: 0, full: false, sliders: recognizer.frame().sliders });
    }

    #[test]
    fn a_fast_flick_opens_from_a_short_pull_and_a_flick_back_closes() {
        let mut recognizer = Recognizer::default();
        let now = pull_to(&mut recognizer, 60.0, 4.0);
        recognizer.touch(Contact::Up { id: 1 }, now + 1.0);
        assert!(recognizer.drain().iter().any(|note| matches!(note, Note::Released { opens: true, .. })));

        let mut recognizer = Recognizer::default();
        let mut now = pull_to(&mut recognizer, 300.0, 8.0);
        for y in [250.0, 200.0, 150.0, 100.0] {
            now += 8.0;
            recognizer.touch(Contact::Motion { id: 1, x: 240.0, y }, now);
        }
        recognizer.touch(Contact::Up { id: 1 }, now + 1.0);
        assert!(recognizer.drain().iter().any(|note| matches!(note, Note::Released { opens: false, .. })));
    }

    #[test]
    fn a_sideways_or_upward_start_ends_the_touch_with_nothing_shown() {
        let mut recognizer = Recognizer::default();
        recognizer.touch(Contact::Down { id: 1, x: 100.0, y: 3.0 }, 0.0);
        recognizer.touch(Contact::Motion { id: 1, x: 130.0, y: 5.0 }, 20.0);
        assert!(!recognizer.frame().full);
        assert_eq!(recognizer.frame().edge, 0);
        recognizer.touch(Contact::Up { id: 1 }, 40.0);
        assert!(recognizer.drain().contains(&Note::Ended("not a pull")));
    }

    #[test]
    fn a_sideways_wiggle_on_the_open_sheet_keeps_it_full_size() {
        let mut recognizer = Recognizer::default();
        let now = pull_to(&mut recognizer, 479.0, 8.0);
        recognizer.touch(Contact::Up { id: 1 }, now + 500.0);
        recognizer.advance(now + 2500.0);
        assert_eq!(recognizer.frame().edge, 480);
        recognizer.touch(Contact::Down { id: 2, x: 100.0, y: 400.0 }, now + 3000.0);
        recognizer.touch(Contact::Motion { id: 2, x: 160.0, y: 402.0 }, now + 3020.0);
        assert_eq!(recognizer.frame().edge, 480);
        assert!(recognizer.frame().full);
    }

    #[test]
    fn a_resting_hand_gives_up_after_two_seconds_and_a_second_finger_cancels() {
        let mut recognizer = Recognizer::default();
        recognizer.touch(Contact::Down { id: 1, x: 100.0, y: 3.0 }, 0.0);
        recognizer.advance(1999.0);
        assert!(recognizer.frame().full);
        recognizer.advance(2000.0);
        assert!(!recognizer.frame().full);

        let mut recognizer = Recognizer::default();
        recognizer.touch(Contact::Down { id: 1, x: 100.0, y: 3.0 }, 0.0);
        recognizer.touch(Contact::Down { id: 2, x: 300.0, y: 5.0 }, 10.0);
        assert!(!recognizer.frame().full);
    }

    #[test]
    fn a_finger_on_a_settling_sheet_catches_it_where_it_is() {
        let mut recognizer = Recognizer::default();
        let now = pull_to(&mut recognizer, 200.0, 8.0);
        recognizer.touch(Contact::Up { id: 1 }, now + 400.0);
        recognizer.advance(now + 400.0 + 50.0);
        let edge = recognizer.frame().edge;
        assert!(edge > 200 && edge < 480);
        recognizer.touch(Contact::Down { id: 2, x: 240.0, y: 300.0 }, now + 460.0);
        recognizer.touch(Contact::Motion { id: 2, x: 240.0, y: 310.0 }, now + 470.0);
        assert_eq!(recognizer.frame().edge, edge + 10);
    }

    #[test]
    fn a_swipe_up_from_the_open_sheet_closes_it_and_a_slider_takes_horizontal_drags() {
        let mut recognizer = Recognizer::default();
        let now = pull_to(&mut recognizer, 480.0, 8.0);
        recognizer.touch(Contact::Up { id: 1 }, now + 400.0);
        settle(&mut recognizer, now + 400.0);
        recognizer.touch(Contact::Down { id: 3, x: 240.0, y: 400.0 }, 5000.0);
        recognizer.touch(Contact::Motion { id: 3, x: 240.0, y: 380.0 }, 5010.0);
        recognizer.touch(Contact::Motion { id: 3, x: 240.0, y: 300.0 }, 5040.0);
        assert_eq!(recognizer.frame().edge, 400);
        recognizer.touch(Contact::Up { id: 3 }, 5100.0);
        settle(&mut recognizer, 5100.0);
        assert_eq!(recognizer.frame().edge, 0);

        let mut recognizer = Recognizer::default();
        let now = pull_to(&mut recognizer, 480.0, 8.0);
        recognizer.touch(Contact::Up { id: 1 }, now + 400.0);
        settle(&mut recognizer, now + 400.0);
        recognizer.touch(Contact::Down { id: 3, x: 100.0, y: 120.0 }, 5000.0);
        recognizer.touch(Contact::Motion { id: 3, x: 120.0, y: 121.0 }, 5010.0);
        recognizer.touch(Contact::Motion { id: 3, x: 300.0, y: 140.0 }, 5020.0);
        assert!(recognizer.slider_dragging());
        assert_eq!(recognizer.frame().sliders[0], slider_value(0, 300.0));
        assert_eq!(recognizer.frame().edge, 480);

        recognizer.touch(Contact::Up { id: 3 }, 5100.0);
        recognizer.touch(Contact::Down { id: 4, x: 100.0, y: 200.0 }, 5200.0);
        recognizer.touch(Contact::Motion { id: 4, x: 105.0, y: 230.0 }, 5210.0);
        recognizer.touch(Contact::Motion { id: 4, x: 105.0, y: 100.0 }, 5220.0);
        assert!(!recognizer.slider_dragging());
        assert_eq!(recognizer.frame().edge, 480);
    }

    #[test]
    fn the_knob_stays_inside_its_track_and_unions_cover_both_positions() {
        for (slider, track) in SLIDERS.iter().enumerate() {
            for value in [-10, 0, 100, SLIDER_RANGE, SLIDER_RANGE + 50] {
                let rect = knob(slider, value);
                assert!(rect.x >= track.x && rect.x + rect.width <= track.x + track.width);
            }
        }
        let union = knob(0, 10).union(knob(0, 200));
        assert_eq!((union.x, union.width), (SLIDERS[0].x + 10, 190 + SLIDER_KNOB));
    }

    #[test]
    fn the_layers_never_leave_their_buffers_or_have_an_empty_size() {
        for edge in -3..=WIDTH + 3 {
            for full in [false, true] {
                for covering in [false, true] {
                    let layers = layers(edge, full, covering);
                    assert!(layers.crop.source_y >= 0 && layers.crop.height >= 1, "{edge}");
                    assert!(layers.crop.source_y + layers.crop.height <= WIDTH + 1, "{edge}");
                    assert!(layers.opaque_height >= 0 && layers.opaque_height <= WIDTH, "{edge}");
                    if let Some(scrim) = layers.scrim {
                        assert!(scrim.level < SCRIM_LEVELS && scrim.height >= 1 && scrim.top >= 1, "{edge}");
                        assert_eq!(scrim.top + scrim.height, WIDTH, "{edge}");
                    }
                    if let Some(parent) = layers.parent {
                        assert!(parent.width > 0 && parent.height > 0, "{edge}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_closed_sheet_over_the_strip_is_one_transparent_row_and_the_parent_is_the_strip_until_a_touch() {
        let closed = layers(0, false, false);
        assert_eq!(closed.crop, Crop { source_y: WIDTH, height: 1 });
        assert_eq!((closed.opaque_height, closed.scrim), (0, None));
        assert_eq!(closed.parent, Some(Rect { x: 0, y: 0, width: WIDTH, height: STRIP }));
        assert_eq!(layers(0, true, false).parent, Some(Rect { x: 0, y: 0, width: WIDTH, height: WIDTH }));
    }

    #[test]
    fn an_open_sheet_has_no_scrim_and_a_covering_parent_is_left_alone() {
        let open = layers(WIDTH, true, true);
        assert_eq!(open.crop, Crop { source_y: 0, height: WIDTH });
        assert_eq!((open.opaque_height, open.scrim, open.parent), (WIDTH, None, None));
        let half = layers(240, true, true);
        assert_eq!(half.scrim, Some(Scrim { level: 16, top: 240, height: 240 }));
        assert_eq!(half.parent, None);
    }
}
