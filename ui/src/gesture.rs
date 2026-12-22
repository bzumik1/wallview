use crate::control::{self, Layout, Slider, Target, SHEET, STRIP};
use crate::touch::Contact;

pub const SCALE: f64 = 1.5;
const PULL_START: f64 = 6.0;
const PULL_STEEP: f64 = 2.0;
const CLOSE_START: f64 = 8.0;
const SLIDER_START: f64 = 6.0;
const SLIDER_STEEP: f64 = 1.5;
const FLICK: f64 = 0.4;
const FLICK_DOWN_FROM: f64 = 24.0;
const FLICK_UP_FROM: f64 = 296.0;
const PULL_OPENS_AT: f64 = 96.0;
const CAUGHT_OPENS_AT: f64 = 160.0;
const SWIPE_CLOSES_AT: f64 = 272.0;
const CLOSE_CLOSES_AT: f64 = 312.0;
const WINDOW_MS: f64 = 80.0;
const ARMED_MS: f64 = 2000.0;
const REST_MS: f64 = 30_000.0;
const REST_SLOP: f64 = 6.0;
const OPEN_MS: f64 = 220.0;
const CLOSE_MS: f64 = 150.0;
const OPEN_MIN_MS: f64 = 90.0;
const CLOSE_MIN_MS: f64 = 80.0;
const MIN_EDGE: f64 = 1.0 / SCALE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Pull,
    Caught,
    Swipe,
    Close,
}

