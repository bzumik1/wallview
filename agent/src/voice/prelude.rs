use std::f32::consts::PI;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ChildStderr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::audio::{record, FirstWritten, SAMPLE_RATE, VOICE_FORMAT};
use super::fillers::Skip;
use super::levels::{self, OutMeter, Tap};
use super::sounds::Thinking;
use super::trouble::{self, Notify};
use crate::media::{Speaker, Tuning};

pub const BLOCK: usize = 160;
const LEAD: usize = 640;
pub const FILLER_HOLD: usize = 640;
const THINKING_RAMP_IN: usize = 480;
const DUCK: usize = 1280;
const RESUME_GAP: usize = 2400;
const RESUME_RISE: usize = 3200;
const HANDOVER_FADE: usize = 400;
const END_FADE: usize = 2400;
const LIMIT_FADE: usize = 16000;
const THINKING_LIMIT: Duration = Duration::from_secs(10);
const TRIM_FLOOR: u16 = 58;
const TRIM_WINDOW: usize = 16;
const POLL: Duration = Duration::from_millis(5);
const SETTLED_POLL: Duration = Duration::from_millis(100);
const PRIME_AGAIN: Duration = Duration::from_millis(100);
const AFTER_HANDOVER: Duration = Duration::from_millis(100);
const CLOSING_MARGIN: Duration = Duration::from_millis(500);
const PCM_DIRECTORY: &str = "/proc/asound/Pro/pcm0p";

const OPEN: u8 = 0;
const TAKEN: u8 = 1;
const CLOSED: u8 = 2;

pub enum Feed {
    Answer(Vec<u8>),
    Filler(Arc<[i16]>),
    EndWith(Vec<u8>),
    FadeOut(Ended),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Answer,
    Error,
    RunEnd,
    SwitchedOff,
    Limit,
    Killed,
}

impl Ended {
    fn label(self) -> &'static str {
        match self {
            Ended::Answer => "answer",
            Ended::Error => "error",
            Ended::RunEnd => "run_end",
            Ended::SwitchedOff => "switched_off",
            Ended::Limit => "limit",
            Ended::Killed => "killed",
        }
    }
}

#[derive(Default)]
pub struct Report {
    pub set: &'static str,
    pub first_write: Option<Instant>,
    pub queued_at_handover: Option<usize>,
    pub queued_after_handover: Option<usize>,
    pub trimmed: usize,
    pub underruns: u32,
    pub ended: Option<Ended>,
    pub filler: Option<(String, String)>,
    pub filler_written: Option<Instant>,
    pub filler_cut: bool,
    pub filler_skip: Option<Skip>,
    pub filler_committed: Option<Instant>,
    pub filler_event: Option<FillerEvent>,
    pub filler_heard: Option<Instant>,
}

#[derive(Clone, Copy)]
pub struct FillerEvent {
    pub sent: Instant,
    pub at: Instant,
    pub until: Instant,
}

impl Report {
    pub fn json(&self) -> Value {
        let milliseconds = |samples: usize| samples * 1000 / SAMPLE_RATE as usize;
        let mut report = json!({
            "set": self.set,
            "pacing": "proc",
            "queued_ms_at_handover": self.queued_at_handover.map(milliseconds),
            "queued_ms_after_handover": self.queued_after_handover.map(milliseconds),
            "trimmed_ms": milliseconds(self.trimmed),
            "answer_delay_ms": self.queued_at_handover.map(|queued| milliseconds(queued.saturating_sub(self.trimmed))),
            "underruns": self.underruns,
            "ended": self.ended.map(Ended::label),
            "filler": null,
            "filler_cut": self.filler_cut,
        });
        match self.filler.as_ref().filter(|_| self.filler_written.is_some()) {
            Some((text, key)) => {
                report["filler"] = json!(text);
                report["filler_key"] = json!(key);
            }
            None => report["filler_skip"] = json!(self.filler_skip.unwrap_or(Skip::NotDue).label()),
        }
        let micros = |at: Instant| json!(levels::monotonic_us(at));
        report["filler_committed_us"] = json!(self.filler_committed.map(micros));
        report["filler_heard_us"] = json!(self.filler_heard.map(micros));
        if let Some(event) = self.filler_event {
            report["filler_event_us"] = micros(event.sent);
            report["filler_at_us"] = micros(event.at);
            report["filler_until_us"] = micros(event.until);
            report["filler_lead_us"] = json!(event.at.saturating_duration_since(event.sent).as_micros() as u64);
        }
        report
    }
}

pub struct Shared {
    stage: AtomicU8,
    pub answer_tap: Mutex<Option<File>>,
    pub report: Arc<Mutex<Report>>,
}

impl Shared {
    pub fn new(set: &'static str) -> Shared {
        Shared { stage: AtomicU8::new(OPEN), answer_tap: Mutex::new(None), report: Arc::new(Mutex::new(Report { set, ..Report::default() })) }
    }

