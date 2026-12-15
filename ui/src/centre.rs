use std::time::Duration;

use crate::control::Layout;
use crate::control_view::{self, Controls};
use crate::gesture::{Frame, Output, Phase, Recognizer};
use crate::strings::Language;
use crate::text::Fonts;
use crate::touch::Contact;
use crate::wayland::Presenter;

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
    controls: Controls,
    layout: Layout,
    timing: Timing,
}

fn version(language: Language) -> u64 {
    language.code().bytes().fold(1, |version, byte| version * 256 + u64::from(byte))
}

fn log(message: impl std::fmt::Display) {
    eprintln!("wallview-ui: control-centre: {message}");
}

impl Centre {
    pub fn paint(&mut self, presenter: &mut Presenter, fonts: &Fonts, language: Language) {
        let controls = self.controls;
        let (layout, recognizer) = (&mut self.layout, &mut self.recognizer);
        presenter.sheet_paint(version(language), |target| {
            let sheet = control_view::draw(fonts, language.strings(), &controls);
            *layout = sheet.layout;
            recognizer.set_layout(sheet.layout);
            control_view::into_sheet_buffer(&sheet.pixmap, target);
        });
    }

    pub fn frame(&self) -> Frame {
        self.recognizer.frame()
    }

    pub fn touch(&mut self, contact: Contact, now_ms: f64) {
        self.recognizer.touch(contact, now_ms);
    }

    pub fn step(&mut self, now_ms: f64) {
        self.recognizer.advance(now_ms);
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
                Output::Tap { target, .. } => log(format!("tap on {target:?}, nothing happens yet")),
                Output::Slider { slider, phase: Phase::Start, .. } => log(format!("{slider:?} slider drag started, nothing happens yet")),
                Output::Slider { slider, phase: Phase::End, .. } => log(format!("{slider:?} slider drag ended")),
                Output::Slider { phase: Phase::Drag, .. } => {}
            }
        }
    }

    pub fn reset(&mut self) -> bool {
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
        if waiting {
            Some(WAITING_STEP)
        } else if self.recognizer.animating() {
            Some(ANIMATION_STEP)
        } else if self.recognizer.holding() {
            Some(HELD_STEP)
        } else {
            None
        }
    }
}
