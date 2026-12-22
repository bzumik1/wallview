use std::time::Duration;

use tiny_skia::Pixmap;

use crate::control::{Layout, Target};
use crate::control_model::{Message, Model, Touch};
use crate::control_view::{self, Controls, PARTS};
use crate::fade;
use crate::gesture::{Frame, Output, Recognizer};
use crate::paint::Canvas;
use crate::reported::Reported;
use crate::sheetmath::joined;
use crate::strings::Language;
use crate::text::Fonts;
use crate::touch::Contact;
use crate::wayland::{self, Presenter};

const ROW_BYTES: usize = 480 * 4;

const ANIMATION_STEP: Duration = Duration::from_millis(2);
const HELD_STEP: Duration = Duration::from_millis(50);
const WAITING_STEP: Duration = Duration::from_millis(20);

pub const CLOSED: Frame = Frame { edge: 0, full: false };

#[derive(Default)]
struct Timing {
    presented: u32,
    discarded: u32,
    timeouts: u32,
    last: Option<u64>,
    longest_gap: u64,
}

impl Timing {
    fn summary(&self) -> String {
        let gap = if self.presented > 1 { format!(", the longest gap {} ms", self.longest_gap / 1_000_000) } else { String::new() };
        format!("{} presented, {} discarded, {} frame timeouts{gap}", self.presented, self.discarded, self.timeouts)
    }
}

#[derive(Default)]
pub struct Centre {
    recognizer: Recognizer,
    model: Model,
    layout: Layout,
    timing: Timing,
    master: Option<Pixmap>,
    painted: Option<(Controls, Language)>,
}

fn now() -> Duration {
    Duration::from_nanos(wayland::now_ns())
}

fn log(message: impl std::fmt::Display) {
    eprintln!("wallview-ui: control-centre: {message}");
}

impl Centre {
    pub fn has_state(&self) -> bool {
        self.model.has_state()
    }

    pub fn state(&mut self, reported: Option<Reported>) {
        match reported {
            Some(reported) => self.model.state(reported),
            None => {
                self.model.disconnected();
                if self.reset() {
                    log("closed at once without a complete authorised state");
                }
            }
        }
    }

    pub fn disconnected(&mut self) {
        self.model.disconnected();
    }

    pub fn take_messages(&mut self) -> Vec<Message> {
        self.model.take_messages()
    }

    pub fn paint(&mut self, presenter: &mut Presenter, fonts: &Fonts, language: Language) {
        if self.frame().edge == 0 {
            return;
        }
        let Some(controls) = self.model.controls(now()) else {
            return;
        };
        let mut dirty = None;
        let previous = self.painted.filter(|(_, shown)| *shown == language && self.master.is_some());
        if previous.is_none_or(|(old, _)| old != controls) {
            let pixmap = self.master.take().unwrap_or_else(|| control_view::blank(fonts).pixmap);
            let mut canvas = Canvas::over(fonts, pixmap);
            for part in PARTS {
                if previous.is_some_and(|(old, _)| !old.differs(&controls, part)) {
                    continue;
                }
                if let Some(layout) = control_view::paint(&mut canvas, part, language.strings(), &controls) {
                    self.layout = layout;
                    self.recognizer.set_layout(layout);
                }
                dirty = joined(dirty, Some(part.rows()));
            }
            self.master = Some(canvas.pixmap);
        }
        self.painted = Some((controls, language));
        let Some(master) = &self.master else {
            return;
        };
        presenter.sheet_paint(dirty, |target, (top, bottom)| {
            let (from, to) = (top as usize * ROW_BYTES, bottom as usize * ROW_BYTES);
            fade::premultiply(&master.data()[from..to], 255, &mut target[from..to]);
        });
    }

    pub fn frame(&self) -> Frame {
        self.recognizer.frame()
    }

    pub fn touch(&mut self, contact: Contact, now_ms: f64) {
        self.recognizer.touch(contact, now_ms);
    }

    pub fn step(&mut self, now_ns: u64) {
        let moment = Duration::from_nanos(now_ns);
        self.recognizer.advance(now_ns as f64 / 1e6);
        for output in self.recognizer.drain() {
            match output {
                Output::PullStarted { after_ms } => {
                    self.timing = Timing::default();
                    log(format!("pull after {after_ms:.0} ms"));
                }
                Output::Caught => {
                    self.timing = Timing::default();
                    log("caught");
                }
                Output::Released { edge, velocity, opens } => {
                    log(format!("released at {edge:.0} dp, {velocity:.2} dp/ms, {}", if opens { "opens" } else { "closes" }));
                }
                Output::Ended(reason) => log(format!("touch ended: {reason}")),
                Output::Opened => log(format!("opened, {}", self.timing.summary())),
                Output::Closed => log(format!("closed, {}", self.timing.summary())),
                Output::Tap { target, x } => self.model.tap(target, x, moment),
                Output::Slider { slider, phase, from, x } => self.model.slider(slider, phase, from, x, moment),
            }
        }
        self.model.touched(match self.recognizer.touched() {
            Some(Target::Slider(slider)) => Touch::Slider(slider),
            Some(target) => Touch::Press(target),
            None => Touch::None,
        });
        self.model.advance(moment);
    }

    pub fn reset(&mut self) -> bool {
        self.model.finish(now());
        let busy = self.recognizer.frame() != CLOSED || self.recognizer.holding();
        self.recognizer = Recognizer::default();
        self.recognizer.set_layout(self.layout);
        busy
    }

    pub fn presented(&mut self, at: u64) {
        if let Some(last) = self.timing.last {
            self.timing.longest_gap = self.timing.longest_gap.max(at.saturating_sub(last));
        }
        self.timing.last = Some(at);
        self.timing.presented += 1;
    }

    pub fn discarded(&mut self) {
        self.timing.discarded += 1;
    }

    pub fn timed_out(&mut self, serial: u64) {
        self.timing.timeouts += 1;
        log(format!("no frame callback for commit {serial} within 100 ms"));
    }

    pub fn wait(&self, waiting: bool) -> Option<Duration> {
        let own = if waiting {
            Some(WAITING_STEP)
        } else if self.recognizer.animating() {
            Some(ANIMATION_STEP)
        } else if self.recognizer.holding() {
            Some(HELD_STEP)
        } else {
            None
        };
        match (own, self.model.next_wake(now())) {
            (Some(own), Some(model)) => Some(own.min(model)),
            (own, model) => own.or(model),
        }
    }
}