    pub fn take(&self) -> bool {
        self.stage.compare_exchange(OPEN, TAKEN, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }

    fn close(&self) -> bool {
        self.stage.compare_exchange(OPEN, CLOSED, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }

    pub fn taken(&self) -> bool {
        self.stage.load(Ordering::SeqCst) == TAKEN
    }

    pub fn ending(&self, ended: Ended) {
        self.report.lock().unwrap().ended.get_or_insert(ended);
    }
}

#[derive(Clone, Copy)]
struct Ramp {
    from: f32,
    to: f32,
    length: usize,
    done: usize,
}

impl Ramp {
    fn new(from: f32, to: f32, length: usize) -> Ramp {
        Ramp { from, to, length, done: 0 }
    }

    fn held(gain: f32) -> Ramp {
        Ramp::new(gain, gain, 0)
    }

    fn gain(&self) -> f32 {
        if self.done >= self.length {
            self.to
        } else {
            self.from + (self.to - self.from) * (0.5 - 0.5 * (PI * self.done as f32 / self.length as f32).cos())
        }
    }

    fn next(&mut self) -> f32 {
        self.done = (self.done + 1).min(self.length);
        self.gain()
    }

    fn finished(&self) -> bool {
        self.done >= self.length
    }
}

#[derive(Clone, Copy)]
enum State {
    Prelude,
    Handover(Ramp),
    Passing,
    Closing(Ramp),
}

#[derive(Default)]
pub struct Output {
    pub stream: Vec<u8>,
    pub answer: Vec<u8>,
    pub filler: bool,
}

pub struct Writer {
    thinking: Thinking,
    position: usize,
    gain: Ramp,
    gap: usize,
    filler: Option<(Arc<[i16]>, usize)>,
    pending_filler: Option<(Arc<[i16]>, usize)>,
    hold: usize,
    state: State,
    started: Instant,
    closing_since: Option<Instant>,
    input_closed: bool,
    trim_budget: Option<usize>,
    queued_at_handover: Option<usize>,
    trimmed: usize,
    partial: Option<u8>,
    ended: Option<Ended>,
    filler_cut: bool,
}

fn clamped(value: f32) -> [u8; 2] {
    (value.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16).to_le_bytes()
}

fn quiet_prefix(data: &[u8], budget: usize) -> usize {
    let mut quiet = 0;
    for window in data.chunks(TRIM_WINDOW * 2) {
        let samples = window.len() / 2;
        let audible = window.as_chunks::<2>().0.iter().any(|&pair| i16::from_le_bytes(pair).unsigned_abs() >= TRIM_FLOOR);
        if audible || quiet + samples > budget {
            break;
        }
        quiet += samples;
    }
    quiet
}

impl Writer {
    pub fn new(thinking: Thinking, now: Instant) -> Writer {
        Writer {
            thinking,
            position: 0,
            gain: Ramp::new(0.0, 1.0, THINKING_RAMP_IN),
            gap: 0,
            filler: None,
            pending_filler: None,
            hold: FILLER_HOLD,
            state: State::Prelude,
            started: now,
            closing_since: None,
            input_closed: false,
            trim_budget: None,
            queued_at_handover: None,
            trimmed: 0,
            partial: None,
            ended: None,
            filler_cut: false,
        }
    }

    pub fn set_hold(&mut self, hold: usize) {
        self.hold = hold;
    }

    pub fn hold(&self) -> usize {
        self.hold
    }

    pub fn paced(&self) -> bool {
        matches!(self.state, State::Prelude | State::Closing(_))
    }

    pub fn faded(&self) -> bool {
        matches!(self.state, State::Closing(fade) if fade.finished())
    }

    pub fn filler_pending(&self) -> bool {
        self.pending_filler.is_some()
    }

    pub fn done(&self) -> bool {
        self.input_closed && (self.faded() || matches!(self.state, State::Passing))
    }

    fn thinking_sample(&mut self) -> i16 {
        let lead = self.thinking.start.len().saturating_sub(self.thinking.skip);
        let sample = if self.position < lead {
            self.thinking.start[self.thinking.skip + self.position]
        } else {
            let looped = &self.thinking.looped;
            looped.get((self.position - lead) % looped.len().max(1)).copied().unwrap_or(0)
        };
        self.position += 1;
        sample
    }

    fn prelude_sample(&mut self) -> f32 {
        let thinking = f32::from(self.thinking_sample());
        let gain = if self.gap > 0 {
            self.gap -= 1;
            if self.gap == 0 {
                self.gain = Ramp::new(0.0, 1.0, RESUME_RISE);
            }
            0.0
        } else {
            self.gain.next()
        };
        let mut filler = 0.0;
        if let Some((clip, at)) = &mut self.filler {
            filler = f32::from(clip.get(*at).copied().unwrap_or(0));
            *at += 1;
            if *at >= clip.len() {
                self.filler = None;
                self.gain = Ramp::held(0.0);
                self.gap = RESUME_GAP;
            }
        }
        thinking * gain + filler
    }

    fn limit(&mut self, now: Instant) {
        let waiting = matches!(self.state, State::Prelude) && self.filler.is_none() && self.trim_budget.is_none();
        if waiting && now.saturating_duration_since(self.started) >= THINKING_LIMIT {
            self.state = State::Closing(Ramp::new(1.0, 0.0, LIMIT_FADE));
            self.ended = Some(Ended::Limit);
        }
    }

    pub fn expire(&mut self, now: Instant) {
        self.limit(now);
        if let State::Closing(fade) = &mut self.state {
            let since = *self.closing_since.get_or_insert(now);
            let length = Duration::from_millis(fade.length as u64 * 1000 / u64::from(SAMPLE_RATE));
            if now.saturating_duration_since(since) >= length + CLOSING_MARGIN {
                fade.done = fade.length;
            }
        }
    }

    fn release_filler(&mut self) {
        let Some((_, hold)) = &mut self.pending_filler else {
            return;
        };
        if !matches!(self.state, State::Prelude) || self.trim_budget.is_some() {
            self.pending_filler = None;
        } else if *hold > 0 {
            *hold = hold.saturating_sub(BLOCK);
        } else if let Some((clip, _)) = self.pending_filler.take() {
            self.gap = 0;
            self.gain = Ramp::new(self.gain.gain(), 0.0, DUCK);
            self.filler = Some((clip, 0));
        }
    }

    pub fn render(&mut self, now: Instant) -> Output {
        self.limit(now);
        self.release_filler();
        let mut stream = Vec::with_capacity(BLOCK * 2);
        let filler = self.filler.is_some();
        for _ in 0..BLOCK {
            let sample = self.prelude_sample();
            let fade = match &mut self.state {
                State::Closing(fade) => fade.next(),
                _ => 1.0,
            };
            stream.extend_from_slice(&clamped(sample * fade));
        }
        Output { stream, answer: Vec::new(), filler }
    }

    fn whole_samples(&mut self, data: Vec<u8>) -> Vec<u8> {
        let mut whole: Vec<u8> = self.partial.take().into_iter().chain(data).collect();
        if !whole.len().is_multiple_of(2) {
            self.partial = whole.pop();
        }
        whole
    }

    fn hand_over(&mut self) {
        let gain = match self.state {
            State::Closing(fade) => fade.gain(),
            _ => 1.0,
        };
        self.state = State::Handover(Ramp::new(gain, 0.0, HANDOVER_FADE));
        self.pending_filler = None;
    }

    fn mix(&mut self, mut data: Vec<u8>) -> Vec<u8> {
        for pair in data.as_chunks_mut::<2>().0 {
            let State::Handover(fade) = &mut self.state else {
                break;
            };
            let gain = fade.next();
            let finished = fade.finished();
            let value = f32::from(i16::from_le_bytes(*pair)) + self.prelude_sample() * gain;
            *pair = clamped(value);
            if finished {
                self.state = State::Passing;
            }
        }
        data
    }

    fn answer(&mut self, data: Vec<u8>, queued: usize) -> Output {
        let mut data = self.whole_samples(data);
        if self.paced() {
            let budget = self.trim_budget.unwrap_or(queued);
            self.queued_at_handover.get_or_insert(queued);
            let quiet = quiet_prefix(&data, budget);
            self.trim_budget = Some(budget - quiet);
            self.trimmed += quiet;
            data.drain(..quiet * 2);
            if data.is_empty() {
                return Output::default();
            }
            self.ended = Some(Ended::Answer);
            self.filler_cut |= self.filler.is_some();
            self.hand_over();
        }
        Output { stream: self.mix(data.clone()), answer: data, filler: false }
    }

    pub fn feed(&mut self, feed: Feed, queued: usize) -> Output {
        match feed {
            Feed::Answer(data) => return self.answer(data, queued),
            Feed::Filler(clip) => {
                if matches!(self.state, State::Prelude) && self.trim_budget.is_none() && self.filler.is_none() && self.pending_filler.is_none() && !clip.is_empty() {
                    self.pending_filler = Some((clip, self.hold));
                }
            }
            Feed::EndWith(tone) => {
                if self.paced() {
                    self.ended = Some(Ended::Error);
                    self.hand_over();
                }
                return Output { stream: self.mix(tone), ..Output::default() };
            }
            Feed::FadeOut(ended) => {
                if matches!(self.state, State::Prelude) {
                    self.state = State::Closing(Ramp::new(1.0, 0.0, END_FADE));
                    self.ended = Some(ended);
                }
            }
        }
        Output::default()
    }

    pub fn close_input(&mut self) -> Output {
        self.input_closed = true;
        match self.state {
            State::Prelude => {
                self.state = State::Closing(Ramp::new(1.0, 0.0, END_FADE));
                self.ended.get_or_insert(Ended::RunEnd);
                Output::default()
            }
            State::Handover(fade) => Output { stream: self.mix(vec![0; (fade.length - fade.done) * 2]), ..Output::default() },
            State::Passing | State::Closing(_) => Output::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Running { delay: usize },
    Underrun,
    Other,
}

#[derive(Clone, Copy)]
pub struct Depth {
    pub device: Device,
    pub piped: Option<usize>,
}

impl Depth {
    pub fn queued(self) -> usize {
        self.queued_with(BLOCK)
    }

    pub fn queued_with(self, period: usize) -> usize {
        let piped = self.piped.unwrap_or(0);
        match self.device {
            Device::Running { delay } => piped + period + delay,
            Device::Underrun | Device::Other => piped,
        }
    }
}

struct Pacer {
    started: Instant,
    primed: Option<Instant>,
}

impl Pacer {
    fn new(started: Instant) -> Pacer {
        Pacer { started, primed: None }
    }

    fn prime(&mut self, now: Instant, last: Option<Instant>, piped: usize) -> usize {
        if last.is_some_and(|last| now.saturating_duration_since(last) < PRIME_AGAIN) {
            return 0;
        }
        self.primed = Some(now);
        LEAD.saturating_sub(piped).div_ceil(BLOCK)
    }

    fn blocks_due(&mut self, now: Instant, depth: Depth) -> usize {
        let Some(piped) = depth.piped else {
            return 0;
        };
        match depth.device {
            Device::Running { .. } => {
                self.primed = None;
                LEAD.saturating_sub(depth.queued()).div_ceil(BLOCK)
            }
            Device::Underrun => self.prime(now, self.primed, piped),
            Device::Other if piped == 0 => self.prime(now, Some(self.primed.unwrap_or(self.started)), piped),
            Device::Other => 0,
        }
    }
}

pub struct Outlet<'a, W: Write> {
    sink: W,
    speaker: &'a Speaker,
    tuning: Tuning,
    answer_tuning: Tuning,
    answer_tap: Option<File>,
    stream_tap: Option<File>,
    first_written: &'a FirstWritten,
    shared: &'a Shared,
    meter: OutMeter,
}

fn samples_duration(samples: usize) -> Duration {
    Duration::from_micros(samples as u64 * 1_000_000 / u64::from(SAMPLE_RATE))
}

impl<'a, W: Write> Outlet<'a, W> {
    pub fn new(sink: W, speaker: &'a Speaker, stream_tap: Option<File>, first_written: &'a FirstWritten, shared: &'a Shared, tap: Option<Tap>) -> Self {
        let tuning = || Tuning::new(VOICE_FORMAT.rate, VOICE_FORMAT.channels, speaker.tuned());
        Outlet { sink, speaker, tuning: tuning(), answer_tuning: tuning(), answer_tap: None, stream_tap, first_written, shared, meter: OutMeter::new(tap, VOICE_FORMAT) }
    }

    fn announce_filler(&mut self, clip: &[i16], hold: usize, depth: Option<Depth>) {
        let at = self.meter.heard_at(Instant::now(), depth) + samples_duration(hold);
        let until = at + samples_duration(clip.len());
        self.meter.filler(at, until, levels::envelope(clip));
        self.shared.report.lock().unwrap().filler_event = Some(FillerEvent { sent: Instant::now(), at, until });
    }

    fn write(&mut self, output: Output, depth: &mut impl FnMut() -> Depth) -> io::Result<()> {
        if output.stream.is_empty() {
            return Ok(());
        }
        let first_filler = output.filler && self.shared.report.lock().unwrap().filler_written.is_none();
        let measured = (first_filler || (self.meter.measuring() && !output.answer.is_empty())).then(&mut *depth);
        self.tuning.set_enabled(self.speaker.tuned());
        let tuned = self.tuning.process(&output.stream);
        let before = Instant::now();
        self.sink.write_all(&tuned)?;
        let now = Instant::now();
        let mut report = self.shared.report.lock().unwrap();
        report.first_write.get_or_insert(now);
        if output.filler {
            report.filler_written.get_or_insert(now);
        }
        if first_filler {
            report.filler_heard = Some(self.meter.heard_at(before, measured));
        }
        drop(report);
        record(&mut self.stream_tap, &tuned);
        let mut heard = Vec::new();
        if !output.answer.is_empty() {
            self.first_written.set(now);
            if self.answer_tap.is_none() {
                self.answer_tap = self.shared.answer_tap.lock().unwrap().take();
            }
            self.answer_tuning.set_enabled(self.speaker.tuned());
            heard = self.answer_tuning.process(&output.answer);
            record(&mut self.answer_tap, &heard);
        }
        self.meter.record(before, measured, tuned.len() / 2, &heard);
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        let tail = self.tuning.tail();
        self.sink.write_all(&tail)?;
        record(&mut self.stream_tap, &tail);
        if self.answer_tap.is_some() {
            let tail = self.answer_tuning.tail();
            record(&mut self.answer_tap, &tail);
        }
        Ok(())
    }
}

fn note(shared: &Shared, writer: &Writer) {
    let mut report = shared.report.lock().unwrap();
    report.queued_at_handover = writer.queued_at_handover;
    report.trimmed = writer.trimmed;
    report.filler_cut = writer.filler_cut;
    if let Some(ended) = writer.ended {
        report.ended = Some(ended);
    }
}

pub fn drive<W: Write>(mut writer: Writer, received: &Receiver<Feed>, stopping: &AtomicBool, depth: &mut impl FnMut() -> Depth, outlet: &mut Outlet<W>) -> io::Result<()> {
    let shared = outlet.shared;
    let mut pacer = Pacer::new(Instant::now());
    let mut handed_over: Option<Instant> = None;
    let mut measured = false;
    for _ in 0..LEAD / BLOCK {
        outlet.write(writer.render(Instant::now()), depth)?;
    }
    loop {
        let wait = if writer.paced() || !measured { POLL } else { SETTLED_POLL };
        let message = if writer.input_closed {
            thread::sleep(POLL);
            Err(RecvTimeoutError::Timeout)
        } else {
            received.recv_timeout(wait)
        };
        if stopping.load(Ordering::SeqCst) {
            return Ok(());
        }
        match message {
            Ok(feed) => {
                let measured = writer.paced().then(&mut *depth);
                let queued = measured.map_or(0, Depth::queued);
                let clip = match &feed {
                    Feed::Filler(clip) if !writer.filler_pending() => Some(clip.clone()),
                    _ => None,
                };
                let output = writer.feed(feed, queued);
                note(shared, &writer);
                if let Some(clip) = clip.filter(|_| writer.filler_pending()) {
                    outlet.announce_filler(&clip, writer.hold(), measured);
                }
                outlet.write(output, depth)?;
            }
            Err(RecvTimeoutError::Disconnected) => {
                let output = writer.close_input();
                note(shared, &writer);
                outlet.write(output, depth)?;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = Instant::now();
        writer.expire(now);
        if writer.paced() {
            for _ in 0..pacer.blocks_due(now, depth()) {
                outlet.write(writer.render(now), depth)?;
            }
            note(shared, &writer);
        } else if !measured && now.duration_since(*handed_over.get_or_insert(now)) >= AFTER_HANDOVER {
            measured = true;
            shared.report.lock().unwrap().queued_after_handover = Some(depth().queued());
        }
        if writer.done() || (writer.faded() && shared.close()) {
            break;
        }
    }
    outlet.finish()
}

fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == name).then(|| value.trim())
    })
}

fn parse_status(text: &str, rate: u64) -> Device {
    match field(text, "state") {
        Some("RUNNING") => match field(text, "delay").and_then(|delay| delay.parse::<i64>().ok()) {
            Some(delay) => Device::Running { delay: (delay.max(0) as u64 * u64::from(SAMPLE_RATE) / rate.max(1)) as usize },
            None => Device::Other,
        },
        Some("XRUN") => Device::Underrun,
        _ => Device::Other,
    }
}

fn parse_rate(text: &str) -> Option<u64> {
    field(text, "rate")?.split_whitespace().next()?.parse().ok().filter(|rate| *rate > 0)
}

fn parse_period(text: &str, rate: u64) -> Option<usize> {
    let frames: u64 = field(text, "period_size")?.split_whitespace().next()?.parse().ok().filter(|frames| *frames > 0)?;
    Some((frames * u64::from(SAMPLE_RATE) / rate.max(1)) as usize)
}

pub fn readable() -> bool {
    fs::read_to_string(Path::new(PCM_DIRECTORY).join("sub0/status")).is_ok()
}

pub struct Status {
    directory: PathBuf,
    owner: u32,
    substream: Option<PathBuf>,
    rate: Option<u64>,
    period: Option<usize>,
}

impl Status {
    pub fn new(owner: u32) -> Status {
        Status { directory: PathBuf::from(PCM_DIRECTORY), owner, substream: None, rate: None, period: None }
    }