pub fn opens(origin: Origin, edge: f64, velocity: f64) -> bool {
    if velocity >= FLICK && edge >= FLICK_DOWN_FROM {
        return true;
    }
    if velocity <= -FLICK && edge <= FLICK_UP_FROM {
        return false;
    }
    match origin {
        Origin::Pull => edge >= PULL_OPENS_AT,
        Origin::Caught => edge >= CAUGHT_OPENS_AT,
        Origin::Swipe => edge > SWIPE_CLOSES_AT,
        Origin::Close => edge > CLOSE_CLOSES_AT,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Start,
    Drag,
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    PullStarted { after_ms: f64 },
    Caught,
    Released { edge: f64, velocity: f64, opens: bool },
    Ended(&'static str),
    Opened,
    Closed,
    Tap { target: Target, x: f64 },
    Slider { slider: Slider, phase: Phase, from: f64, x: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub edge: i32,
    pub full: bool,
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Idle,
    Armed { id: i32, x: f64, y: f64, since: f64 },
    Dragging { id: i32, offset: f64, origin: Origin },
    Settling { from: f64, to: f64, at: f64 },
    Open,
    Pressed { id: i32, x: f64, y: f64, target: Target },
    Swiping { id: i32, start: f64, origin: Origin },
    Slider { id: i32, slider: Slider, x: f64, y: f64, dragging: bool },
    Dead { id: i32 },
}

#[derive(Clone, Copy)]
struct Anchor {
    x: f64,
    y: f64,
    since: f64,
}

pub struct Recognizer {
    mode: Mode,
    edge: f64,
    history: Vec<(f64, f64)>,
    anchor: Option<Anchor>,
    outputs: Vec<Output>,
    layout: Layout,
}

impl Default for Recognizer {
    fn default() -> Self {
        Recognizer { mode: Mode::Idle, edge: 0.0, history: Vec::new(), anchor: None, outputs: Vec::new(), layout: Layout::default() }
    }
}

fn ease(progress: f64) -> f64 {
    1.0 - (1.0 - progress.clamp(0.0, 1.0)).powi(3)
}

fn duration(from: f64, to: f64) -> f64 {
    if to > from {
        (OPEN_MS * (to - from) / SHEET).max(OPEN_MIN_MS)
    } else {
        (CLOSE_MS * (from - to) / SHEET).max(CLOSE_MIN_MS)
    }
}

impl Recognizer {
    pub fn frame(&self) -> Frame {
        let edge = (self.edge * SCALE).round().clamp(0.0, SHEET * SCALE) as i32;
        Frame { edge, full: edge >= 1 || !matches!(self.mode, Mode::Idle | Mode::Dead { .. }) }
    }

    pub fn set_layout(&mut self, layout: Layout) {
        if let Mode::Pressed { id, target: target @ Target::Segment(_), x, y } = self.mode {
            if control::target_at(&layout, x, y) != target {
                self.mode = Mode::Dead { id };
            }
        }
        self.layout = layout;
    }

    pub fn animating(&self) -> bool {
        matches!(self.mode, Mode::Settling { .. })
    }

    pub fn holding(&self) -> bool {
        self.id().is_some()
    }

    pub fn touched(&self) -> Option<Target> {
        match self.mode {
            Mode::Pressed { target, .. } => Some(target),
            Mode::Slider { slider, .. } => Some(Target::Slider(slider)),
            _ => None,
        }
    }

    pub fn drain(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.outputs)
    }

    fn id(&self) -> Option<i32> {
        match self.mode {
            Mode::Armed { id, .. }
            | Mode::Dragging { id, .. }
            | Mode::Pressed { id, .. }
            | Mode::Swiping { id, .. }
            | Mode::Slider { id, .. }
            | Mode::Dead { id } => Some(id),
            Mode::Idle | Mode::Settling { .. } | Mode::Open => None,
        }
    }

    fn begin(&mut self, x: f64, y: f64, now: f64) {
        self.anchor = Some(Anchor { x, y, since: now });
        self.history.clear();
        self.history.push((now, self.edge));
    }

    fn move_edge(&mut self, edge: f64, now: f64) {
        self.edge = edge.clamp(MIN_EDGE, SHEET);
        self.history.push((now, self.edge));
    }

    fn velocity(&self, now: f64) -> f64 {
        let Some(&(began, from)) = self.history.first() else {
            return 0.0;
        };
        if now - began < WINDOW_MS {
            return if now > began { (self.edge - from) / (now - began) } else { 0.0 };
        }
        let before = self.history.iter().rev().find(|(at, _)| *at <= now - WINDOW_MS).map_or(from, |(_, edge)| *edge);
        (self.edge - before) / WINDOW_MS
    }

    fn settle(&mut self, to: f64, now: f64) {
        self.anchor = None;
        self.mode = Mode::Settling { from: self.edge, to, at: now };
    }

    fn rest(&mut self) {
        self.anchor = None;
        self.mode = if self.edge >= SHEET { Mode::Open } else { Mode::Idle };
    }

    fn release(&mut self, origin: Origin, velocity: f64, now: f64) {
        let opens = opens(origin, self.edge, velocity);
        self.outputs.push(Output::Released { edge: self.edge, velocity, opens });
        self.settle(if opens { SHEET } else { 0.0 }, now);
    }

    pub fn touch(&mut self, contact: Contact, now: f64) {
        match contact {
            Contact::Down { id, x, y } => self.down(id, x / SCALE, y / SCALE, now),
            Contact::Motion { id, x, y } => self.motion(id, x / SCALE, y / SCALE, now),
            Contact::Up { id } => self.up(id, now),
            Contact::Cancel => self.cancel(now),
        }
    }

    fn cancel(&mut self, now: f64) {
        match self.mode {
            Mode::Dragging { origin, .. } | Mode::Swiping { origin, .. } => {
                self.outputs.push(Output::Ended("cancel"));
                self.release(origin, 0.0, now);
            }
            Mode::Armed { .. } => {
                self.outputs.push(Output::Ended("cancel"));
                self.rest();
            }
            Mode::Slider { slider, x, dragging: true, .. } => {
                self.outputs.push(Output::Slider { slider, phase: Phase::End, from: x, x });
                self.rest();
            }
            Mode::Pressed { .. } | Mode::Slider { .. } | Mode::Dead { .. } => self.rest(),
            Mode::Idle | Mode::Settling { .. } | Mode::Open => {}
        }
    }

    fn down(&mut self, id: i32, x: f64, y: f64, now: f64) {
        if let Some(held) = self.id() {
            if held != id {
                match self.mode {
                    Mode::Armed { .. } => {
                        self.outputs.push(Output::Ended("second finger"));
                        self.mode = Mode::Dead { id: held };
                    }
                    Mode::Dragging { origin: Origin::Pull, .. } => {
                        self.outputs.push(Output::Ended("second finger"));
                        self.settle(0.0, now);
                    }
                    _ => {}
                }
            }
            return;
        }
        match self.mode {
            Mode::Idle if y < STRIP => {
                self.mode = Mode::Armed { id, x, y, since: now };
                self.begin(x, y, now);
            }
            Mode::Settling { .. } if y <= self.edge => {
                self.mode = Mode::Dragging { id, offset: self.edge - y, origin: Origin::Caught };
                self.begin(x, y, now);
                self.outputs.push(Output::Caught);
            }
            Mode::Open => {
                self.begin(x, y, now);
                self.mode = match control::target_at(&self.layout, x, y) {
                    Target::Slider(slider) => Mode::Slider { id, slider, x, y, dragging: false },
                    target => Mode::Pressed { id, x, y, target },
                };
            }
            _ => {}
        }
    }

    fn motion(&mut self, id: i32, x: f64, y: f64, now: f64) {
        if self.id() != Some(id) {
            return;
        }
        if let Some(anchor) = &mut self.anchor {
            if (x - anchor.x).hypot(y - anchor.y) > REST_SLOP {
                *anchor = Anchor { x, y, since: now };
            }
        }
        match self.mode {
            Mode::Armed { x: x0, y: y0, since, .. } => {
                let (dx, dy) = (x - x0, y - y0);
                if dy >= PULL_START && dy >= PULL_STEEP * dx.abs() {
                    self.outputs.push(Output::PullStarted { after_ms: now - since });
                    self.mode = Mode::Dragging { id, offset: 0.0, origin: Origin::Pull };
                    self.move_edge(y, now);
                } else if dx.abs() >= PULL_START || dy.abs() >= PULL_START {
                    self.outputs.push(Output::Ended("not a pull"));
                    self.mode = Mode::Dead { id };
                }
            }
            Mode::Dragging { offset, .. } => self.move_edge(y + offset, now),
            Mode::Pressed { x: x0, y: y0, target, .. } => {
                let (dx, dy) = (x - x0, y - y0);
                if -dy >= CLOSE_START && -dy >= dx.abs() {
                    let origin = if target == Target::Close { Origin::Close } else { Origin::Swipe };
                    self.mode = Mode::Swiping { id, start: y0, origin };
                    self.move_edge(SHEET + dy, now);
                } else if dx.abs() >= CLOSE_START || dy.abs() >= CLOSE_START {
                    self.mode = Mode::Dead { id };
                }
            }
            Mode::Swiping { start, .. } => self.move_edge(SHEET + y - start, now),
            Mode::Slider { slider, x: x0, y: y0, dragging, .. } => {
                if dragging {
                    self.outputs.push(Output::Slider { slider, phase: Phase::Drag, from: x0, x });
                } else {
                    let (dx, dy) = (x - x0, y - y0);
                    if dx.abs().max(dy.abs()) >= SLIDER_START {
                        if dy.abs() > SLIDER_STEEP * dx.abs() {
                            self.mode = Mode::Dead { id };
                        } else {
                            self.mode = Mode::Slider { id, slider, x: x0, y: y0, dragging: true };
                            self.outputs.push(Output::Slider { slider, phase: Phase::Start, from: x0, x });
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
                self.outputs.push(Output::Ended("lift without a pull"));
                self.rest();
            }
            Mode::Dead { .. } => self.rest(),
            Mode::Dragging { origin, .. } | Mode::Swiping { origin, .. } => self.release(origin, velocity, now),
            Mode::Pressed { x, target, .. } => {
                if target == Target::Close {
                    self.outputs.push(Output::Tap { target, x });
                    self.settle(0.0, now);
                } else {
                    if target != Target::Nothing {
                        self.outputs.push(Output::Tap { target, x });
                    }
                    self.rest();
                }
            }
            Mode::Slider { slider, x, dragging, .. } => {
                self.outputs.push(if dragging {
                    Output::Slider { slider, phase: Phase::End, from: x, x }
                } else {
                    Output::Tap { target: Target::Slider(slider), x }
                });
                self.rest();
            }
            Mode::Idle | Mode::Settling { .. } | Mode::Open => {}
        }
    }

    pub fn advance(&mut self, now: f64) {
        match self.mode {
            Mode::Armed { id, since, .. } if now - since >= ARMED_MS => {
                self.outputs.push(Output::Ended("armed timeout"));
                self.anchor = None;
                self.mode = Mode::Dead { id };
            }
            Mode::Settling { from, to, at } => {
                let progress = (now - at) / duration(from, to);
                self.edge = from + (to - from) * ease(progress);
                if progress >= 1.0 {
                    self.edge = to;
                    self.anchor = None;
                    if to >= SHEET {
                        self.mode = Mode::Open;
                        self.outputs.push(Output::Opened);
                    } else {
                        self.mode = Mode::Idle;
                        self.outputs.push(Output::Closed);
                    }
                }
            }
            _ => {
                let rested = self.anchor.is_some_and(|anchor| now - anchor.since >= REST_MS);
                if rested {
                    self.rested(now);
                }
            }
        }
    }

    fn rested(&mut self, now: f64) {
        match self.mode {
            Mode::Dragging { origin, .. } | Mode::Swiping { origin, .. } => {
                self.outputs.push(Output::Ended("rest"));
                self.release(origin, 0.0, now);
            }
            Mode::Slider { slider, x, dragging, .. } => {
                self.outputs.push(Output::Ended("rest"));
                if dragging {
                    self.outputs.push(Output::Slider { slider, phase: Phase::End, from: x, x });
                }
                self.settle(0.0, now);
            }
            Mode::Pressed { .. } => {
                self.outputs.push(Output::Ended("rest"));
                self.settle(0.0, now);
            }
            Mode::Dead { .. } if self.edge >= SHEET => {
                self.outputs.push(Output::Ended("rest"));
                self.settle(0.0, now);
            }
            _ => self.anchor = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Trace {
        recognizer: Recognizer,
        now: f64,
        at: (f64, f64),
    }

    impl Trace {
        fn new() -> Trace {
            Trace { recognizer: Recognizer::default(), now: 1000.0, at: (0.0, 0.0) }
        }

        fn opened() -> Trace {
            let mut trace = Trace::new();
            trace.down(1, 160.0, 2.0);
            trace.to(1, 160.0, 200.0, 150.0);
            trace.up(1);
            trace.settle();
            assert_eq!(trace.recognizer.frame(), Frame { edge: 480, full: true });
            trace.recognizer.drain();
            trace.wait(500.0);
            trace
        }

        fn down(&mut self, id: i32, x: f64, y: f64) {
            self.at = (x, y);
            self.recognizer.touch(Contact::Down { id, x: x * SCALE, y: y * SCALE }, self.now);
        }

        fn to(&mut self, id: i32, x: f64, y: f64, ms: f64) {
            let steps = (ms / 8.0).ceil().max(1.0);
            let (from_x, from_y) = self.at;
            for step in 1..=steps as i32 {
                let part = step as f64 / steps;
                self.now += ms / steps;
                let (x, y) = (from_x + (x - from_x) * part, from_y + (y - from_y) * part);
                self.recognizer.touch(Contact::Motion { id, x: x * SCALE, y: y * SCALE }, self.now);
                self.recognizer.advance(self.now);
            }
            self.at = (x, y);
        }

        fn up(&mut self, id: i32) {
            self.recognizer.touch(Contact::Up { id }, self.now);
        }

        fn wait(&mut self, ms: f64) {
            self.now += ms;
            self.recognizer.advance(self.now);
        }

        fn settle(&mut self) {
            while self.recognizer.animating() {
                self.wait(8.0);
            }
        }

        fn edge(&self) -> i32 {
            self.recognizer.frame().edge
        }

        fn outputs(&mut self) -> Vec<Output> {
            self.recognizer.drain()
        }
    }

    const OPEN: Frame = Frame { edge: 480, full: true };
    const CLOSED: Frame = Frame { edge: 0, full: false };

    fn released(outputs: &[Output]) -> Option<bool> {
        outputs.iter().find_map(|output| match output {
            Output::Released { opens, .. } => Some(*opens),
            _ => None,
        })
    }

    #[test]
    fn the_release_rule_is_a_function_of_origin_edge_and_speed() {
        assert!(opens(Origin::Pull, 96.0, 0.0));
        assert!(!opens(Origin::Pull, 95.0, 0.0));
        assert!(opens(Origin::Pull, 24.0, 0.4));
        assert!(!opens(Origin::Pull, 23.0, 0.4));
        assert!(!opens(Origin::Pull, 200.0, -0.4));
        assert!(opens(Origin::Pull, 300.0, -0.39));
        assert!(!opens(Origin::Caught, 159.0, 0.0));
        assert!(opens(Origin::Caught, 160.0, 0.0));
        assert!(!opens(Origin::Swipe, 272.0, 0.0));
        assert!(opens(Origin::Swipe, 273.0, 0.0));
        assert!(opens(Origin::Swipe, 100.0, 0.5));
        assert!(!opens(Origin::Close, 312.0, 0.0));
        assert!(opens(Origin::Close, 313.0, 0.0));
        assert!(opens(Origin::Close, 313.0, -0.39));
        assert!(!opens(Origin::Swipe, 280.0, -0.4));
        assert!(opens(Origin::Swipe, 297.0, -0.5), "an upward flick does not close from above 296 dp");
    }

    #[test]
    fn a_pull_to_half_way_and_release_opens_with_the_sheet_under_the_finger() {
        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        assert_eq!(trace.recognizer.frame(), Frame { edge: 0, full: true });
        trace.to(1, 160.0, 160.0, 800.0);
        assert_eq!(trace.edge(), 240);
        trace.up(1);
        assert!(released(&trace.outputs()).unwrap());
        trace.settle();
        assert_eq!(trace.recognizer.frame(), OPEN);
        assert_eq!(trace.outputs(), vec![Output::Opened]);
    }

    #[test]
    fn a_slow_short_pull_closes_again_and_a_fast_short_one_opens() {
        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 80.0, 800.0);
        trace.up(1);
        assert!(!released(&trace.outputs()).unwrap());
        trace.settle();
        assert_eq!(trace.recognizer.frame(), CLOSED);

        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 40.0, 60.0);
        trace.up(1);
        assert!(released(&trace.outputs()).unwrap());
    }

    #[test]
    fn the_flick_of_90_px_in_70_ms_that_did_not_open_in_cc2_opens() {
        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 62.0, 70.0);
        trace.up(1);
        assert!(released(&trace.outputs()).unwrap());
    }

    #[test]
    fn a_pull_and_a_flick_back_closes_and_a_pull_stopped_before_the_lift_is_decided_by_its_edge() {
        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 200.0, 600.0);
        trace.to(1, 160.0, 150.0, 60.0);
        trace.up(1);
        assert!(!released(&trace.outputs()).unwrap());

        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 80.0, 100.0);
        trace.wait(100.0);
        trace.up(1);
        let outputs = trace.outputs();
        assert!(matches!(outputs.last(), Some(Output::Released { velocity, .. }) if *velocity == 0.0));
        assert!(!released(&outputs).unwrap());

        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 200.0, 200.0);
        trace.wait(100.0);
        trace.up(1);
        assert!(released(&trace.outputs()).unwrap());
    }

    #[test]
    fn a_sheet_caught_on_its_way_continues_from_the_finger_and_opens_from_half_way() {
        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 150.0, 800.0);
        trace.up(1);
        trace.wait(60.0);
        let edge = trace.recognizer.frame().edge;
        assert!(edge > 225 && edge < 480);
        trace.outputs();
        trace.down(2, 160.0, 170.0);
        assert_eq!(trace.outputs(), vec![Output::Caught]);
        assert!(!trace.recognizer.animating());
        trace.to(2, 160.0, 190.0, 800.0);
        assert!(trace.edge() > edge);
        trace.to(2, 160.0, 10.0, 800.0);
        trace.up(2);
        assert!(!released(&trace.outputs()).unwrap());

        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 150.0, 800.0);
        trace.up(1);
        trace.wait(60.0);
        trace.down(2, 160.0, 100.0);
        trace.to(2, 160.0, 175.0, 800.0);
        trace.up(2);
        assert!(released(&trace.outputs()).unwrap());
    }

    #[test]
    fn a_touch_below_the_moving_sheet_does_nothing() {
        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 100.0, 400.0);
        trace.up(1);
        trace.wait(20.0);
        trace.outputs();
        trace.down(2, 160.0, 310.0);
        trace.up(2);
        assert!(trace.outputs().is_empty());
        assert!(trace.recognizer.animating());
    }

    #[test]
    fn a_swipe_up_from_close_closes_once_it_ends_8_dp_up_however_slowly() {
        let mut trace = Trace::opened();
        trace.down(1, 160.0, 300.0);
        trace.to(1, 160.0, 291.0, 900.0);
        assert_eq!(trace.edge(), 467);
        trace.up(1);
        assert!(!released(&trace.outputs()).unwrap());
        trace.settle();
        assert_eq!(trace.recognizer.frame(), CLOSED);

        let mut trace = Trace::opened();
        trace.down(1, 160.0, 300.0);
        trace.to(1, 160.0, 290.0, 900.0);
        trace.to(1, 160.0, 297.0, 900.0);
        trace.up(1);
        assert!(released(&trace.outputs()).unwrap());
        trace.settle();
        assert_eq!(trace.recognizer.frame(), OPEN);
    }

    #[test]
    fn a_swipe_up_from_a_button_or_a_gap_closes_from_48_dp_or_a_flick() {
        for (x, y) in [(80.0, 250.0), (160.0, 112.0), (160.0, 224.0), (50.0, 190.0)] {
            let mut trace = Trace::opened();
            trace.down(1, x, y);
            trace.to(1, x, y - 40.0, 900.0);
            trace.up(1);
            assert!(released(&trace.outputs()).unwrap(), "40 dp up from {x},{y} stays open");
            trace.settle();
            assert_eq!(trace.recognizer.frame(), OPEN);

            let mut trace = Trace::opened();
            trace.down(1, x, y);
            trace.to(1, x, y - 50.0, 900.0);
            trace.up(1);
            assert!(!released(&trace.outputs()).unwrap(), "50 dp up from {x},{y} closes");
            trace.settle();
            assert_eq!(trace.recognizer.frame(), CLOSED);

            let mut trace = Trace::opened();
            trace.down(1, x, y);
            trace.to(1, x, y - 30.0, 40.0);
            trace.up(1);
            assert!(!released(&trace.outputs()).unwrap(), "a flick up from {x},{y} closes");
        }
    }

    #[test]
    fn a_swipe_that_began_on_a_control_presses_nothing_and_a_downward_flick_keeps_the_sheet_open() {
        let mut trace = Trace::opened();
        trace.down(1, 80.0, 250.0);
        trace.to(1, 80.0, 220.0, 600.0);
        trace.to(1, 80.0, 252.0, 40.0);
        trace.up(1);
        let outputs = trace.outputs();
        assert!(outputs.iter().all(|output| !matches!(output, Output::Tap { .. })));
        assert!(released(&outputs).unwrap());
    }

    #[test]
    fn a_7_dp_movement_on_close_is_a_tap_that_closes_and_8_dp_down_does_nothing() {
        let mut trace = Trace::opened();
        trace.down(1, 160.0, 300.0);
        trace.to(1, 160.0, 307.0, 60.0);
        trace.up(1);
        assert_eq!(trace.outputs(), vec![Output::Tap { target: Target::Close, x: 160.0 }]);
        trace.settle();
        assert_eq!(trace.recognizer.frame(), CLOSED);

        let mut trace = Trace::opened();
        trace.down(1, 160.0, 290.0);
        trace.to(1, 160.0, 299.0, 60.0);
        trace.up(1);
        assert!(trace.outputs().is_empty());
        assert_eq!(trace.recognizer.frame(), OPEN);
    }

    #[test]
    fn taps_on_controls_are_reported_and_a_tap_beside_them_does_nothing() {
        let mut trace = Trace::opened();
        trace.down(1, 100.0, 250.0);
        trace.to(1, 103.0, 252.0, 40.0);
        trace.up(1);
        assert_eq!(trace.outputs(), vec![Output::Tap { target: Target::Mute, x: 100.0 }]);
        trace.down(1, 20.0, 20.0);
        trace.up(1);
        assert!(trace.outputs().is_empty());
        assert_eq!(trace.recognizer.frame(), OPEN);
        trace.down(1, 300.0, 300.0);
        trace.up(1);
        assert_eq!(trace.outputs(), vec![Output::Tap { target: Target::Info, x: 300.0 }]);
    }

    #[test]
    fn a_horizontal_drag_on_a_slider_is_the_sliders_and_a_steep_one_does_nothing() {
        let mut trace = Trace::opened();
        trace.down(1, 100.0, 80.0);
        trace.to(1, 120.0, 90.0, 60.0);
        trace.to(1, 250.0, 90.0, 200.0);
        trace.up(1);
        let outputs = trace.outputs();
        assert!(matches!(outputs.first(), Some(Output::Slider { phase: Phase::Start, from, .. }) if *from == 100.0));
        assert!(outputs.iter().any(|output| matches!(output, Output::Slider { phase: Phase::Drag, x, .. } if *x == 250.0)));
        assert!(matches!(outputs.last(), Some(Output::Slider { phase: Phase::End, .. })));
        assert_eq!(trace.recognizer.frame(), OPEN);

        let mut trace = Trace::opened();
        trace.down(1, 100.0, 140.0);
        trace.to(1, 108.0, 120.0, 60.0);
        trace.to(1, 108.0, 60.0, 200.0);
        trace.to(1, 250.0, 130.0, 200.0);
        trace.up(1);
        assert!(trace.outputs().is_empty());
        assert_eq!(trace.recognizer.frame(), OPEN);
    }

    #[test]
    fn a_cancelled_press_or_slider_drag_keeps_the_sheet_open() {
        let mut trace = Trace::opened();
        trace.down(1, 100.0, 250.0);
        trace.recognizer.touch(Contact::Cancel, trace.now);
        assert!(trace.outputs().is_empty());
        trace.wait(500.0);
        assert_eq!(trace.recognizer.frame(), OPEN);
        assert!(!trace.recognizer.holding());

        trace.down(1, 100.0, 80.0);
        trace.to(1, 140.0, 82.0, 60.0);
        trace.outputs();
        trace.recognizer.touch(Contact::Cancel, trace.now);
        assert!(matches!(trace.outputs().last(), Some(Output::Slider { phase: Phase::End, .. })));
        trace.wait(500.0);
        assert_eq!(trace.recognizer.frame(), OPEN);
    }

    #[test]
    fn a_segment_replaced_during_a_press_cannot_fire_on_lift() {
        let mut trace = Trace::opened();
        trace.down(1, 200.0, 200.0);
        trace.recognizer.set_layout(Layout::without_segments());
        assert_eq!(trace.recognizer.touched(), None);
        trace.recognizer.set_layout(Layout::default());
        trace.up(1);
        assert!(trace.outputs().is_empty());
        assert_eq!(trace.recognizer.frame(), OPEN);
    }

    #[test]
    fn a_segment_is_taken_from_the_edges_the_painter_used() {
        let mut trace = Trace::opened();
        let cell = |x: f64, width: f64| control::Area { x, y: 177.0, width, height: 38.0 };
        trace.recognizer.set_layout(Layout::segments([cell(17.0, 60.0), cell(81.0, 120.0), cell(205.0, 90.0)]));
        trace.down(1, 70.0, 200.0);
        trace.up(1);
        trace.down(1, 90.0, 200.0);
        trace.up(1);
        trace.down(1, 210.0, 200.0);
        trace.up(1);
        let targets: Vec<Target> = trace
            .outputs()
            .into_iter()
            .filter_map(|output| if let Output::Tap { target, .. } = output { Some(target) } else { None })
            .collect();
        assert_eq!(targets, vec![Target::Segment(0), Target::Segment(1), Target::Segment(2)]);
    }

    #[test]
    fn a_tap_on_a_slider_is_one_step_and_a_swipe_up_from_its_middle_never_closes() {
        let mut trace = Trace::opened();
        trace.down(1, 240.0, 140.0);
        trace.to(1, 242.0, 139.0, 30.0);
        trace.up(1);
        assert_eq!(trace.outputs(), vec![Output::Tap { target: Target::Slider(Slider::Volume), x: 240.0 }]);
        trace.down(1, 160.0, 140.0);
        trace.to(1, 160.0, 60.0, 200.0);
        trace.up(1);
        assert!(trace.outputs().is_empty());
        assert_eq!(trace.recognizer.frame(), OPEN);
    }

    #[test]
    fn a_second_finger_cancels_a_pull_closes_a_started_one_and_is_ignored_elsewhere() {
        let mut trace = Trace::new();
        trace.down(1, 100.0, 2.0);
        trace.down(2, 300.0, 4.0);
        assert_eq!(trace.outputs(), vec![Output::Ended("second finger")]);
        assert_eq!(trace.recognizer.frame(), CLOSED);
        trace.to(1, 100.0, 80.0, 200.0);
        trace.up(2);
        trace.up(1);
        assert_eq!(trace.recognizer.frame(), CLOSED);

        let mut trace = Trace::new();
        trace.down(1, 100.0, 2.0);
        trace.to(1, 100.0, 200.0, 300.0);
        trace.down(2, 300.0, 100.0);
        assert_eq!(trace.outputs().last(), Some(&Output::Ended("second finger")));
        trace.settle();
        assert_eq!(trace.recognizer.frame(), CLOSED);

        let mut trace = Trace::opened();
        trace.down(1, 160.0, 300.0);
        trace.to(1, 160.0, 250.0, 100.0);
        let edge = trace.edge();
        trace.down(2, 40.0, 100.0);
        trace.up(2);
        trace.to(1, 160.0, 240.0, 100.0);
        assert!(trace.edge() < edge);
        assert!(trace.outputs().is_empty());

        let mut trace = Trace::opened();
        trace.down(1, 100.0, 80.0);
        trace.to(1, 200.0, 80.0, 100.0);
        trace.outputs();
        trace.down(2, 40.0, 200.0);
        trace.up(2);
        trace.to(1, 220.0, 80.0, 40.0);
        assert!(matches!(trace.outputs().last(), Some(Output::Slider { phase: Phase::Drag, x, .. }) if *x == 220.0));
    }

    #[test]
    fn a_cancel_is_a_lift_without_speed_for_a_moving_sheet() {
        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 200.0, 100.0);
        trace.recognizer.touch(Contact::Cancel, trace.now);
        assert!(matches!(trace.outputs().last(), Some(Output::Released { velocity, opens: true, .. }) if *velocity == 0.0));
        trace.settle();
        assert_eq!(trace.recognizer.frame(), OPEN);

        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 50.0, 100.0);
        trace.recognizer.touch(Contact::Cancel, trace.now);
        trace.settle();
        assert_eq!(trace.recognizer.frame(), CLOSED);

        let mut trace = Trace::opened();
        trace.down(1, 100.0, 80.0);
        trace.to(1, 200.0, 80.0, 100.0);
        trace.outputs();
        trace.recognizer.touch(Contact::Cancel, trace.now);
        assert!(matches!(trace.outputs().last(), Some(Output::Slider { phase: Phase::End, .. })));
        assert_eq!(trace.recognizer.frame(), OPEN);
    }

    #[test]
    fn a_touch_that_rests_for_30_s_counts_as_lifted_and_closes_the_open_sheet() {
        let mut trace = Trace::opened();
        trace.down(1, 20.0, 20.0);
        trace.to(1, 24.0, 22.0, 100.0);
        trace.wait(29_000.0);
        assert_eq!(trace.recognizer.frame(), OPEN);
        trace.wait(1_000.0);
        assert_eq!(trace.outputs(), vec![Output::Ended("rest")]);
        trace.settle();
        assert_eq!(trace.recognizer.frame(), CLOSED);
        trace.outputs();
        trace.up(1);
        assert!(trace.outputs().is_empty());

        let mut trace = Trace::opened();
        trace.down(1, 100.0, 80.0);
        trace.to(1, 200.0, 80.0, 100.0);
        trace.outputs();
        trace.wait(30_000.0);
        let outputs = trace.outputs();
        assert!(matches!(outputs.last(), Some(Output::Slider { phase: Phase::End, .. })));
        trace.settle();
        assert_eq!(trace.recognizer.frame(), CLOSED);
    }

    #[test]
    fn moving_more_than_6_dp_restarts_the_rest_and_a_resting_pull_is_released_without_speed() {
        let mut trace = Trace::opened();
        trace.down(1, 20.0, 20.0);
        trace.wait(25_000.0);
        trace.to(1, 20.0, 27.0, 40.0);
        trace.wait(25_000.0);
        assert_eq!(trace.recognizer.frame(), OPEN);

        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.to(1, 160.0, 150.0, 100.0);
        trace.wait(30_000.0);
        let outputs = trace.outputs();
        assert!(outputs.contains(&Output::Ended("rest")));
        assert!(released(&outputs).unwrap());
    }

    #[test]
    fn a_touch_in_the_strip_that_does_not_pull_within_2_s_gives_the_display_back() {
        let mut trace = Trace::new();
        trace.down(1, 160.0, 2.0);
        trace.wait(1999.0);
        assert!(trace.recognizer.frame().full);
        trace.wait(1.0);
        assert_eq!(trace.outputs(), vec![Output::Ended("armed timeout")]);
        assert_eq!(trace.recognizer.frame(), CLOSED);
        trace.to(1, 160.0, 100.0, 100.0);
        assert_eq!(trace.recognizer.frame(), CLOSED);
        trace.up(1);
        assert!(trace.outputs().is_empty());
    }

    #[test]
    fn sideways_upward_and_late_starts_show_nothing_and_a_touch_outside_the_strip_is_not_ours() {
        let mut trace = Trace::new();
        trace.down(1, 100.0, 2.0);
        trace.to(1, 160.0, 4.0, 60.0);
        assert_eq!(trace.outputs(), vec![Output::Ended("not a pull")]);
        assert_eq!(trace.recognizer.frame(), CLOSED);

        let mut trace = Trace::new();
        trace.down(1, 100.0, 7.0);
        trace.to(1, 100.0, 0.0, 60.0);
        assert_eq!(trace.outputs(), vec![Output::Ended("not a pull")]);
        assert_eq!(trace.recognizer.frame(), CLOSED);
        let mut trace = Trace::new();
        trace.down(1, 100.0, 7.9);
        trace.to(1, 130.0, 20.0, 60.0);
        assert_eq!(trace.recognizer.frame(), CLOSED);

        let mut trace = Trace::new();
        trace.down(1, 100.0, 9.0);
        trace.to(1, 100.0, 200.0, 200.0);
        assert!(!trace.recognizer.frame().full);
        assert!(trace.outputs().is_empty());
    }

    #[test]
    fn a_pull_needs_6_dp_down_at_least_twice_as_far_as_sideways() {
        let mut trace = Trace::new();
        trace.down(1, 100.0, 2.0);
        trace.to(1, 103.0, 7.0, 40.0);
        assert!(trace.outputs().is_empty());
        trace.to(1, 103.0, 8.0, 10.0);
        assert!(matches!(trace.outputs().first(), Some(Output::PullStarted { .. })));
        assert_eq!(trace.edge(), 12);
    }

    #[test]
    fn the_sheet_never_leaves_its_range_and_one_pixel_is_the_least_a_pull_shows() {
        let mut trace = Trace::new();
        trace.down(1, 100.0, 2.0);
        trace.to(1, 100.0, 400.0, 100.0);
        assert_eq!(trace.edge(), 480);
        trace.to(1, 100.0, -50.0, 100.0);
        assert_eq!(trace.edge(), 1);
    }

    #[test]
    fn opening_takes_220_ms_from_closed_and_a_share_of_it_from_half_way() {
        assert_eq!(duration(0.0, SHEET), 220.0);
        assert_eq!(duration(160.0, SHEET), 110.0);
        assert_eq!(duration(310.0, SHEET), 90.0);
        assert_eq!(duration(SHEET, 0.0), 150.0);
        assert_eq!(duration(10.0, 0.0), 80.0);
    }

    #[test]
    fn a_dead_touch_on_the_open_sheet_keeps_it_full_size() {
        let mut trace = Trace::opened();
        trace.down(1, 100.0, 250.0);
        trace.to(1, 160.0, 252.0, 40.0);
        assert_eq!(trace.recognizer.frame(), OPEN);
        trace.up(1);
        assert_eq!(trace.recognizer.frame(), OPEN);
    }

    #[test]
    fn the_control_under_the_finger_is_known_until_it_lifts() {
        let mut trace = Trace::opened();
        assert_eq!(trace.recognizer.touched(), None);
        trace.down(1, 50.0, 250.0);
        assert_eq!(trace.recognizer.touched(), Some(Target::Mute));
        trace.up(1);
        assert_eq!(trace.recognizer.touched(), None);
        trace.down(1, 100.0, 140.0);
        assert_eq!(trace.recognizer.touched(), Some(Target::Slider(Slider::Volume)));
        trace.to(1, 200.0, 140.0, 60.0);
        assert_eq!(trace.recognizer.touched(), Some(Target::Slider(Slider::Volume)));
        trace.up(1);
        assert_eq!(trace.recognizer.touched(), None);
    }
}