    pub fn period(&self) -> Option<usize> {
        self.period
    }

    fn find(&self) -> Option<PathBuf> {
        let substreams: Vec<PathBuf> = fs::read_dir(&self.directory)
            .ok()?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("sub")))
            .collect();
        if let [only] = substreams.as_slice() {
            return Some(only.clone());
        }
        substreams.into_iter().find(|path| {
            let status = fs::read_to_string(path.join("status")).unwrap_or_default();
            field(&status, "owner_pid").and_then(|pid| pid.parse().ok()) == Some(self.owner)
        })
    }

    pub fn read(&mut self) -> Device {
        if self.substream.is_none() {
            self.substream = self.find();
        }
        let Some(substream) = &self.substream else {
            return Device::Other;
        };
        let Ok(status) = fs::read_to_string(substream.join("status")) else {
            return Device::Other;
        };
        if self.rate.is_none() && matches!(field(&status, "state"), Some("RUNNING" | "XRUN")) {
            let params = fs::read_to_string(substream.join("hw_params")).ok();
            self.rate = params.as_deref().and_then(parse_rate);
            self.period = params.as_deref().zip(self.rate).and_then(|(text, rate)| parse_period(text, rate));
        }
        match self.rate {
            Some(rate) => parse_status(&status, rate),
            None => Device::Other,
        }
    }
}

pub fn count_underruns(stderr: ChildStderr, report: Arc<Mutex<Report>>, notify: Notify) -> io::Result<JoinHandle<()>> {
    trouble::watch(stderr, "voice-underruns", notify, move |line| {
        if trouble::is_underrun(line) {
            report.lock().unwrap().underruns += 1;
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    const LEVEL: i16 = 10_000;

    fn thinking() -> Thinking {
        Thinking { start: vec![0, 0, LEVEL, LEVEL].into(), looped: vec![LEVEL; 64].into(), skip: 2 }
    }

    fn bytes(value: i16, samples: usize) -> Vec<u8> {
        std::iter::repeat_n(value.to_le_bytes(), samples).flatten().collect()
    }

    fn samples(data: &[u8]) -> Vec<i16> {
        data.as_chunks::<2>().0.iter().map(|&pair| i16::from_le_bytes(pair)).collect()
    }

    fn rendered(writer: &mut Writer, now: Instant, count: usize) -> Vec<i16> {
        let mut out = Vec::new();
        while out.len() < count {
            out.extend(samples(&writer.render(now).stream));
        }
        out
    }

    fn started(now: Instant) -> Writer {
        let mut writer = Writer::new(thinking(), now);
        rendered(&mut writer, now, THINKING_RAMP_IN);
        writer
    }

    #[test]
    fn thinking_skips_the_lead_in_and_ramps_up() {
        let now = Instant::now();
        let mut writer = Writer::new(thinking(), now);
        let out = rendered(&mut writer, now, THINKING_RAMP_IN + BLOCK);
        assert!(out[0].abs() < 2, "{}", out[0]);
        assert!(out[THINKING_RAMP_IN / 2] > 4_000 && out[THINKING_RAMP_IN / 2] < 6_000);
        assert!(out[THINKING_RAMP_IN - 1..].iter().all(|&sample| sample == LEVEL));
    }

    #[test]
    fn the_queue_never_exceeds_the_lead_by_more_than_a_block() {
        let now = Instant::now();
        let mut pacer = Pacer::new(now);
        let mut queue = LEAD;
        for step in 0..2000 {
            let at = now + POLL * step;
            let delay = queue.saturating_sub(BLOCK);
            let blocks = pacer.blocks_due(at, Depth { device: Device::Running { delay }, piped: Some(0) });
            queue += blocks * BLOCK;
            assert!(queue <= LEAD + BLOCK, "{step}: {queue}");
            assert!(queue >= LEAD - BLOCK, "{step}: {queue}");
            queue = queue.saturating_sub(if step % 7 == 0 { 120 } else { 80 });
        }
    }

    #[test]
    fn the_thinking_sounds_underruns_are_counted_from_aplays_stderr_and_notified() {
        use std::process::{Command, Stdio};
        use std::sync::atomic::AtomicU64;
        let mut child = Command::new("sh")
            .args(["-c", "echo 'underrun!!! (at least 1.5 ms long)' >&2; echo 'something else' >&2; echo 'overrun!!!' >&2; printf 'underrun!!!' >&2"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let report = Arc::new(Mutex::new(Report::default()));
        let notified = Arc::new(AtomicU64::new(0));
        let counting = notified.clone();
        let notify: Notify = Arc::new(move || {
            counting.fetch_add(1, Ordering::SeqCst);
        });
        count_underruns(child.stderr.take().unwrap(), report.clone(), notify).unwrap().join().unwrap();
        child.wait().unwrap();
        assert_eq!(report.lock().unwrap().underruns, 2);
        assert_eq!(notified.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn nothing_is_written_while_the_device_is_starting_and_an_underrun_is_primed_once() {
        let now = Instant::now();
        let mut pacer = Pacer::new(now);
        assert_eq!(pacer.blocks_due(now, Depth { device: Device::Other, piped: Some(0) }), 0);
        assert_eq!(pacer.blocks_due(now, Depth { device: Device::Running { delay: 0 }, piped: None }), 0);
        let underrun = Depth { device: Device::Underrun, piped: Some(0) };
        assert_eq!(pacer.blocks_due(now, underrun), LEAD / BLOCK);
        assert_eq!(pacer.blocks_due(now + POLL, underrun), 0);
        assert_eq!(pacer.blocks_due(now + PRIME_AGAIN, underrun), LEAD / BLOCK);
    }

    #[test]
    fn a_device_that_stays_prepared_is_topped_up_while_its_pipe_is_empty() {
        let now = Instant::now();
        let mut pacer = Pacer::new(now);
        let prepared = Depth { device: Device::Other, piped: Some(0) };
        assert_eq!(pacer.blocks_due(now + PRIME_AGAIN - POLL, prepared), 0);
        assert_eq!(pacer.blocks_due(now + PRIME_AGAIN, prepared), LEAD / BLOCK);
        assert_eq!(pacer.blocks_due(now + PRIME_AGAIN + POLL, prepared), 0);
        assert_eq!(pacer.blocks_due(now + 2 * PRIME_AGAIN, prepared), LEAD / BLOCK);
        assert_eq!(pacer.blocks_due(now + 3 * PRIME_AGAIN, Depth { device: Device::Other, piped: Some(1) }), 0);
    }

    #[test]
    fn the_limit_and_the_fade_end_by_time_when_nothing_is_rendered() {
        let now = Instant::now();
        let mut writer = started(now);
        writer.expire(now + THINKING_LIMIT);
        assert!(matches!(writer.state, State::Closing(_)));
        assert_eq!(writer.ended, Some(Ended::Limit));
        let end = now + THINKING_LIMIT + Duration::from_secs(1) + CLOSING_MARGIN;
        writer.expire(end - POLL);
        assert!(!writer.faded());
        writer.expire(end);
        assert!(writer.faded());
    }

    #[test]
    fn the_answer_starts_in_the_output_it_arrives_in_and_the_prelude_is_gone_after_the_fade() {
        let now = Instant::now();
        let mut writer = started(now);
        let first = writer.feed(Feed::Answer(bytes(1000, HANDOVER_FADE - 1)), 0);
        let out = samples(&first.stream);
        assert_eq!(out.len(), HANDOVER_FADE - 1);
        assert!(out[0] > 1000 + LEVEL - 10);
        assert!(out[HANDOVER_FADE / 2] > 1000 + LEVEL / 3 && out[HANDOVER_FADE / 2] < 1000 + LEVEL * 2 / 3);
        assert_eq!(samples(&first.answer), vec![1000; HANDOVER_FADE - 1]);
        assert!(matches!(writer.state, State::Handover(_)));
        let second = writer.feed(Feed::Answer(bytes(1000, 3)), 0);
        assert_eq!(samples(&second.stream), vec![1000; 3]);
        assert!(matches!(writer.state, State::Passing));
    }

    #[test]
    fn leading_silence_is_trimmed_up_to_the_queued_amount_and_not_past_the_first_sound() {
        let now = Instant::now();
        let mut answer = bytes(57, 100);
        answer.extend(bytes(58, 60));
        let mut writer = started(now);
        assert_eq!(writer.feed(Feed::Answer(answer.clone()), 640).answer, answer[96 * 2..]);
        assert_eq!((writer.trimmed, writer.queued_at_handover), (96, Some(640)));
        let mut writer = started(now);
        assert_eq!(writer.feed(Feed::Answer(answer.clone()), 48).answer, answer[48 * 2..]);
        assert_eq!(writer.trimmed, 48);
    }

    #[test]
    fn the_trim_carries_over_while_the_thinking_keeps_playing() {
        let now = Instant::now();
        let mut writer = started(now);
        assert!(writer.feed(Feed::Answer(bytes(0, 320)), 640).stream.is_empty());
        assert!(writer.paced());
        assert_eq!(samples(&writer.render(now + THINKING_LIMIT).stream), vec![LEVEL; BLOCK]);
        let out = writer.feed(Feed::Answer(bytes(0, 640)), 600);
        assert_eq!(samples(&out.answer).len(), 640 - 320);
        assert_eq!((writer.trimmed, writer.queued_at_handover), (640, Some(640)));
    }

    #[test]
    fn a_chunk_split_inside_a_sample_stays_aligned() {
        let now = Instant::now();
        let mut writer = started(now);
        let answer = bytes(1000, 800);
        let mut out = writer.feed(Feed::Answer(answer[..401].to_vec()), 0).answer;
        out.extend(writer.feed(Feed::Answer(answer[401..].to_vec()), 0).answer);
        assert_eq!(out, answer);
    }

    #[test]
    fn a_filler_ducks_the_thinking_which_returns_after_a_gap() {
        let now = Instant::now();
        let mut writer = started(now);
        let length = 2 * DUCK;
        writer.feed(Feed::Filler(vec![0; length].into()), 0);
        rendered(&mut writer, now, FILLER_HOLD);
        let out = rendered(&mut writer, now, length + RESUME_GAP + RESUME_RISE);
        assert!(out[0] > LEVEL - 10);
        assert!(out[DUCK / 2] > LEVEL / 3 && out[DUCK / 2] < LEVEL * 2 / 3);
        assert!(out[DUCK - 1..length + RESUME_GAP].iter().all(|&sample| sample == 0));
        let middle = out[length + RESUME_GAP + RESUME_RISE / 2];
        assert!(middle > LEVEL / 3 && middle < LEVEL * 2 / 3, "{middle}");
        assert_eq!(out[length + RESUME_GAP + RESUME_RISE - 1], LEVEL);
    }

    #[test]
    fn a_filler_plays_at_full_level_and_the_answer_fades_it_out() {
        let now = Instant::now();
        let mut writer = started(now);
        writer.feed(Feed::Filler(vec![5000; 16_000].into()), 0);
        rendered(&mut writer, now, FILLER_HOLD);
        let filler = rendered(&mut writer, now, DUCK + BLOCK);
        assert_eq!(filler[DUCK], 5000);
        let out = samples(&writer.feed(Feed::Answer(bytes(1000, HANDOVER_FADE + 8)), 0).stream);
        assert!(out[0] > 5900);
        assert_eq!(out[HANDOVER_FADE..], [1000; 8]);
    }

    #[test]
    fn the_error_tone_starts_at_once_and_is_not_trimmed() {
        let now = Instant::now();
        let mut writer = started(now);
        let mut tone = bytes(0, 32);
        tone.extend(bytes(500, HANDOVER_FADE));
        let out = writer.feed(Feed::EndWith(tone.clone()), 640);
        assert_eq!(out.stream.len(), tone.len());
        assert!(out.answer.is_empty());
        assert!(samples(&out.stream)[0] > LEVEL - 10);
        assert_eq!(samples(&out.stream)[HANDOVER_FADE..], [500; 32]);
        assert_eq!(writer.ended, Some(Ended::Error));
    }

    #[test]
    fn a_fade_out_closes_after_the_end_fade_and_still_takes_the_error_tone() {
        let now = Instant::now();
        let mut writer = started(now);
        writer.feed(Feed::FadeOut(Ended::RunEnd), 0);
        rendered(&mut writer, now, END_FADE - BLOCK);
        assert!(!writer.faded());
        let last = samples(&writer.render(now).stream);
        assert!(writer.faded() && !writer.done());
        assert_eq!(last[BLOCK - 1], 0);
        assert_eq!(writer.ended, Some(Ended::RunEnd));
        let tone = writer.feed(Feed::EndWith(bytes(500, 100)), 0);
        assert_eq!(samples(&tone.stream), vec![500; 100]);
        assert_eq!(writer.ended, Some(Ended::Error));
    }

    #[test]
    fn thinking_ends_by_itself_after_the_limit_and_the_fade() {
        let now = Instant::now();
        let mut writer = started(now);
        writer.render(now + THINKING_LIMIT - Duration::from_millis(1));
        assert!(matches!(writer.state, State::Prelude));
        rendered(&mut writer, now + THINKING_LIMIT, LIMIT_FADE - BLOCK);
        assert!(!writer.faded());
        writer.render(now + THINKING_LIMIT);
        assert!(writer.faded());
        assert_eq!(writer.ended, Some(Ended::Limit));
    }

    #[test]
    fn a_closed_input_fades_the_prelude_and_finishes_a_handover() {
        let now = Instant::now();
        let mut writer = started(now);
        assert!(writer.close_input().stream.is_empty());
        assert!(!writer.done());
        rendered(&mut writer, now, END_FADE);
        assert!(writer.done());
        let mut writer = started(now);
        writer.feed(Feed::Answer(bytes(1000, 100)), 0);
        assert_eq!(writer.close_input().stream.len(), (HANDOVER_FADE - 100) * 2);
        assert!(writer.done());
    }

    #[test]
    fn the_status_file_gives_the_state_and_the_delay_at_the_stream_rate() {
        let status = "state: RUNNING\nowner_pid   : 1234\ntrigger_time: 1.5\ntstamp      : 0.0\ndelay       : 960\navail       : 100\n";
        assert_eq!(parse_status(status, 48_000), Device::Running { delay: 320 });
        assert_eq!(parse_status("state: XRUN\ndelay       : 0\n", 16_000), Device::Underrun);
        assert_eq!(parse_status("closed\n", 16_000), Device::Other);
        assert_eq!(parse_status("state: DRAINING\ndelay       : 960\n", 16_000), Device::Other);
        assert_eq!(parse_rate("access: RW_INTERLEAVED\nrate: 48000 (48000/1)\n"), Some(48_000));
        assert_eq!(parse_rate("closed\n"), None);
        assert_eq!(parse_period("rate: 48000 (48000/1)\nperiod_size: 480\n", 48_000), Some(160));
        assert_eq!(parse_period("rate: 16000 (16000/1)\nperiod_size: 128\n", 16_000), Some(128));
        assert_eq!(parse_period("rate: 16000 (16000/1)\n", 16_000), None);
        assert_eq!(parse_period("period_size: 0\n", 16_000), None);
    }

    fn driven(feeds: Vec<Feed>) -> (Vec<u8>, bool, Option<Ended>) {
        let shared = Shared::new("wood");
        let speaker = Speaker::default();
        speaker.set_tuned(false);
        let first_written = FirstWritten::new(|| {});
        let mut sink = Vec::new();
        let (sender, received) = mpsc::channel();
        for feed in feeds {
            sender.send(feed).unwrap();
        }
        drop(sender);
        let mut outlet = Outlet::new(&mut sink, &speaker, None, &first_written, &shared, None);
        let mut depth = || Depth { device: Device::Running { delay: 0 }, piped: Some(0) };
        drive(Writer::new(thinking(), Instant::now()), &received, &AtomicBool::new(false), &mut depth, &mut outlet).unwrap();
        let ended = shared.report.lock().unwrap().ended;
        (sink, first_written.get().is_some(), ended)
    }

    #[test]
    fn the_first_written_time_is_left_to_the_answer() {
        let (stream, first_written, ended) = driven(vec![Feed::FadeOut(Ended::RunEnd)]);
        assert!(!first_written);
        assert!(stream.len() >= (LEAD + END_FADE) * 2);
        assert_eq!(ended, Some(Ended::RunEnd));
        let (stream, first_written, ended) = driven(vec![Feed::Answer(bytes(1000, 1600))]);
        assert!(first_written);
        assert_eq!(stream.len(), (LEAD + 1600) * 2 + 160);
        assert_eq!(ended, Some(Ended::Answer));
    }

    fn stalled(feeds: Vec<Feed>, stopping: bool, piped: usize) -> (usize, Option<Ended>) {
        let (result, returned) = mpsc::channel();
        thread::spawn(move || {
            let shared = Shared::new("wood");
            let speaker = Speaker::default();
            speaker.set_tuned(false);
            let first_written = FirstWritten::new(|| {});
            let mut sink = Vec::new();
            let (sender, received) = mpsc::channel();
            for feed in feeds {
                sender.send(feed).unwrap();
            }
            drop(sender);
            let mut outlet = Outlet::new(&mut sink, &speaker, None, &first_written, &shared, None);
            let mut depth = || Depth { device: Device::Other, piped: Some(piped) };
            drive(Writer::new(thinking(), Instant::now()), &received, &AtomicBool::new(stopping), &mut depth, &mut outlet).unwrap();
            let ended = shared.report.lock().unwrap().ended;
            result.send((sink.len(), ended)).unwrap();
        });
        returned.recv_timeout(Duration::from_secs(5)).expect("the writer did not return")
    }

    #[test]
    fn a_dropped_playback_returns_at_once_from_a_device_that_is_gone() {
        assert_eq!(stalled(Vec::new(), true, 0), (LEAD * 2, None));
    }

    #[test]
    fn a_closing_stream_ends_by_time_when_the_device_takes_nothing() {
        assert_eq!(stalled(Vec::new(), false, LEAD), (LEAD * 2 + 160, Some(Ended::RunEnd)));
    }

    #[test]
    fn switching_the_thinking_sound_off_is_reported_as_that() {
        let (_, ended) = stalled(vec![Feed::FadeOut(Ended::SwitchedOff)], false, 0);
        assert_eq!(ended, Some(Ended::SwitchedOff));
        assert_eq!(Report { ended, ..Report::default() }.json()["ended"], "switched_off");
    }

    #[test]
    fn the_report_names_a_filler_once_it_was_written_and_says_when_the_answer_cut_it() {
        let shared = Shared::new("wood");
        let speaker = Speaker::default();
        speaker.set_tuned(false);
        let first_written = FirstWritten::new(|| {});
        shared.report.lock().unwrap().filler = Some(("Moment.".into(), "0123456789abcdef".into()));
        let before = shared.report.lock().unwrap().json();
        assert!(before["filler"].is_null() && before.get("filler_key").is_none());
        assert_eq!(before["filler_skip"], "not_due");
        let now = Instant::now();
        let mut writer = Writer::new(thinking(), now);
        let mut sink = Vec::new();
        let mut outlet = Outlet::new(&mut sink, &speaker, None, &first_written, &shared, None);
        let mut depth = || Depth { device: Device::Running { delay: 0 }, piped: Some(0) };
        writer.feed(Feed::Filler(vec![5000; 16_000].into()), 0);
        for _ in 0..FILLER_HOLD / BLOCK + 4 {
            outlet.write(writer.render(now), &mut depth).unwrap();
            note(&shared, &writer);
        }
        let output = writer.feed(Feed::Answer(bytes(1000, 1600)), 0);
        note(&shared, &writer);
        outlet.write(output, &mut depth).unwrap();
        let report = shared.report.lock().unwrap();
        assert!(report.filler_written.is_some() && report.filler_cut);
        let json = report.json();
        assert_eq!((&json["filler"], &json["filler_key"], &json["filler_cut"]), (&json!("Moment."), &json!("0123456789abcdef"), &json!(true)));
        assert!(json.get("filler_skip").is_none());
    }

    #[test]
    fn a_filler_waits_for_the_hold_and_starts_on_a_block_boundary() {
        let now = Instant::now();
        let mut writer = started(now);
        writer.feed(Feed::Filler(vec![5000; 3200].into()), 0);
        assert!(writer.filler_pending());
        for block in 0..FILLER_HOLD / BLOCK {
            let output = writer.render(now);
            assert!(!output.filler, "{block}");
            assert!(samples(&output.stream).iter().all(|&sample| sample == LEVEL), "{block}");
        }
        assert!(writer.filler_pending());
        let output = writer.render(now);
        assert!(output.filler && !writer.filler_pending());
        assert!(samples(&output.stream)[0] > LEVEL - 10);
        assert!(samples(&output.stream)[BLOCK - 1] > LEVEL);
    }

    #[test]
    fn a_second_filler_while_one_waits_or_plays_is_ignored() {
        let now = Instant::now();
        let mut writer = started(now);
        writer.feed(Feed::Filler(vec![5000; 3200].into()), 0);
        writer.feed(Feed::Filler(vec![7000; 3200].into()), 0);
        rendered(&mut writer, now, FILLER_HOLD + BLOCK);
        writer.feed(Feed::Filler(vec![7000; 3200].into()), 0);
        assert!(!writer.filler_pending());
        assert_eq!(writer.filler.as_ref().map(|(clip, _)| clip[0]), Some(5000));
    }

    #[test]
    fn an_answer_inside_the_hold_wins_and_the_filler_never_plays() {
        let now = Instant::now();
        let mut writer = started(now);
        writer.feed(Feed::Filler(vec![5000; 3200].into()), 0);
        rendered(&mut writer, now, 2 * BLOCK);
        let out = samples(&writer.feed(Feed::Answer(bytes(1000, HANDOVER_FADE + 8)), 0).stream);
        assert!(out[0] > 1000 + LEVEL - 10);
        assert_eq!(out[HANDOVER_FADE..], [1000; 8]);
        assert!(!writer.filler_pending() && writer.filler.is_none() && !writer.filler_cut);
        assert_eq!(writer.ended, Some(Ended::Answer));
        let mut writer = started(now);
        writer.feed(Feed::Filler(vec![5000; 3200].into()), 0);
        writer.feed(Feed::EndWith(bytes(0, 8)), 0);
        assert!(!writer.filler_pending() && writer.filler.is_none());
    }

    type Recorded = Arc<Mutex<Vec<(Instant, Instant, Vec<u8>)>>>;

    fn event_tap() -> (Tap, Recorded) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded = events.clone();
        let filler: levels::FillerEvent = Arc::new(move |at, until, levels| recorded.lock().unwrap().push((at, until, levels)));
        (Tap { wanted: Arc::new(AtomicBool::new(true)), queue: Arc::new(levels::OutQueue::default()), filler, wake: Arc::new(|| {}) }, events)
    }

    #[test]
    fn the_filler_event_leads_the_first_sample_by_the_queue_and_the_hold() {
        let shared = Shared::new("wood");
        let speaker = Speaker::default();
        speaker.set_tuned(false);
        let first_written = FirstWritten::new(|| {});
        let (tap, events) = event_tap();
        let (sender, received) = mpsc::channel();
        sender.send(Feed::Filler(vec![5000; 24_000].into())).unwrap();
        sender.send(Feed::FadeOut(Ended::RunEnd)).unwrap();
        drop(sender);
        let mut sink = Vec::new();
        let mut outlet = Outlet::new(&mut sink, &speaker, None, &first_written, &shared, Some(tap));
        let mut depth = || Depth { device: Device::Running { delay: 480 }, piped: Some(0) };
        drive(Writer::new(thinking(), Instant::now()), &received, &AtomicBool::new(false), &mut depth, &mut outlet).unwrap();
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1);
        let (at, until, envelope) = &events[0];
        assert_eq!(until.duration_since(*at), Duration::from_millis(1500));
        assert_eq!(envelope.len(), 47);
        let report = shared.report.lock().unwrap();
        let event = report.filler_event.unwrap();
        assert_eq!((event.at, event.until), (*at, *until));
        let lead = event.at.duration_since(event.sent);
        assert!(lead <= Duration::from_millis(80) && lead >= Duration::from_millis(70), "{lead:?}");
        assert!(report.json()["filler_lead_us"].as_u64().unwrap() >= 70_000);
    }

    #[test]
    fn an_answer_inside_the_hold_still_sends_the_event_and_the_phrase_is_not_written() {
        let shared = Shared::new("wood");
        let speaker = Speaker::default();
        speaker.set_tuned(false);
        let first_written = FirstWritten::new(|| {});
        let (tap, events) = event_tap();
        let (sender, received) = mpsc::channel();
        sender.send(Feed::Filler(vec![5000; 16_000].into())).unwrap();
        sender.send(Feed::Answer(bytes(1000, 1600))).unwrap();
        drop(sender);
        let mut sink = Vec::new();
        let mut outlet = Outlet::new(&mut sink, &speaker, None, &first_written, &shared, Some(tap));
        let mut depth = || Depth { device: Device::Running { delay: 0 }, piped: Some(0) };
        drive(Writer::new(thinking(), Instant::now()), &received, &AtomicBool::new(false), &mut depth, &mut outlet).unwrap();
        assert_eq!(events.lock().unwrap().len(), 1);
        let report = shared.report.lock().unwrap();
        assert!(report.filler_written.is_none() && !report.filler_cut);
        assert_eq!(report.json()["filler"], serde_json::Value::Null);
        assert_eq!(report.ended, Some(Ended::Answer));
    }

    #[test]
    fn answer_blocks_reach_the_queue_stamped_from_the_measured_depth_and_the_thinking_sound_never_does() {
        let shared = Shared::new("wood");
        let speaker = Speaker::default();
        speaker.set_tuned(false);
        let first_written = FirstWritten::new(|| {});
        let (tap, _) = event_tap();
        let queue = tap.queue.clone();
        let (sender, received) = mpsc::channel();
        sender.send(Feed::Answer(bytes(8000, 2048))).unwrap();
        drop(sender);
        let mut sink = Vec::new();
        let mut outlet = Outlet::new(&mut sink, &speaker, None, &first_written, &shared, Some(tap));
        let mut depth = || Depth { device: Device::Running { delay: 640 }, piped: Some(0) };
        let begin = Instant::now();
        drive(Writer::new(thinking(), begin), &received, &AtomicBool::new(false), &mut depth, &mut outlet).unwrap();
        let blocks = queue.take_due(begin + Duration::from_secs(60));
        assert_eq!(blocks.len(), 4);
        assert!(blocks.iter().all(|block| block.level > 200));
        assert!(blocks[0].at >= begin + Duration::from_millis(50));
        for pair in blocks.windows(2) {
            assert!(pair[1].at >= pair[0].at + Duration::from_millis(32));
        }
    }

    #[test]
    fn no_filler_starts_once_the_answer_is_being_trimmed() {
        let now = Instant::now();
        let mut writer = started(now);
        writer.feed(Feed::Answer(bytes(0, 100)), 640);
        writer.feed(Feed::Filler(vec![5000; 1600].into()), 0);
        assert!(!writer.filler_pending());
        rendered(&mut writer, now, FILLER_HOLD + BLOCK);
        assert!(writer.filler.is_none() && !writer.render(now).filler);
    }

    #[test]
    fn a_taken_stream_cannot_close_itself_and_a_closed_one_cannot_be_taken() {
        let shared = Shared::new("wood");
        assert!(shared.take() && shared.taken());
        assert!(!shared.close() && !shared.take());
        let shared = Shared::new("wood");
        assert!(shared.close());
        assert!(!shared.take() && !shared.taken());
    }
}
