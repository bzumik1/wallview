use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::aec::Preset;
use super::echo::{self, Echo, EchoPath, SharedLoopback};
use super::suppressor::{Suppressor, HOP};
use crate::media::{Biquad, Limiter};

pub const SAMPLE_RATE: u32 = 16_000;
pub const CHUNK_SAMPLES: usize = 512;
pub const CAPTURE_CHANNELS: usize = 4;
pub const CAPTURE_SAMPLE_BYTES: usize = 4;
const MICROPHONE_CHANNELS: [usize; 2] = [2, 3];
pub const SETTLE_SAMPLES: usize = SAMPLE_RATE as usize / 4;
const HIGH_PASS_HZ: f64 = 100.0;
const HIGH_PASS_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
const OUTPUT_HIGH_PASS_HZ: f64 = 120.0;
const OUTPUT_HIGH_PASS_QS: [f64; 2] = [0.541_196_100_146_197, 1.306_562_964_876_377];
const CAPTURE_TO_OUTPUT: f64 = 1.0 / 65_536.0;
const FULL_SCALE: f64 = 32_768.0;
pub const WAKE_GAIN_DB: i32 = 24;
const WAKE_HOLD_SAMPLES: usize = SAMPLE_RATE as usize;
const WAKE_LAG_LIMIT: usize = SAMPLE_RATE as usize / 8;
const WAKE_LAG_ENTER: usize = echo::LINEAR_QUEUE_LIMIT;
const WAKE_REPORT_SAMPLES: usize = 60 * SAMPLE_RATE as usize;
const WAKE_FADE_SAMPLES: usize = 128;
const PLAYBACK_HOLD_SAMPLES: usize = SAMPLE_RATE as usize / 2;

pub type Meter = Box<dyn FnMut(f64) + Send>;
pub type Suppression = Arc<AtomicBool>;

#[derive(Debug, PartialEq, Eq)]
pub struct WakeChunk(pub Vec<u8>);

#[derive(Debug)]
pub struct Chunk {
    pub wake: WakeChunk,
    pub stream: Vec<u8>,
    pub captured: Instant,
}

impl PartialEq for Chunk {
    fn eq(&self, other: &Self) -> bool {
        self.wake == other.wake && self.stream == other.stream
    }
}

struct Output {
    pending: Vec<u8>,
    limiter: Limiter,
}

impl Output {
    fn new() -> Self {
        Output { pending: Vec::new(), limiter: Limiter::new(SAMPLE_RATE as f64) }
    }

    fn emit(&mut self, filtered: f64, factor: f32) {
        let limited = self.limiter.run(filtered * f64::from(factor) / FULL_SCALE) * FULL_SCALE;
        let sample = limited.round().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
        self.pending.extend_from_slice(&sample.to_le_bytes());
    }
}

type Heard = (f32, bool);

struct WakeFeed {
    plain: VecDeque<f32>,
    first: u64,
    cursor: u64,
    quiet: usize,
    fresh: usize,
    linear_end: u64,
    lagging: bool,
    deaf: usize,
    lost: u32,
    since_report: usize,
}

impl WakeFeed {
    fn new() -> Self {
        WakeFeed { plain: VecDeque::new(), first: 0, cursor: 0, quiet: WAKE_HOLD_SAMPLES, fresh: 0, linear_end: 0, lagging: true, deaf: 0, lost: 0, since_report: 0 }
    }

    fn hear(&mut self, sample: f32) {
        self.plain.push_back(sample);
        self.fresh += 1;
    }

    fn end(&self) -> u64 {
        self.first + self.plain.len() as u64
    }

    fn plain_mode(&self) -> bool {
        self.quiet >= WAKE_HOLD_SAMPLES
    }

    fn release(&mut self) {
        self.quiet = WAKE_HOLD_SAMPLES;
    }

    fn restart(&mut self) {
        self.linear_end = self.end();
        self.lagging = true;
        self.release();
        self.forget();
    }

    fn forget(&mut self) {
        self.deaf = 0;
        self.lost = 0;
        self.since_report = 0;
    }

    fn trim(&mut self) {
        let behind = (self.cursor - self.first).min(self.plain.len() as u64);
        self.plain.drain(..behind as usize);
        self.first = self.cursor;
    }

    fn take_plain(&mut self, until: u64, output: &mut Vec<Heard>) {
        let until = until.min(self.end());
        if until > self.cursor {
            let from = (self.cursor - self.first) as usize;
            let count = (until - self.cursor) as usize;
            output.extend(self.plain.iter().skip(from).take(count).map(|&sample| (sample, false)));
            self.cursor = until;
        }
        self.trim();
    }

    fn take_report(&mut self) -> Option<(usize, u32)> {
        if self.since_report < WAKE_REPORT_SAMPLES {
            return None;
        }
        self.since_report = 0;
        let report = (self.deaf > 0).then_some((self.deaf, self.lost));
        self.deaf = 0;
        self.lost = 0;
        report
    }

    fn advance(&mut self, linear: Option<(u64, &[f32])>, active: bool) -> Vec<Heard> {
        let mut output = Vec::new();
        if let Some((start, samples)) = linear {
            self.linear_end = start + samples.len() as u64;
        }
        let lag = self.end().saturating_sub(self.linear_end);
        let was_lagging = self.lagging;
        let threshold = if was_lagging { WAKE_LAG_ENTER } else { WAKE_LAG_LIMIT };
        self.lagging = lag > threshold as u64;
        if active && self.lagging {
            self.deaf += self.fresh;
            self.lost += u32::from(!was_lagging);
        }
        self.since_report += self.fresh;
        if self.lagging {
            self.release();
        }
        self.quiet = if active && !self.lagging { 0 } else { self.quiet.saturating_add(self.fresh) };
        self.fresh = 0;
        if self.plain_mode() {
            self.take_plain(self.end(), &mut output);
            return output;
        }
        if let Some((start, samples)) = linear {
            let end = start + samples.len() as u64;
            if end > self.cursor {
                self.take_plain(start, &mut output);
                output.extend(samples[self.cursor.saturating_sub(start) as usize..].iter().map(|&sample| (sample, true)));
                self.cursor = end;
                self.trim();
            }
        }
        if self.end().saturating_sub(self.cursor) > WAKE_LAG_LIMIT as u64 {
            self.release();
            self.take_plain(self.end(), &mut output);
        }
        output
    }
}

struct Join {
    output: f32,
    linear: bool,
    started: bool,
    offset: f32,
    position: usize,
}

impl Join {
    fn new() -> Self {
        Join { output: 0.0, linear: false, started: false, offset: 0.0, position: WAKE_FADE_SAMPLES }
    }

    fn rest(&mut self, sample: f32) {
        self.output = sample;
        self.linear = false;
        self.started = true;
    }

    fn settling(&self) -> bool {
        self.position < WAKE_FADE_SAMPLES
    }

    fn blend(&mut self, (sample, linear): Heard) -> f32 {
        if self.started && linear != self.linear {
            let step = self.output - sample;
            self.offset = if step.is_finite() { step } else { 0.0 };
            self.position = 0;
        }
        let weight = if self.position < WAKE_FADE_SAMPLES {
            (0.5 + 0.5 * (std::f64::consts::PI * (self.position as f64 + 0.5) / WAKE_FADE_SAMPLES as f64).cos()) as f32
        } else {
            0.0
        };
        self.position = (self.position + 1).min(WAKE_FADE_SAMPLES);
        self.output = sample + self.offset * weight;
        self.linear = linear;
        self.started = true;
        self.output
    }
}

pub fn queued_samples(backlog_bytes: usize, echo_samples: usize, lookahead: usize, pending_samples: usize) -> usize {
    backlog_bytes / (CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES) + echo_samples + lookahead + pending_samples
}

pub fn capture_start(now: Instant, queued_samples: usize, chunks_from_the_end: usize) -> Instant {
    let samples = queued_samples + CHUNK_SAMPLES * chunks_from_the_end;
    now.checked_sub(Duration::from_secs_f64(samples as f64 / f64::from(SAMPLE_RATE))).unwrap_or(now)
}

pub struct Conditioner {
    settle: usize,
    high_pass: Biquad,
    output_high_pass: [Biquad; 2],
    wake_high_pass: [Biquad; 2],
    partial: Vec<u8>,
    stream: Output,
    wake: Output,
    echo: Option<EchoPath>,
    wake_feed: Option<WakeFeed>,
    join: Join,
    queued: Vec<f32>,
    deferred: bool,
    stream_factor: f32,
    reattachable: bool,
    suppression: Option<(Suppression, Suppressor)>,
    suppressing: bool,
    playback: usize,
    splice: Join,
    meter: Option<Meter>,
    metered_sum: f64,
    metered_samples: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wiring {
    Plain,
    Stream(Preset),
    Wake { stream: Option<Preset> },
}

pub fn reference_wanted(injected: bool, preset: Option<Preset>, listening: bool) -> bool {
    !injected && (preset.is_some() || listening)
}

pub fn wiring(injected: bool, preset: Option<Preset>, listening: bool, loopback: bool) -> Wiring {
    if !reference_wanted(injected, preset, listening) {
        return Wiring::Plain;
    }
    match (listening, preset) {
        (true, stream) => Wiring::Wake { stream },
        (false, Some(preset)) if loopback => Wiring::Stream(preset),
        (false, _) => Wiring::Plain,
    }
}

pub fn high_pass() -> Biquad {
    Biquad::high_pass(SAMPLE_RATE as f64, HIGH_PASS_HZ, HIGH_PASS_Q)
}

fn sample(frame: &[u8], channel: usize) -> f64 {
    let offset = channel * CAPTURE_SAMPLE_BYTES;
    f64::from(i32::from_le_bytes([frame[offset], frame[offset + 1], frame[offset + 2], frame[offset + 3]]))
}

fn output_high_pass() -> [Biquad; 2] {
    let [first, second] = OUTPUT_HIGH_PASS_QS.map(|q| Biquad::high_pass(SAMPLE_RATE as f64, OUTPUT_HIGH_PASS_HZ, q));
    [first, Biquad::high_pass_retuning(&high_pass(), &second)]
}

fn filter(sections: &mut [Biquad; 2], output: f32) -> f64 {
    let finite = if output.is_finite() { f64::from(output) } else { 0.0 };
    sections.iter_mut().fold(finite, |value, section| section.run(value))
}

fn factor(gain_db: i32) -> f32 {
    10f32.powf(gain_db as f32 / 20.0)
}

impl Conditioner {
    pub fn new() -> Self {
        Conditioner {
            settle: SETTLE_SAMPLES,
            high_pass: high_pass(),
            output_high_pass: output_high_pass(),
            wake_high_pass: output_high_pass(),
            partial: Vec::new(),
            stream: Output::new(),
            wake: Output::new(),
            echo: None,
            wake_feed: None,
            join: Join::new(),
            queued: Vec::new(),
            deferred: false,
            stream_factor: 1.0,
            reattachable: false,
            suppression: None,
            suppressing: false,
            playback: 0,
            splice: Join::new(),
            meter: None,
            metered_sum: 0.0,
            metered_samples: 0,
        }
    }

    pub fn metered(self, meter: Meter) -> Self {
        Conditioner { meter: Some(meter), ..self }
    }

    pub fn suppressing(self, wanted: Option<Suppression>) -> Self {
        Conditioner { suppression: wanted.map(|flag| (flag, Suppressor::new())), ..self }
    }

    fn follow_suppression(&mut self, wake_factor: f32) {
        let Some((flag, suppressor)) = &mut self.suppression else {
            return;
        };
        let wanted = flag.load(Ordering::SeqCst);
        if wanted == self.suppressing {
            return;
        }
        self.suppressing = wanted;
        let pending = if wanted { Vec::new() } else { suppressor.pending().to_vec() };
        suppressor.reset();
        for sample in pending {
            self.put_wake(f64::from(sample) * FULL_SCALE, wake_factor, false);
        }
    }

    fn suppress_wake(&mut self, filtered: f64, factor: f32, linear: bool) {
        let playing = self.playback > 0;
        self.playback = self.playback.saturating_sub(1);
        let suppressor = self.suppression.as_mut().filter(|_| self.suppressing).map(|(_, suppressor)| suppressor);
        let Some(suppressor) = suppressor else {
            return self.put_wake(filtered, factor, false);
        };
        suppressor.select(usize::from(linear));
        suppressor.playback(playing);
        let Some(block) = suppressor.run((filtered / FULL_SCALE) as f32) else {
            return;
        };
        let mut hop = [0.0; HOP];
        hop.copy_from_slice(block);
        for sample in hop {
            self.put_wake(f64::from(sample) * FULL_SCALE, factor, true);
        }
    }

    fn put_wake(&mut self, value: f64, factor: f32, suppressed: bool) {
        let value = match self.suppression {
            None => value,
            Some(_) if suppressed || self.splice.linear || self.splice.settling() => f64::from(self.splice.blend((value as f32, suppressed))),
            Some(_) => {
                self.splice.rest(value as f32);
                value
            }
        };
        self.wake.emit(value, factor);
    }

    fn measure(&mut self, output: f64) {
        let Some(meter) = &mut self.meter else {
            return;
        };
        self.metered_sum += output * output;
        self.metered_samples += 1;
        if self.metered_samples == CHUNK_SAMPLES {
            meter(self.metered_sum / CHUNK_SAMPLES as f64);
            self.metered_sum = 0.0;
            self.metered_samples = 0;
        }
    }

    pub fn delay(&self) -> usize {
        self.stream.limiter.lookahead()
    }

    fn emit(&mut self, output: f32, stream_factor: f32, wake_factor: f32) {
        let filtered = filter(&mut self.output_high_pass, output);
        self.stream.emit(filtered, stream_factor);
        self.suppress_wake(filtered, wake_factor, false);
    }

    pub fn with_echo(echo: EchoPath) -> Self {
        Conditioner { echo: Some(echo), ..Conditioner::new() }
    }

    pub fn with_linear_wake(mut echo: EchoPath) -> Self {
        echo.record_linear();
        Conditioner { echo: Some(echo), wake_feed: Some(WakeFeed::new()), ..Conditioner::new() }
    }

    pub fn wired(wiring: Wiring, reference: Option<(SharedLoopback, Vec<Arc<AtomicBool>>)>) -> Self {
        match (wiring, reference) {
            (Wiring::Stream(preset), Some((loopback, overruns))) => Conditioner::with_echo(EchoPath::new(preset, loopback, overruns)),
            (Wiring::Wake { stream: Some(preset) }, Some((loopback, overruns))) => Conditioner::with_linear_wake(EchoPath::new(preset, loopback, overruns)),
            (Wiring::Wake { stream: None }, Some((loopback, overruns))) => Conditioner { reattachable: true, ..Conditioner::with_linear_wake(EchoPath::linear_only(loopback, overruns)) },
            (Wiring::Wake { stream }, None) => Conditioner { wake_feed: Some(WakeFeed::new()), reattachable: stream.is_none(), ..Conditioner::new() },
            (Wiring::Plain | Wiring::Stream(_), _) => Conditioner::new(),
        }
    }

    pub fn wants_reference(&self) -> bool {
        self.reattachable && self.echo.is_none()
    }

    pub fn attach(&mut self, loopback: SharedLoopback, overruns: Vec<Arc<AtomicBool>>) {
        let Some(feed) = &mut self.wake_feed else {
            return;
        };
        let mut path = EchoPath::linear_only(loopback, overruns);
        path.record_linear();
        path.resume_at(feed.end());
        feed.restart();
        self.echo = Some(path);
    }

    fn cancelled_stream(&self) -> bool {
        self.echo.as_ref().is_some_and(EchoPath::suppressing)
    }

    fn emit_plain(&mut self, output: f32, stream_factor: f32, wake_factor: f32) {
        if self.wake_feed.is_none() {
            return self.emit(output, stream_factor, wake_factor);
        }
        let filtered = filter(&mut self.output_high_pass, output);
        self.stream.emit(filtered, stream_factor);
    }

    #[allow(dead_code)]
    pub fn echo_mut(&mut self) -> Option<&mut EchoPath> {
        self.echo.as_mut()
    }

    #[allow(dead_code)]
    pub fn push(&mut self, interleaved: &[u8], gain_db: i32) -> Vec<Chunk> {
        self.push_with_backlog(interleaved, gain_db, 0)
    }

    pub fn push_with_backlog(&mut self, interleaved: &[u8], gain_db: i32, backlog_bytes: usize) -> Vec<Chunk> {
        let mut chunks = self.begin(interleaved, gain_db, backlog_bytes);
        chunks.extend(self.complete());
        chunks
    }

    pub fn begin(&mut self, interleaved: &[u8], gain_db: i32, backlog_bytes: usize) -> Vec<Chunk> {
        self.stream_factor = factor(gain_db);
        let wake_factor = factor(WAKE_GAIN_DB);
        let frame_bytes = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let cancelled = self.cancelled_stream();
        self.follow_suppression(wake_factor);
        self.partial.extend_from_slice(interleaved);
        let whole = self.partial.len() / frame_bytes * frame_bytes;
        let frames: Vec<u8> = self.partial.drain(..whole).collect();
        for frame in frames.chunks_exact(frame_bytes) {
            let input = MICROPHONE_CHANNELS.iter().map(|&channel| sample(frame, channel)).sum::<f64>() / MICROPHONE_CHANNELS.len() as f64 * CAPTURE_TO_OUTPUT;
            let filtered = self.high_pass.run(input);
            if self.settle > 0 {
                self.settle -= 1;
                continue;
            }
            self.measure(filtered);
            let output = filtered as f32;
            if let Some(feed) = &mut self.wake_feed {
                feed.hear(output);
            }
            if self.echo.is_some() {
                self.queued.push(output / FULL_SCALE as f32);
            }
            if !cancelled {
                self.emit_plain(output, self.stream_factor, wake_factor);
            }
        }
        if cancelled {
            self.run_echo();
            self.stream.limiter.resync();
            return self.cut(backlog_bytes);
        }
        self.stream.limiter.resync();
        self.deferred = self.echo.is_some();
        let plain = self.wake_feed.as_mut().filter(|feed| feed.plain_mode()).map(|feed| {
            let mut heard = Vec::new();
            feed.take_plain(feed.end(), &mut heard);
            heard
        });
        if let Some(heard) = plain {
            self.emit_wake(heard);
        }
        self.wake.limiter.resync();
        self.cut(backlog_bytes)
    }

    pub fn complete(&mut self) -> Vec<Chunk> {
        if !std::mem::take(&mut self.deferred) {
            return Vec::new();
        }
        self.run_echo();
        self.cut(0)
    }

    fn run_echo(&mut self) {
        let (stream_factor, wake_factor) = (self.stream_factor, factor(WAKE_GAIN_DB));
        let cancelled = self.cancelled_stream();
        let queued = std::mem::take(&mut self.queued);
        let mut linear = None;
        let mut ended = false;
        let processed = match &mut self.echo {
            None => Vec::new(),
            Some(path) => {
                let echo = path.push(&queued);
                let audible = path.take_audible();
                if audible {
                    self.playback = PLAYBACK_HOLD_SAMPLES;
                }
                if self.wake_feed.is_some() {
                    let samples: Vec<f32> = path.take_linear().into_iter().map(|sample| sample * FULL_SCALE as f32).collect();
                    if !samples.is_empty() {
                        let active = audible && path.locked();
                        linear = Some((path.linear_end() - samples.len() as u64, samples, active));
                    }
                }
                match echo {
                    Echo::Samples(samples) => samples,
                    Echo::Ended(samples) => {
                        if !self.reattachable {
                            crate::log_warning!("voice: the speaker loopback ended, echo cancellation off until the microphone reopens");
                        }
                        ended = true;
                        samples
                    }
                }
            }
        };
        if ended {
            self.echo = None;
        }
        if cancelled {
            for sample in processed {
                self.emit_plain(sample * FULL_SCALE as f32, stream_factor, wake_factor);
            }
        }
        if let Some(feed) = &mut self.wake_feed {
            if ended {
                feed.release();
                feed.forget();
            }
            let (arrived, active) = match &linear {
                Some((start, samples, active)) => (Some((*start, samples.as_slice())), *active && !ended),
                None => (None, false),
            };
            let heard = feed.advance(arrived, active);
            if let Some((deaf, lost)) = feed.take_report() {
                crate::log_notice!("voice: while the speaker played, the wake word heard the plain microphone for {:.1} s of the last minute because the echo canceller's output lagged by more than 125 ms and had not come back under 62.5 ms ({lost} times)", deaf as f64 / f64::from(SAMPLE_RATE));
            }
            self.emit_wake(heard);
        }
        self.wake.limiter.resync();
    }

    fn emit_wake(&mut self, heard: Vec<Heard>) {
        let wake_factor = factor(WAKE_GAIN_DB);
        for sample in heard {
            let linear = sample.1;
            let blended = self.join.blend(sample);
            let filtered = filter(&mut self.wake_high_pass, blended);
            self.suppress_wake(filtered, wake_factor, linear);
        }
    }

    fn cut(&mut self, backlog_bytes: usize) -> Vec<Chunk> {
        let now = Instant::now();
        let ready = self.stream.pending.len() / (CHUNK_SAMPLES * 2);
        let held = self.echo.as_ref().filter(|path| path.suppressing()).map_or(0, EchoPath::held_samples);
        let queued = queued_samples(backlog_bytes, held, self.stream.limiter.lookahead(), self.stream.pending.len() % (CHUNK_SAMPLES * 2) / 2);
        let mut chunks = Vec::new();
        while let Some(stream) = take_chunk(&mut self.stream.pending) {
            let captured = capture_start(now, queued, ready.saturating_sub(chunks.len()));
            chunks.push(Chunk { wake: WakeChunk(Vec::new()), stream, captured });
        }
        let wake = std::mem::take(&mut self.wake.pending);
        if !wake.is_empty() {
            match chunks.first_mut() {
                Some(chunk) => chunk.wake = WakeChunk(wake),
                None => chunks.push(Chunk { wake: WakeChunk(wake), stream: Vec::new(), captured: now }),
            }
        }
        chunks
    }
}

fn take_chunk(pending: &mut Vec<u8>) -> Option<Vec<u8>> {
    (pending.len() >= CHUNK_SAMPLES * 2).then(|| pending.drain(..CHUNK_SAMPLES * 2).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::aec::Preset;
    use crate::voice::echo::{self, ReferenceConditioner};

    fn capture(frames: &[(i16, i16)]) -> Vec<u8> {
        frames
            .iter()
            .flat_map(|&(microphone, other)| {
                (0..CAPTURE_CHANNELS).flat_map(move |channel| {
                    let sample = if MICROPHONE_CHANNELS.contains(&channel) { microphone } else { other };
                    ((sample as i32) << 16).to_le_bytes()
                })
            })
            .collect()
    }

    fn mono(chunk: &[u8]) -> Vec<i16> {
        chunk.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect()
    }

    #[test]
    fn the_microphone_path_is_a_fourth_order_butterworth_at_120_hz() {
        let level = |hz: f64| {
            let (mut input, mut output) = (high_pass(), output_high_pass());
            let power = (0..SAMPLE_RATE as usize * 2)
                .map(|index| (index as f64 * 2.0 * std::f64::consts::PI * hz / SAMPLE_RATE as f64).sin())
                .map(|sample| output.iter_mut().fold(input.run(sample), |value, section| section.run(value)))
                .skip(SAMPLE_RATE as usize)
                .map(|value| value * value)
                .sum::<f64>()
                / SAMPLE_RATE as f64;
            10.0 * (2.0 * power).log10()
        };
        assert!((-31.5..-29.5).contains(&level(50.0)), "{}", level(50.0));
        assert!((-7.4..-7.1).contains(&level(100.0)), "{}", level(100.0));
        assert!((-3.2..-2.8).contains(&level(120.0)), "{}", level(120.0));
        assert!(level(300.0).abs() < 0.01, "{}", level(300.0));
        assert!(level(1000.0).abs() < 0.01, "{}", level(1000.0));
    }

    #[test]
    fn the_conditioner_takes_50_hz_down_by_30_db() {
        let tone: Vec<(i16, i16)> = (0..SAMPLE_RATE as usize * 2)
            .map(|index| (((index as f64 * 2.0 * std::f64::consts::PI * 50.0 / SAMPLE_RATE as f64).sin() * 10_000.0) as i16, 0))
            .collect();
        let chunks = Conditioner::new().push(&capture(&tone), 0);
        let peak = chunks[chunks.len() - 10..].iter().flat_map(|chunk| mono(&chunk.stream)).map(|sample| sample.unsigned_abs()).max().unwrap();
        assert!((280..=320).contains(&peak), "{peak}");
    }

    #[test]
    fn each_chunk_is_stamped_with_the_start_of_its_capture_one_chunk_length_apart() {
        let before = Instant::now();
        let chunks = Conditioner::new().push(&capture(&vec![(0, 0); SAMPLE_RATE as usize]), 0);
        let after = Instant::now();
        let length = Duration::from_secs_f64(CHUNK_SAMPLES as f64 / f64::from(SAMPLE_RATE));
        assert!(chunks.len() > 3);
        for pair in chunks.windows(2) {
            let gap = pair[1].captured.duration_since(pair[0].captured);
            assert!(gap.abs_diff(length) < Duration::from_micros(10), "{gap:?}");
        }
        let last = chunks.last().unwrap();
        assert!(last.captured + length <= after + Duration::from_micros(10));
        assert!(chunks[0].captured + length * chunks.len() as u32 + Duration::from_millis(32) > before);
    }

    #[test]
    fn the_queued_latency_adds_the_pipe_the_echo_fifo_the_look_ahead_and_the_partial_block() {
        let frame = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        assert_eq!(queued_samples(0, 0, 0, 0), 0);
        assert_eq!(queued_samples(512 * frame, 0, 0, 0), 512);
        assert_eq!(queued_samples(512 * frame + frame - 1, 0, 0, 0), 512);
        assert_eq!(queued_samples(512 * frame, 300, 80, 100), 992);
    }

    #[test]
    fn a_chunk_starts_its_own_length_plus_everything_queued_behind_it_before_now() {
        let now = Instant::now() + Duration::from_secs(10);
        let at = |samples: usize, chunks: usize| now.duration_since(capture_start(now, samples, chunks));
        assert_eq!(at(0, 1), Duration::from_millis(32));
        assert_eq!(at(0, 3), Duration::from_millis(96));
        assert_eq!(at(1600, 1), Duration::from_millis(132));
        assert_eq!(at(160, 2), Duration::from_millis(74));
    }

    #[test]
    fn a_backlog_in_the_pipe_moves_every_stamp_earlier() {
        let data = capture(&vec![(0, 0); SAMPLE_RATE as usize]);
        let plain = Conditioner::new().push(&data, 0);
        let behind = Conditioner::new().push_with_backlog(&data, 0, 8000 * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES);
        assert_eq!(plain.len(), behind.len());
        let shift = plain[3].captured.duration_since(behind[3].captured);
        assert!(shift.abs_diff(Duration::from_millis(500)) < Duration::from_millis(50), "{shift:?}");
    }

    #[test]
    fn drops_the_first_250_ms_and_delivers_512_sample_stream_chunks_and_every_wake_sample_at_once() {
        let mut conditioner = Conditioner::new();
        let second = capture(&vec![(0, 0); SAMPLE_RATE as usize]);
        let chunks = conditioner.push(&second, 0);
        assert_eq!(chunks.len(), (SAMPLE_RATE as usize - SETTLE_SAMPLES) / CHUNK_SAMPLES);
        assert!(chunks.iter().all(|chunk| chunk.stream.len() == CHUNK_SAMPLES * 2));
        assert_eq!(chunks.iter().map(|chunk| chunk.wake.0.len()).sum::<usize>(), (SAMPLE_RATE as usize - SETTLE_SAMPLES) * 2);
    }

    #[test]
    fn keeps_the_low_24_bits_before_rounding() {
        let mut conditioner = Conditioner::new();
        let frame = |raw: i32| -> Vec<u8> {
            (0..CAPTURE_CHANNELS).flat_map(|channel| (if MICROPHONE_CHANNELS.contains(&channel) { raw } else { 0 }).to_le_bytes()).collect()
        };
        let mut data = Vec::new();
        for index in 0..SETTLE_SAMPLES + CHUNK_SAMPLES {
            data.extend(frame(if index % 2 == 0 { 0x0001_A000 } else { -0x0001_A000 }));
        }
        let chunks = conditioner.push(&data, 0);
        let last = mono(&chunks.last().unwrap().stream);
        assert!(last.iter().any(|sample| sample.abs() == 2), "{:?}", &last[..8]);
    }

    #[test]
    fn echo_cancellation_without_a_reference_keeps_the_bytes() {
        let tone: Vec<(i16, i16)> = (0..SAMPLE_RATE as usize).map(|index| (((index as f32 * 0.31).sin() * 3000.0) as i16, 0)).collect();
        let data = capture(&tone);
        for gain in [12, 30] {
            let plain = Conditioner::new().push(&data, gain);
            let mut echo = Conditioner::with_echo(EchoPath::new(Preset::Balanced, SharedLoopback::default(), Vec::new()));
            assert_eq!(echo.push(&data, gain), plain);
        }
    }

    #[test]
    fn the_limiter_delays_by_its_lookahead_and_keeps_its_state_between_reads() {
        let mut frames = vec![(0i16, 0i16); SETTLE_SAMPLES + 2 * CHUNK_SAMPLES];
        frames[SETTLE_SAMPLES + 100].0 = 8000;
        let data = capture(&frames);
        let whole = Conditioner::new().push(&data, 0);
        let mut split = Conditioner::new();
        let pieces: Vec<Vec<u8>> = data.chunks(1000).map(|piece| piece.to_vec()).collect();
        let parts: Vec<Vec<Chunk>> = pieces.iter().map(|piece| split.push(piece, 0)).collect();
        assert!(stream_bytes(&parts) == stream_bytes(&[Conditioner::new().push(&data, 0)]));
        assert!(wake_bytes(&parts) == wake_bytes(&[Conditioner::new().push(&data, 0)]));
        let samples: Vec<i16> = whole.iter().flat_map(|chunk| mono(&chunk.stream)).collect();
        let loudest = (0..samples.len()).max_by_key(|&index| samples[index].unsigned_abs()).unwrap();
        assert_eq!(loudest, 100 + Conditioner::new().delay());
    }

    #[test]
    fn a_sample_that_is_not_a_number_does_not_silence_the_microphone() {
        let mut conditioner = Conditioner::new();
        conditioner.emit(f32::NAN, 1.0, 1.0);
        for index in 0..2 * CHUNK_SAMPLES {
            conditioner.emit(if index % 2 == 0 { 1000.0 } else { -1000.0 }, 1.0, 1.0);
        }
        for output in [&conditioner.stream, &conditioner.wake] {
            assert_eq!(mono(&output.pending).last().map(|sample| sample.abs()), Some(1000));
        }
    }

    #[test]
    fn the_meter_reads_each_block_after_settling_before_the_gain() {
        let tone: Vec<(i16, i16)> = (0..SAMPLE_RATE as usize * 2)
            .map(|index| (((index as f64 * 2.0 * std::f64::consts::PI * 1000.0 / SAMPLE_RATE as f64).sin() * 1000.0) as i16, 9000))
            .collect();
        let blocks = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = blocks.clone();
        let mut conditioner = Conditioner::new().metered(Box::new(move |mean_square| seen.lock().unwrap().push(mean_square)));
        let data = capture(&tone);
        let (first, second) = data.split_at(data.len() / 3 + 5);
        conditioner.push(first, 30);
        conditioner.push(second, 30);
        let blocks = blocks.lock().unwrap();
        assert_eq!(blocks.len(), (tone.len() - SETTLE_SAMPLES) / CHUNK_SAMPLES);
        let last = *blocks.last().unwrap();
        assert!((last / 500_000.0 - 1.0).abs() < 0.02, "{last}");
    }

    #[test]
    fn keeps_partial_frames_between_reads() {
        let mut conditioner = Conditioner::new();
        let data = capture(&vec![(0, 0); SETTLE_SAMPLES + CHUNK_SAMPLES]);
        let (first, second) = data.split_at(3);
        assert!(conditioner.push(first, 0).is_empty());
        assert_eq!(conditioner.push(second, 0).len(), 1);
    }

    #[test]
    fn removes_an_offset_and_ignores_the_other_channels() {
        let mut conditioner = Conditioner::new();
        let data = capture(&vec![(2075, 9000); SAMPLE_RATE as usize * 2]);
        let chunks = conditioner.push(&data, 0);
        let last = mono(&chunks.last().unwrap().stream);
        assert!(last.iter().all(|sample| sample.abs() <= 1), "{:?}", &last[..8]);
    }

    #[test]
    fn averages_the_two_microphones() {
        let frames: Vec<u8> = (0..SAMPLE_RATE as usize * 2)
            .flat_map(|index| {
                let tone = (index as f64 * 2.0 * std::f64::consts::PI * 1000.0 / SAMPLE_RATE as f64).sin();
                let channels = [9000.0, 9000.0, 3000.0 * tone, -2000.0 * tone];
                channels.into_iter().flat_map(|value: f64| ((value as i32) << 16).to_le_bytes())
            })
            .collect();
        let chunks = Conditioner::new().push(&frames, 0);
        let peak = mono(&chunks.last().unwrap().stream).into_iter().map(|sample| sample.unsigned_abs()).max().unwrap();
        assert!((485..=505).contains(&peak), "{peak}");
    }

    #[test]
    fn applies_the_gain_and_limits_peaks_to_the_ceiling() {
        let tone: Vec<(i16, i16)> = (0..SAMPLE_RATE as usize * 2)
            .map(|index| (((index as f32 * 2.0 * std::f32::consts::PI * 1000.0 / SAMPLE_RATE as f32).sin() * 1000.0) as i16, 0))
            .collect();
        let peak = |gain| {
            let mut conditioner = Conditioner::new();
            let chunks = conditioner.push(&capture(&tone), gain);
            mono(&chunks.last().unwrap().stream).into_iter().map(|sample| sample.unsigned_abs()).max().unwrap()
        };
        let plain = peak(0) as f32;
        let louder = peak(20) as f32;
        assert!((louder / plain - 10.0).abs() < 0.2, "{plain} {louder}");
        let loud: Vec<(i16, i16)> = tone.iter().map(|(sample, other)| (sample.saturating_mul(30), *other)).collect();
        let mut conditioner = Conditioner::new();
        let chunks = conditioner.push(&capture(&loud), 30);
        let ceiling = (10f64.powf(crate::media::CEILING_DBFS / 20.0) * FULL_SCALE).round() as u16;
        let last = mono(&chunks.last().unwrap().stream);
        let loudest = last.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
        assert!(loudest <= ceiling && loudest + 2 >= ceiling, "{loudest} {ceiling}");
        assert!(chunks.iter().flat_map(|chunk| mono(&chunk.stream)).all(|sample| sample.unsigned_abs() <= ceiling));
    }

    #[test]
    fn the_wake_word_gets_its_own_gain_and_limiter() {
        let tone = |amplitude: f32| -> Vec<u8> {
            capture(
                &(0..SAMPLE_RATE as usize * 2)
                    .map(|index| (((index as f32 * 2.0 * std::f32::consts::PI * 1000.0 / SAMPLE_RATE as f32).sin() * amplitude) as i16, 0))
                    .collect::<Vec<_>>(),
            )
        };
        let peak = |samples: &[i16]| samples[samples.len() - 4000..].iter().map(|sample| sample.unsigned_abs()).max().unwrap();
        let wake_of = |chunks: Vec<Chunk>| mono(&wake_bytes(&[chunks]));
        let stream_of = |chunks: Vec<Chunk>| mono(&stream_bytes(&[chunks]));
        let (quiet_wake, quiet_stream) = (wake_of(Conditioner::new().push(&tone(1000.0), 0)), stream_of(Conditioner::new().push(&tone(1000.0), 0)));
        let ratio = peak(&quiet_wake) as f32 / peak(&quiet_stream) as f32;
        assert!((ratio - factor(WAKE_GAIN_DB)).abs() < 0.1, "{ratio}");
        let louder = stream_of(Conditioner::new().push(&tone(1000.0), WAKE_GAIN_DB));
        assert!(quiet_wake[..louder.len()] == louder[..]);
        let ceiling = (10f64.powf(crate::media::CEILING_DBFS / 20.0) * FULL_SCALE).round() as u16;
        let (loud_wake, loud_stream) = (wake_of(Conditioner::new().push(&tone(3000.0), 0)), stream_of(Conditioner::new().push(&tone(3000.0), 0)));
        assert!((2950..=3050).contains(&peak(&loud_stream)));
        let wake_peak = peak(&loud_wake);
        assert!(wake_peak <= ceiling && wake_peak + 2 >= ceiling, "{wake_peak} {ceiling}");
        assert!(loud_wake.iter().all(|sample| sample.unsigned_abs() <= ceiling));
    }

    fn marked(range: std::ops::Range<u64>, offset: f32) -> Vec<f32> {
        range.map(|index| index as f32 + offset).collect()
    }

    fn feed_plain(feed: &mut WakeFeed, range: std::ops::Range<u64>) {
        for sample in marked(range, 0.0) {
            feed.hear(sample);
        }
    }

    fn step(feed: &mut WakeFeed, linear: Option<(u64, &[f32])>, active: bool) -> Vec<f32> {
        feed.advance(linear, active).into_iter().map(|(sample, _)| sample).collect()
    }

    fn indices(heard: &[f32]) -> Vec<u64> {
        heard.iter().map(|sample| sample.floor() as u64).collect()
    }

    #[test]
    fn the_wake_feed_passes_the_plain_samples_while_nothing_plays() {
        let mut feed = WakeFeed::new();
        let mut heard = Vec::new();
        for push in 0..4u64 {
            feed_plain(&mut feed, push * 512..(push + 1) * 512);
            let linear = marked(push * 512..(push + 1) * 512 - 100, 0.5);
            heard.extend(step(&mut feed, Some((push * 512, &linear)), false));
        }
        assert_eq!(heard, marked(0..2048, 0.0));
    }

    #[test]
    fn the_wake_feed_switches_both_ways_without_a_duplicate_or_a_skip() {
        let mut feed = WakeFeed::new();
        let mut heard = Vec::new();
        let mut linear_end = 0u64;
        let playing = |push: u64| (4..12).contains(&push) || (60..64).contains(&push);
        let mut modes = Vec::new();
        for push in 0..80u64 {
            let (from, to) = (push * 512, (push + 1) * 512);
            feed_plain(&mut feed, from..to);
            let end = (to - 40) / 128 * 128;
            let linear = marked(linear_end..end, 0.5);
            let before = heard.len();
            heard.extend(step(&mut feed, Some((linear_end, &linear)), playing(push)));
            modes.push(heard[before..].iter().any(|sample| sample.fract() == 0.5));
            linear_end = end;
        }
        assert_eq!(indices(&heard), (0..heard.len() as u64).collect::<Vec<_>>());
        assert!(heard.len() as u64 >= 80 * 512 - 512);
        assert!(!modes[..4].iter().any(|&linear| linear));
        assert!(modes[4..12].iter().all(|&linear| linear));
        assert!(modes[12..30].iter().all(|&linear| linear), "the hold keeps the linear output for 1 s");
        assert!(!modes[44..60].iter().any(|&linear| linear), "{modes:?}");
        assert!(modes[60..64].iter().any(|&linear| linear));
    }

    #[test]
    fn the_wake_feed_waits_for_the_linear_output_to_reach_the_cursor_and_bursts_the_plain_samples_back() {
        let mut feed = WakeFeed::new();
        feed_plain(&mut feed, 0..512);
        assert_eq!(step(&mut feed, None, false), marked(0..512, 0.0));
        feed_plain(&mut feed, 512..1024);
        let behind = marked(256..384, 0.5);
        assert!(step(&mut feed, Some((256, &behind)), true).is_empty());
        let reached = marked(384..640, 0.5);
        assert_eq!(step(&mut feed, Some((384, &reached)), true), marked(512..640, 0.5));
        feed_plain(&mut feed, 1024..1536);
        assert!(step(&mut feed, None, false).is_empty());
        let quiet = (WAKE_HOLD_SAMPLES / 512 + 1) as u64;
        let mut heard = Vec::new();
        for push in 0..quiet {
            feed_plain(&mut feed, 1536 + push * 512..1536 + (push + 1) * 512);
            heard.extend(step(&mut feed, None, false));
        }
        assert_eq!(indices(&heard), (640..640 + heard.len() as u64).collect::<Vec<_>>());
        assert_eq!(640 + heard.len() as u64, 1536 + quiet * 512);
    }

    #[test]
    fn the_wake_feed_fills_a_gap_in_the_linear_output_with_plain_samples() {
        let mut feed = WakeFeed::new();
        feed_plain(&mut feed, 0..512);
        let first = marked(0..384, 0.5);
        let mut heard = step(&mut feed, Some((0, &first)), true);
        feed_plain(&mut feed, 512..1024);
        let after = marked(640..896, 0.5);
        heard.extend(step(&mut feed, Some((640, &after)), true));
        assert_eq!(indices(&heard), (0..896).collect::<Vec<_>>());
        assert!(heard[384..640].iter().all(|sample| sample.fract() == 0.0));
        assert!(heard[640..].iter().all(|sample| sample.fract() == 0.5));
    }

    #[test]
    fn the_wake_feed_gives_up_on_a_linear_output_that_stops_coming() {
        let mut feed = WakeFeed::new();
        let mut heard = Vec::new();
        let first = marked(0..384, 0.5);
        feed_plain(&mut feed, 0..512);
        heard.extend(step(&mut feed, Some((0, &first)), true));
        for push in 1..=WAKE_LAG_LIMIT as u64 / 512 + 1 {
            feed_plain(&mut feed, push * 512..(push + 1) * 512);
            heard.extend(step(&mut feed, None, false));
        }
        let total = (WAKE_LAG_LIMIT as u64 / 512 + 2) * 512;
        assert_eq!(indices(&heard), (0..total).collect::<Vec<_>>());
        feed_plain(&mut feed, total..total + 512);
        assert_eq!(step(&mut feed, None, false), marked(total..total + 512, 0.0));
    }

    #[test]
    fn the_wake_feed_stays_plain_while_the_linear_output_lags_by_more_than_the_limit() {
        let mut feed = WakeFeed::new();
        let mut heard = Vec::new();
        let mut linear_end = 0u64;
        let first_given_up = WAKE_LAG_LIMIT as u64 / 512 + 1;
        for push in 0..30u64 {
            feed_plain(&mut feed, push * 512..(push + 1) * 512);
            let end = ((push + 1) * 512).saturating_sub(WAKE_LAG_LIMIT as u64 + 200) / 128 * 128;
            let linear = marked(linear_end..end, 0.5);
            heard.extend(step(&mut feed, Some((linear_end, &linear)), true));
            linear_end = end;
            if push >= first_given_up {
                assert_eq!(heard.len() as u64, (push + 1) * 512, "push {push}");
            }
        }
        assert!(heard.iter().all(|sample| sample.fract() == 0.0));
        assert_eq!(indices(&heard), (0..30 * 512).collect::<Vec<_>>());
    }

    #[test]
    fn the_wake_feed_does_not_flip_while_the_lag_hovers_around_the_limit() {
        let mut feed = WakeFeed::new();
        let mut heard = Vec::new();
        let mut linear_end = 0u64;
        let mut modes = Vec::new();
        for push in 0..120u64 {
            feed_plain(&mut feed, push * 512..(push + 1) * 512);
            let lag = if push < 14 { 600 + 100 * push } else if push % 2 == 0 { WAKE_LAG_LIMIT as u64 - 100 } else { WAKE_LAG_LIMIT as u64 + 100 };
            let end = (((push + 1) * 512).saturating_sub(lag) / 128 * 128).max(linear_end);
            let linear = marked(linear_end..end, 0.5);
            let before = heard.len();
            heard.extend(step(&mut feed, Some((linear_end, &linear)), true));
            modes.push(heard[before..].iter().any(|sample| sample.fract() == 0.5));
            linear_end = end;
            if push >= 15 {
                assert_eq!(heard.len() as u64, (push + 1) * 512, "push {push}");
            }
        }
        assert_eq!(feed.lost, 1);
        assert_eq!(indices(&heard), (0..heard.len() as u64).collect::<Vec<_>>());
        let flips = modes.windows(2).filter(|pair| pair[0] != pair[1]).count();
        assert!(flips <= 2, "{flips} {modes:?}");
        assert!(modes[8..14].iter().all(|&linear| linear));
        assert!(!modes[20..].iter().any(|&linear| linear));
    }

    #[test]
    fn the_wake_feed_enters_the_linear_output_again_only_when_the_lag_is_half_the_limit() {
        let mut feed = WakeFeed::new();
        let mut linear_end = 0u64;
        let mut read = |feed: &mut WakeFeed, push: u64, lag: Option<u64>| -> bool {
            feed_plain(feed, push * 512..(push + 1) * 512);
            let new_end = match lag {
                Some(lag) => ((push + 1) * 512).saturating_sub(lag) / 128 * 128,
                None => linear_end,
            }
            .max(linear_end);
            let samples = marked(linear_end..new_end, 0.5);
            let heard = step(feed, Some((linear_end, &samples)), true);
            linear_end = new_end;
            heard.iter().any(|sample| sample.fract() == 0.5)
        };
        assert!(read(&mut feed, 0, Some(300)));
        assert!(read(&mut feed, 1, Some(300)));
        for push in 2..7 {
            read(&mut feed, push, None);
        }
        for push in 7..12 {
            assert!(!read(&mut feed, push, Some(WAKE_LAG_LIMIT as u64 - 100)), "push {push}");
        }
        assert!((12..18).any(|push| read(&mut feed, push, Some(WAKE_LAG_ENTER as u64 - 200))));
    }

    #[test]
    fn the_wake_feed_entry_lag_is_the_realign_threshold_of_the_wake_only_canceller() {
        assert_eq!(WAKE_LAG_ENTER, echo::LINEAR_QUEUE_LIMIT);
    }

    #[test]
    fn the_wake_feed_forgets_the_deaf_time_when_the_loopback_is_gone() {
        let mut feed = WakeFeed::new();
        let mut linear_end = 0u64;
        for push in 0..64u64 {
            feed_plain(&mut feed, push * 512..(push + 1) * 512);
            let end = ((push + 1) * 512).saturating_sub(WAKE_LAG_LIMIT as u64 + 300) / 128 * 128;
            let linear = marked(linear_end..end, 0.5);
            step(&mut feed, Some((linear_end, &linear)), true);
            linear_end = end;
        }
        assert!(feed.deaf > 0);
        feed.forget();
        assert_eq!((feed.deaf, feed.lost, feed.since_report), (0, 0, 0));
        assert_eq!(feed.take_report(), None);
    }

    #[test]
    fn the_wake_feed_counts_the_time_it_hears_the_plain_microphone_while_the_reference_plays() {
        let mut feed = WakeFeed::new();
        let mut linear_end = 0u64;
        let mut reports = Vec::new();
        for push in 0..(2 * WAKE_REPORT_SAMPLES / 512) as u64 {
            feed_plain(&mut feed, push * 512..(push + 1) * 512);
            let end = ((push + 1) * 512).saturating_sub(WAKE_LAG_LIMIT as u64 + 300) / 128 * 128;
            let linear = marked(linear_end..end, 0.5);
            step(&mut feed, Some((linear_end, &linear)), true);
            linear_end = end;
            reports.extend(feed.take_report());
        }
        assert_eq!(reports.len(), 2);
        assert!(reports.iter().all(|&(deaf, _)| deaf > WAKE_REPORT_SAMPLES - 4096));
        assert_eq!(reports.iter().map(|&(_, lost)| lost).collect::<Vec<_>>(), [1, 0]);
        let mut quiet = WakeFeed::new();
        for push in 0..(WAKE_REPORT_SAMPLES / 512 + 1) as u64 {
            feed_plain(&mut quiet, push * 512..(push + 1) * 512);
            step(&mut quiet, None, false);
        }
        assert_eq!(quiet.take_report(), None);
    }

    #[test]
    fn the_join_replaces_a_step_between_the_sources_with_a_raised_cosine_of_one_block() {
        for (first, second) in [(0.0f32, 1000.0f32), (1000.0, 0.0)] {
            let mut join = Join::new();
            let mut output: Vec<f32> = (0..300).map(|_| join.blend((first, first != 0.0))).collect();
            output.extend((0..300).map(|_| join.blend((second, second != 0.0))));
            assert!(output[..300].iter().all(|&sample| sample == first));
            assert!(output[300 + WAKE_FADE_SAMPLES..].iter().all(|&sample| sample == second));
            let largest = output.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0f32, f32::max);
            assert!(largest < 20.0, "{largest}");
            assert!((output[300] - first).abs() < 1.0);
        }
    }

    #[test]
    fn the_join_leaves_a_source_that_does_not_change_alone() {
        let mut join = Join::new();
        let output: Vec<f32> = (0..500).map(|index| join.blend((index as f32, false))).collect();
        assert_eq!(output, (0..500).map(|index| index as f32).collect::<Vec<_>>());
    }

    struct Scene {
        reference: Vec<Vec<u8>>,
        microphone: Vec<Vec<u8>>,
    }

    struct Noise(u64);

    impl Noise {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
        }
    }

    const PERIOD_FRAMES: usize = CHUNK_SAMPLES;
    const REFERENCE_PERIOD_FRAMES: usize = PERIOD_FRAMES * echo::DECIMATION;
    const ECHO_DELAY: usize = 800;

    fn scene(periods: usize, playing: std::ops::Range<usize>) -> Scene {
        scene_when(periods, |period| playing.contains(&period))
    }

    fn scene_when(periods: usize, playing: impl Fn(usize) -> bool) -> Scene {
        let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
        let mut probe = ReferenceConditioner::new(high_pass(), 0);
        let mut decimated: Vec<f32> = Vec::new();
        let (mut reference, mut microphone) = (Vec::new(), Vec::new());
        for period in 0..periods {
            let amplitude = if playing(period) { 0.2 * 32767.0 } else { 0.0 };
            let bytes: Vec<u8> = (0..REFERENCE_PERIOD_FRAMES)
                .flat_map(|_| {
                    let value = (noise.next() * amplitude) as i16;
                    [value.to_le_bytes(), value.to_le_bytes()].concat()
                })
                .collect();
            decimated.extend(probe.push(&bytes));
            reference.push(bytes);
            let frames: Vec<(i16, i16)> = (0..PERIOD_FRAMES)
                .map(|offset| {
                    let time = period * PERIOD_FRAMES + offset;
                    let echo = time.checked_sub(ECHO_DELAY).map_or(0.0, |earlier| f64::from(decimated[earlier]) * 0.1 * FULL_SCALE);
                    ((echo + noise.next() * 20.0) as i16, 0)
                })
                .collect();
            microphone.push(capture(&frames));
        }
        Scene { reference, microphone }
    }

    fn run(conditioner: &mut Conditioner, scene: &Scene, loopback: &SharedLoopback, gain: i32) -> Vec<Vec<Chunk>> {
        let mut reference = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
        scene
            .reference
            .iter()
            .zip(&scene.microphone)
            .map(|(reference_bytes, microphone_bytes)| {
                echo::deliver(&mut reference, reference_bytes, loopback);
                conditioner.push(microphone_bytes, gain)
            })
            .collect()
    }

    fn wake_bytes(pushes: &[Vec<Chunk>]) -> Vec<u8> {
        pushes.iter().flatten().flat_map(|chunk| chunk.wake.0.iter().copied()).collect()
    }

    fn stream_bytes(pushes: &[Vec<Chunk>]) -> Vec<u8> {
        pushes.iter().flatten().flat_map(|chunk| chunk.stream.iter().copied()).collect()
    }

    fn rms(bytes: &[u8]) -> f64 {
        let samples = mono(bytes);
        (samples.iter().map(|&sample| f64::from(sample).powi(2)).sum::<f64>() / samples.len() as f64).sqrt()
    }

    fn linear_wake(loopback: &SharedLoopback) -> Conditioner {
        Conditioner::wired(Wiring::Wake { stream: None }, Some((loopback.clone(), Vec::new())))
    }

    const PLAYING: std::ops::Range<usize> = 100..520;
    const PERIODS: usize = 620;

    #[test]
    fn with_echo_cancellation_off_the_stream_is_byte_for_byte_the_plain_stream() {
        let scene = scene(PERIODS, PLAYING);
        for gain in [0, 12, 30] {
            let loopback = SharedLoopback::default();
            let linear = run(&mut linear_wake(&loopback), &scene, &loopback, gain);
            let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), gain);
            let per_push = |pushes: &[Vec<Chunk>]| -> Vec<Vec<Vec<u8>>> {
                pushes.iter().map(|chunks| chunks.iter().map(|chunk| chunk.stream.clone()).filter(|stream| !stream.is_empty()).collect()).collect()
            };
            assert!(!stream_bytes(&plain).is_empty());
            assert_eq!(per_push(&linear), per_push(&plain));
            assert_ne!(wake_bytes(&linear), wake_bytes(&plain));
        }
    }

    #[test]
    fn with_echo_cancellation_on_the_stream_stays_the_suppressed_output() {
        let scene = scene(PERIODS, PLAYING);
        let (shared, separate) = (SharedLoopback::default(), SharedLoopback::default());
        let before = run(&mut Conditioner::with_echo(EchoPath::new(Preset::Balanced, shared.clone(), Vec::new())), &scene, &shared, 12);
        let after = run(&mut Conditioner::with_linear_wake(EchoPath::new(Preset::Balanced, separate.clone(), Vec::new())), &scene, &separate, 12);
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        assert_eq!(stream_bytes(&after), stream_bytes(&before));
        assert_ne!(stream_bytes(&before), stream_bytes(&plain));
        assert_ne!(wake_bytes(&after), wake_bytes(&before));
    }

    #[test]
    fn the_wake_path_equals_the_plain_path_while_the_reference_is_silent() {
        let scene = scene(PERIODS, 0..0);
        let loopback = SharedLoopback::default();
        let linear = run(&mut linear_wake(&loopback), &scene, &loopback, 12);
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        assert_eq!(wake_bytes(&linear), wake_bytes(&plain));
        assert_eq!(linear.iter().flatten().filter(|chunk| !chunk.wake.0.is_empty()).count(), plain.iter().flatten().count());
    }

    #[test]
    fn the_wake_path_follows_the_linear_output_while_the_reference_plays() {
        let scene = scene(PERIODS, PLAYING);
        let loopback = SharedLoopback::default();
        let heard = run(&mut linear_wake(&loopback), &scene, &loopback, 12);
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        let tail = |pushes: &[Vec<Chunk>]| wake_bytes(&pushes[PLAYING.end - 100..PLAYING.end]);
        let (cancelled, raw) = (rms(&tail(&heard)), rms(&tail(&plain)));
        assert!(cancelled < raw / 4.0, "{cancelled} {raw}");
        assert_eq!(wake_bytes(&heard[..PLAYING.start - 5]), wake_bytes(&plain[..PLAYING.start - 5]));
    }

    #[test]
    fn the_wake_path_is_the_linear_output_sample_for_sample_in_steady_playback() {
        let scene = scene(PERIODS, PLAYING);
        let loopback = SharedLoopback::default();
        let heard = mono(&wake_bytes(&run(&mut linear_wake(&loopback), &scene, &loopback, 12)));
        let reference_loopback = SharedLoopback::default();
        let mut path = EchoPath::linear_only(reference_loopback.clone(), Vec::new());
        path.record_linear();
        let mut reference = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
        let mut input = high_pass();
        let mut settle = SETTLE_SAMPLES;
        let frame_bytes = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let mut linear = Vec::new();
        for (reference_bytes, microphone_bytes) in scene.reference.iter().zip(&scene.microphone) {
            echo::deliver(&mut reference, reference_bytes, &reference_loopback);
            let mut normalised = Vec::new();
            for frame in microphone_bytes.chunks_exact(frame_bytes) {
                let mean = MICROPHONE_CHANNELS.iter().map(|&channel| sample(frame, channel)).sum::<f64>() / 2.0 * CAPTURE_TO_OUTPUT;
                let filtered = input.run(mean);
                if settle > 0 {
                    settle -= 1;
                } else {
                    normalised.push(filtered as f32 / FULL_SCALE as f32);
                }
            }
            path.push(&normalised);
            let samples = path.take_linear();
            let end = path.linear_end() as usize;
            if linear.len() < end {
                linear.resize(end, f32::NAN);
            }
            linear[end - samples.len()..end].copy_from_slice(&samples);
        }
        let mut expected = Conditioner::new();
        let mut sections = output_high_pass();
        for value in &linear {
            let filtered = filter(&mut sections, if value.is_nan() { 0.0 } else { value * FULL_SCALE as f32 });
            expected.wake.emit(filtered, factor(WAKE_GAIN_DB));
        }
        let rendered = mono(&expected.wake.pending);
        let window = (PLAYING.end - 200) * CHUNK_SAMPLES..(PLAYING.end - 100) * CHUNK_SAMPLES;
        let largest = window.clone().map(|index| (i32::from(heard[index]) - i32::from(rendered[index])).abs()).max().unwrap();
        assert!(largest <= 2, "{largest}");
        assert!(window.map(|index| i32::from(heard[index]).abs()).max().unwrap() > 50);
    }

    #[test]
    fn a_loopback_that_ends_returns_the_wake_path_to_the_plain_microphone() {
        let scene = scene(PERIODS, PLAYING);
        let loopback = SharedLoopback::default();
        let mut conditioner = linear_wake(&loopback);
        let ending = PLAYING.start + 300;
        let pushes = run_ending(&mut conditioner, &loopback, &scene, ending);
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        let (heard, expected) = (mono(&wake_bytes(&pushes)), mono(&wake_bytes(&plain)));
        assert_eq!(heard.len(), expected.len());
        let settled = (ending + 3) * CHUNK_SAMPLES;
        assert_eq!(heard[settled..], expected[settled..]);
        assert_eq!(stream_bytes(&pushes), stream_bytes(&plain));
        assert!(conditioner.echo.is_none());
        assert!(conditioner.wants_reference());
    }

    fn drive(scene: &Scene, mut step: impl FnMut(usize, &mut ReferenceConditioner, &[u8], &[u8]) -> Vec<Chunk>) -> Vec<Vec<Chunk>> {
        let mut reference = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
        scene.reference.iter().zip(&scene.microphone).enumerate().map(|(period, (reference_bytes, microphone_bytes))| step(period, &mut reference, reference_bytes, microphone_bytes)).collect()
    }

    fn wake_samples_until(pushes: &[Vec<Chunk>], count: usize) -> usize {
        pushes[..count].iter().flatten().map(|chunk| chunk.wake.0.len() / 2).sum()
    }

    fn lag_after_each_push(heard: &[Vec<Chunk>], plain: &[Vec<Chunk>]) -> Vec<usize> {
        (1..=heard.len()).map(|count| wake_samples_until(plain, count).saturating_sub(wake_samples_until(heard, count))).collect()
    }

    fn run_ending(conditioner: &mut Conditioner, loopback: &SharedLoopback, scene: &Scene, ending: usize) -> Vec<Vec<Chunk>> {
        drive(scene, |period, reference, reference_bytes, microphone_bytes| {
            if period == ending {
                echo::read_reference(std::io::Cursor::new(Vec::new()), ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES), loopback);
            } else if period < ending {
                echo::deliver(reference, reference_bytes, loopback);
            }
            conditioner.push(microphone_bytes, 12)
        })
    }

    #[test]
    fn the_wake_path_lags_by_22_ms_when_the_streams_start_together_and_by_48_ms_when_the_reference_period_arrives_after_the_microphone_read() {
        let scene = scene(PERIODS, PLAYING);
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        let steady = |lag: &[usize]| lag[PLAYING.start + 100..PLAYING.end - 20].to_vec();
        let tie_loopback = SharedLoopback::default();
        let tie = run(&mut linear_wake(&tie_loopback), &scene, &tie_loopback, 12);
        assert_eq!(steady(&lag_after_each_push(&tie, &plain)), vec![22 * 16; steady(&lag_after_each_push(&tie, &plain)).len()]);
        let loopback = SharedLoopback::default();
        let mut conditioner = linear_wake(&loopback);
        let live = drive(&scene, |_, reference, reference_bytes, microphone_bytes| {
            let chunks = conditioner.push(microphone_bytes, 12);
            echo::deliver(reference, reference_bytes, &loopback);
            chunks
        });
        let lag = steady(&lag_after_each_push(&live, &plain));
        assert_eq!(lag, vec![48 * 16; lag.len()]);
        let tail = |pushes: &[Vec<Chunk>]| wake_bytes(&pushes[PLAYING.end - 100..PLAYING.end]);
        assert!(rms(&tail(&live)) < rms(&tail(&plain)) / 4.0);
        assert_eq!(wake_samples_until(&live, live.len()), wake_samples_until(&plain, plain.len()));
        assert_eq!(stream_bytes(&live), stream_bytes(&plain));
    }

    #[test]
    fn a_reference_stalled_for_160_ms_makes_the_wake_path_give_up_and_come_back() {
        let scene = scene(PERIODS, PLAYING);
        let loopback = SharedLoopback::default();
        let mut conditioner = linear_wake(&loopback);
        let held = 300..305;
        let mut pending: Vec<Vec<u8>> = Vec::new();
        let jittered = drive(&scene, |period, reference, reference_bytes, microphone_bytes| {
            pending.push(reference_bytes.to_vec());
            if !held.contains(&period) {
                for bytes in pending.drain(..) {
                    echo::deliver(reference, &bytes, &loopback);
                }
            }
            conditioner.push(microphone_bytes, 12)
        });
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        let lag = lag_after_each_push(&jittered, &plain);
        let limit = WAKE_LAG_LIMIT + 2 * CHUNK_SAMPLES;
        assert!(lag.iter().all(|&behind| behind <= limit), "{:?}", lag.iter().max());
        assert!(lag[held.start..held.end + 3].iter().any(|&behind| behind > CHUNK_SAMPLES));
        assert_eq!(wake_samples_until(&jittered, jittered.len()), wake_samples_until(&plain, plain.len()));
        let tail = |pushes: &[Vec<Chunk>]| wake_bytes(&pushes[PLAYING.end - 100..PLAYING.end]);
        assert!(rms(&tail(&jittered)) < rms(&tail(&plain)) / 4.0);
        assert_eq!(wake_bytes(&jittered[PERIODS - 20..]), wake_bytes(&plain[PERIODS - 20..]));
        assert_eq!(stream_bytes(&jittered), stream_bytes(&plain));
    }

    #[test]
    fn an_overrun_in_the_middle_of_playback_loses_and_repeats_no_wake_sample() {
        let overrun_at = PLAYING.start + 250;
        let scene = scene_when(PERIODS, |period| PLAYING.contains(&period) && !(overrun_at + 5..overrun_at + 25).contains(&period));
        let loopback = SharedLoopback::default();
        let flag = Arc::new(AtomicBool::new(false));
        let mut conditioner = Conditioner::with_linear_wake(EchoPath::linear_only(loopback.clone(), vec![flag.clone()]));
        let overran = drive(&scene, |period, reference, reference_bytes, microphone_bytes| {
            echo::deliver(reference, reference_bytes, &loopback);
            if period == overrun_at {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            conditioner.push(microphone_bytes, 12)
        });
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        assert_eq!(conditioner.echo.as_ref().unwrap().resyncs(), 1);
        let late = |pushes: &[Vec<Chunk>]| wake_bytes(&pushes[PLAYING.end - 30..PLAYING.end]);
        assert!(rms(&late(&overran)) < rms(&late(&plain)) / 4.0);
        assert_eq!(wake_samples_until(&overran, overran.len()), wake_samples_until(&plain, plain.len()));
        assert!(lag_after_each_push(&overran, &plain).iter().all(|&behind| behind <= WAKE_LAG_LIMIT + 2 * CHUNK_SAMPLES));
        assert_eq!(wake_bytes(&overran[PERIODS - 20..]), wake_bytes(&plain[PERIODS - 20..]));
        assert_eq!(stream_bytes(&overran), stream_bytes(&plain));
        assert!(!flag.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn a_loopback_that_ends_leaves_a_listener_with_a_preset_the_same_stream_as_without_one() {
        let scene = scene(PERIODS, PLAYING);
        let ending = PLAYING.start + 300;
        let (alone, listened) = (SharedLoopback::default(), SharedLoopback::default());
        let before = run_ending(&mut Conditioner::with_echo(EchoPath::new(Preset::Balanced, alone.clone(), Vec::new())), &alone, &scene, ending);
        let mut conditioner = Conditioner::with_linear_wake(EchoPath::new(Preset::Balanced, listened.clone(), Vec::new()));
        let after = run_ending(&mut conditioner, &listened, &scene, ending);
        assert_eq!(stream_bytes(&after), stream_bytes(&before));
        assert!(conditioner.echo.is_none());
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        let settled = (ending + 3) * CHUNK_SAMPLES * 2;
        assert_eq!(wake_bytes(&after)[settled..], wake_bytes(&plain)[settled..]);
        assert!(!conditioner.wants_reference());
    }

    #[test]
    fn a_wake_conditioner_without_a_loopback_hears_the_plain_microphone_and_takes_one_when_it_attaches() {
        let scene = scene(PERIODS, PLAYING);
        let loopback = SharedLoopback::default();
        let mut conditioner = Conditioner::wired(Wiring::Wake { stream: None }, None);
        assert!(conditioner.wants_reference());
        let attach = PLAYING.start - 40;
        let attached = drive(&scene, |period, reference, reference_bytes, microphone_bytes| {
            if period == attach {
                conditioner.attach(loopback.clone(), Vec::new());
            }
            if period >= attach {
                echo::deliver(reference, reference_bytes, &loopback);
            }
            conditioner.push(microphone_bytes, 12)
        });
        assert!(!conditioner.wants_reference());
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        assert_eq!(wake_bytes(&attached[..attach]), wake_bytes(&plain[..attach]));
        assert_eq!(wake_samples_until(&attached, attached.len()), wake_samples_until(&plain, plain.len()));
        assert!(lag_after_each_push(&attached, &plain).iter().all(|&behind| behind <= WAKE_LAG_LIMIT + 2 * CHUNK_SAMPLES));
        let tail = |pushes: &[Vec<Chunk>]| wake_bytes(&pushes[PLAYING.end - 100..PLAYING.end]);
        assert!(rms(&tail(&attached)) < rms(&tail(&plain)) / 4.0);
        assert_eq!(wake_bytes(&attached[PERIODS - 20..]), wake_bytes(&plain[PERIODS - 20..]));
        assert_eq!(stream_bytes(&attached), stream_bytes(&plain));
    }

    #[test]
    fn a_loopback_that_ended_is_replaced_by_a_fresh_canceller_that_hears_the_playback_again() {
        let scene = scene(PERIODS, PLAYING);
        let first = SharedLoopback::default();
        let second = SharedLoopback::default();
        let mut conditioner = linear_wake(&first);
        let ending = PLAYING.start - 60;
        let attach = PLAYING.start - 30;
        let pushes = drive(&scene, |period, reference, reference_bytes, microphone_bytes| {
            if period == ending {
                echo::read_reference(std::io::Cursor::new(Vec::new()), ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES), &first);
            } else if period < ending {
                echo::deliver(reference, reference_bytes, &first);
            }
            let chunks = conditioner.push(microphone_bytes, 12);
            if period == attach {
                assert!(conditioner.wants_reference());
                conditioner.attach(second.clone(), Vec::new());
            }
            if period > attach {
                echo::deliver(reference, reference_bytes, &second);
            }
            chunks
        });
        let plain = run(&mut Conditioner::new(), &scene, &SharedLoopback::default(), 12);
        assert_eq!(wake_samples_until(&pushes, pushes.len()), wake_samples_until(&plain, plain.len()));
        assert!(lag_after_each_push(&pushes, &plain).iter().all(|&behind| behind <= WAKE_LAG_LIMIT + 2 * CHUNK_SAMPLES));
        let tail = |pushes: &[Vec<Chunk>]| wake_bytes(&pushes[PLAYING.end - 100..PLAYING.end]);
        assert!(rms(&tail(&pushes)) < rms(&tail(&plain)) / 4.0);
        assert_eq!(wake_bytes(&pushes[PERIODS - 20..]), wake_bytes(&plain[PERIODS - 20..]));
    }

    #[test]
    fn the_stream_chunks_of_a_read_are_cut_before_the_canceller_runs() {
        let scene = scene(PERIODS, PLAYING);
        let loopback = SharedLoopback::default();
        let mut conditioner = linear_wake(&loopback);
        let mut plain = Conditioner::new();
        let (mut wake_in_begin, mut wake_in_complete) = (0, 0);
        let mut reference = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
        for (period, (reference_bytes, microphone_bytes)) in scene.reference.iter().zip(&scene.microphone).enumerate() {
            echo::deliver(&mut reference, reference_bytes, &loopback);
            let expected = plain.push(microphone_bytes, 12);
            let first = conditioner.begin(microphone_bytes, 12, 0);
            assert_eq!(first.len(), expected.len(), "period {period}");
            for (chunk, plain) in first.iter().zip(&expected) {
                assert_eq!(chunk.stream, plain.stream, "period {period}");
                let shift = plain.captured.saturating_duration_since(chunk.captured);
                assert!(shift < Duration::from_millis(10), "period {period}: {shift:?}");
            }
            let rest = conditioner.complete();
            assert!(rest.iter().all(|chunk| chunk.stream.is_empty()), "period {period}");
            if PLAYING.start + 100 < period && period < PLAYING.end - 20 {
                wake_in_begin += first.iter().filter(|chunk| !chunk.wake.0.is_empty()).count();
                wake_in_complete += rest.iter().filter(|chunk| !chunk.wake.0.is_empty()).count();
            }
        }
        assert_eq!(wake_in_begin, 0);
        assert!(wake_in_complete > PLAYING.len() / 2);
    }

    #[test]
    fn the_wiring_follows_the_setting_the_listener_the_test_input_and_the_loopback() {
        let balanced = Some(Preset::Balanced);
        for listening in [false, true] {
            for loopback in [false, true] {
                assert_eq!(wiring(true, balanced, listening, loopback), Wiring::Plain);
                assert_eq!(wiring(true, None, listening, loopback), Wiring::Plain);
                assert!(!reference_wanted(true, balanced, listening));
            }
        }
        for loopback in [false, true] {
            assert_eq!(wiring(false, None, false, loopback), Wiring::Plain);
            assert_eq!(wiring(false, None, true, loopback), Wiring::Wake { stream: None });
            assert_eq!(wiring(false, balanced, true, loopback), Wiring::Wake { stream: balanced });
        }
        assert_eq!(wiring(false, balanced, false, true), Wiring::Stream(Preset::Balanced));
        assert_eq!(wiring(false, balanced, false, false), Wiring::Plain);
        assert!(!reference_wanted(false, None, false));
        assert!(reference_wanted(false, None, true));
        assert!(reference_wanted(false, balanced, false));
    }

    #[test]
    fn each_wiring_builds_the_conditioner_that_cancels_the_stream_only_when_the_setting_is_on() {
        let shape = |conditioner: &Conditioner| (conditioner.cancelled_stream(), conditioner.wake_feed.is_some(), conditioner.echo.is_some(), conditioner.reattachable);
        let reference = || Some((SharedLoopback::default(), Vec::new()));
        let balanced = Some(Preset::Balanced);
        assert_eq!(shape(&Conditioner::wired(Wiring::Plain, reference())), (false, false, false, false));
        assert_eq!(shape(&Conditioner::wired(Wiring::Stream(Preset::Balanced), reference())), (true, false, true, false));
        assert_eq!(shape(&Conditioner::wired(Wiring::Wake { stream: None }, reference())), (false, true, true, true));
        assert_eq!(shape(&Conditioner::wired(Wiring::Wake { stream: balanced }, reference())), (true, true, true, false));
        assert_eq!(shape(&Conditioner::wired(Wiring::Wake { stream: None }, None)), (false, true, false, true));
        assert_eq!(shape(&Conditioner::wired(Wiring::Wake { stream: balanced }, None)), (false, true, false, false));
        assert_eq!(shape(&Conditioner::wired(Wiring::Stream(Preset::Balanced), None)), (false, false, false, false));
        assert!(Conditioner::wired(Wiring::Wake { stream: None }, None).wants_reference());
        assert!(!Conditioner::wired(Wiring::Wake { stream: None }, reference()).wants_reference());
        assert!(!Conditioner::wired(Wiring::Wake { stream: balanced }, None).wants_reference());
    }

    fn speech_like(seconds: usize) -> Vec<(i16, i16)> {
        let mut state = 99u32;
        (0..SAMPLE_RATE as usize * seconds)
            .map(|index| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let floor = f64::from((state >> 16) as u16 as i16) / 128.0;
                let burst = if (seconds - 2..seconds - 1).contains(&(index / SAMPLE_RATE as usize)) { 3000.0 * (index as f64 * 0.21).sin() } else { 0.0 };
                ((floor + burst) as i16, 0)
            })
            .collect()
    }

    fn suppressed(on: bool) -> (Conditioner, Suppression) {
        let flag = Suppression::new(AtomicBool::new(on));
        (Conditioner::new().suppressing(Some(flag.clone())), flag)
    }

    fn per_chunk(chunks: &[Chunk], pick: impl Fn(&Chunk) -> &[u8]) -> Vec<Vec<u8>> {
        chunks.iter().map(|chunk| pick(chunk).to_vec()).filter(|bytes| !bytes.is_empty()).collect()
    }

    #[test]
    fn the_noise_suppressor_leaves_the_stream_to_home_assistant_unchanged() {
        let data = capture(&speech_like(4));
        for gain in [0, 12, 30] {
            let plain = Conditioner::new().push(&data, gain);
            let (mut conditioner, _) = suppressed(true);
            let heard = conditioner.push(&data, gain);
            assert!(!per_chunk(&plain, |chunk| &chunk.stream).is_empty());
            assert_eq!(per_chunk(&heard, |chunk| &chunk.stream), per_chunk(&plain, |chunk| &chunk.stream));
            assert_ne!(per_chunk(&heard, |chunk| &chunk.wake.0), per_chunk(&plain, |chunk| &chunk.wake.0));
        }
    }

    #[test]
    fn the_stream_stays_unchanged_with_the_linear_wake_path_too() {
        let scene = scene(PERIODS, PLAYING);
        let (plain_loopback, suppressed_loopback) = (SharedLoopback::default(), SharedLoopback::default());
        let plain = run(&mut linear_wake(&plain_loopback), &scene, &plain_loopback, 12);
        let flag = Suppression::new(AtomicBool::new(true));
        let with = run(&mut linear_wake(&suppressed_loopback).suppressing(Some(flag)), &scene, &suppressed_loopback, 12);
        assert!(!stream_bytes(&plain).is_empty());
        assert_eq!(stream_bytes(&with), stream_bytes(&plain));
        assert_ne!(wake_bytes(&with), wake_bytes(&plain));
    }

    #[test]
    fn with_the_flag_off_the_wake_path_is_byte_for_byte_the_plain_one() {
        let data = capture(&speech_like(4));
        let plain = Conditioner::new().push(&data, 12);
        let (mut conditioner, _) = suppressed(false);
        assert_eq!(conditioner.push(&data, 12), plain);
        let scene = scene(PERIODS, PLAYING);
        let (first, second) = (SharedLoopback::default(), SharedLoopback::default());
        let linear = run(&mut linear_wake(&first), &scene, &first, 12);
        let flag = Suppression::new(AtomicBool::new(false));
        let bypassed = run(&mut linear_wake(&second).suppressing(Some(flag)), &scene, &second, 12);
        assert_eq!(bypassed, linear);
    }

    #[test]
    fn the_noise_suppressor_keeps_its_state_between_reads() {
        let data = capture(&speech_like(4));
        let (mut whole, _) = suppressed(true);
        let expected = vec![whole.push(&data, 12)];
        assert!(!wake_bytes(&expected).is_empty());
        for piece_size in [1000, 4099, 65_536] {
            let (mut split, _) = suppressed(true);
            let parts: Vec<Vec<Chunk>> = data.chunks(piece_size).map(|piece| split.push(piece, 12)).collect();
            assert!(wake_bytes(&parts) == wake_bytes(&expected), "wake {piece_size}");
            assert!(stream_bytes(&parts) == stream_bytes(&expected), "stream {piece_size}");
        }
    }

    #[test]
    fn switching_the_flag_restarts_the_suppressor() {
        let data = capture(&speech_like(8));
        let second = SAMPLE_RATE as usize * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let (mut toggled, flag) = suppressed(true);
        toggled.push(&data[..3 * second], 12);
        flag.store(false, Ordering::SeqCst);
        toggled.push(&data[3 * second..5 * second], 12);
        flag.store(true, Ordering::SeqCst);
        let after = toggled.push(&data[5 * second..], 12);
        let (mut late, late_flag) = suppressed(false);
        late.push(&data[..5 * second], 12);
        late_flag.store(true, Ordering::SeqCst);
        let expected = wake_bytes(&[late.push(&data[5 * second..], 12)]);
        assert!(!expected.is_empty());
        assert!(wake_bytes(&[after]) == expected);
    }

    #[test]
    fn the_noise_suppressor_survives_silence_and_full_scale() {
        let mut frames = vec![(0i16, 0i16); SAMPLE_RATE as usize];
        frames.extend((0..SAMPLE_RATE as usize).map(|index| (if index % 2 == 0 { i16::MAX } else { i16::MIN }, 0)));
        frames.extend((0..SAMPLE_RATE as usize).map(|index| (if (index / 40) % 2 == 0 { i16::MAX } else { i16::MIN }, 0)));
        frames.extend(vec![(0i16, 0i16); SAMPLE_RATE as usize]);
        let (mut conditioner, _) = suppressed(true);
        let chunks = conditioner.push(&capture(&frames), 30);
        let wake = mono(&wake_bytes(&[chunks]));
        assert!(wake.len() > SAMPLE_RATE as usize * 3);
        assert!(wake[..SAMPLE_RATE as usize / 2].iter().all(|&sample| sample == 0));
    }

    #[test]
    fn the_wake_samples_leave_in_the_read_that_brings_them_plus_the_filter_delay_only() {
        let data = capture(&speech_like(4));
        let read = CHUNK_SAMPLES * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let lags = |conditioner: &mut Conditioner, switch_on: Option<(&Suppression, usize)>| {
            let mut delivered = 0;
            let mut lags = Vec::new();
            for (index, piece) in data.chunks(read).enumerate() {
                if let Some((flag, _)) = switch_on.filter(|&(_, at)| at == index) {
                    flag.store(true, Ordering::SeqCst);
                }
                delivered += conditioner.push(piece, 12).iter().map(|chunk| chunk.wake.0.len() / 2).sum::<usize>();
                lags.push(((index + 1) * CHUNK_SAMPLES).saturating_sub(SETTLE_SAMPLES).saturating_sub(delivered));
            }
            lags
        };
        let plain = lags(&mut Conditioner::new(), None);
        let (mut started, _) = suppressed(true);
        let from_the_start = lags(&mut started, None);
        let (mut late, flag) = suppressed(false);
        let switched = lags(&mut late, Some((&flag, 20)));
        assert!(plain.iter().all(|&lag| lag == 0), "{plain:?}");
        assert!(from_the_start[8..].iter().all(|&lag| lag == 224), "{from_the_start:?}");
        assert!(switched[..20].iter().all(|&lag| lag == 0) && switched[20..].iter().all(|&lag| lag == HOP), "{switched:?}");
    }

    #[test]
    fn switching_the_flag_never_steps_the_wake_signal() {
        let tone: Vec<(i16, i16)> = (0..SAMPLE_RATE as usize * 10)
            .map(|index| (((index as f64 * 2.0 * std::f64::consts::PI * 400.0 / SAMPLE_RATE as f64).sin() * 100.0) as i16, 0))
            .collect();
        let data = capture(&tone);
        let second = SAMPLE_RATE as usize * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let steepest = |chunks: Vec<Vec<Chunk>>| {
            let wake = mono(&wake_bytes(&chunks));
            wake[SAMPLE_RATE as usize..].windows(2).map(|pair| (i32::from(pair[1]) - i32::from(pair[0])).abs()).max().unwrap()
        };
        let raw = steepest(vec![Conditioner::new().push(&data, 12)]);
        let (mut toggled, flag) = suppressed(true);
        let mut pushes = vec![toggled.push(&data[..4 * second], 12)];
        flag.store(false, Ordering::SeqCst);
        pushes.push(toggled.push(&data[4 * second..6 * second], 12));
        flag.store(true, Ordering::SeqCst);
        pushes.push(toggled.push(&data[6 * second..], 12));
        let steps = steepest(pushes);
        assert!(raw > 200, "{raw}");
        assert!(steps <= raw + raw / 5, "{steps} {raw}");
    }

    #[test]
    fn the_noise_estimate_follows_the_source_of_the_wake_feed() {
        let scene = scene(PERIODS, PLAYING);
        let loopback = SharedLoopback::default();
        let mut conditioner = linear_wake(&loopback).suppressing(Some(Suppression::new(AtomicBool::new(true))));
        let mut reference = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
        let mut sources = Vec::new();
        for (reference_bytes, microphone_bytes) in scene.reference.iter().zip(&scene.microphone) {
            echo::deliver(&mut reference, reference_bytes, &loopback);
            conditioner.push(microphone_bytes, 12);
            sources.push(conditioner.suppression.as_ref().unwrap().1.source());
        }
        sources.dedup();
        assert_eq!(sources, [0, 1, 0]);
    }

    fn silenced(scene: &Scene, frames: usize) -> Scene {
        let frame_bytes = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let mut left = frames * frame_bytes;
        let microphone = scene
            .microphone
            .iter()
            .map(|period| {
                let mut period = period.clone();
                let zeroed = left.min(period.len());
                period[..zeroed].fill(0);
                left -= zeroed;
                period
            })
            .collect();
        Scene { reference: scene.reference.clone(), microphone }
    }

    fn suppressor_view(scene: &Scene, reference_late_by: Option<usize>) -> (Vec<(bool, f32)>, Vec<usize>) {
        let loopback = SharedLoopback::default();
        let mut conditioner = linear_wake(&loopback).suppressing(Some(Suppression::new(AtomicBool::new(true))));
        let mut reference = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
        let mut view = Vec::new();
        for (period, microphone_bytes) in scene.microphone.iter().enumerate() {
            match reference_late_by {
                None => {
                    echo::deliver(&mut reference, &scene.reference[period], &loopback);
                    conditioner.push(microphone_bytes, 12);
                }
                Some(late) => {
                    conditioner.push(microphone_bytes, 12);
                    if let Some(earlier) = period.checked_sub(late) {
                        echo::deliver(&mut reference, &scene.reference[earlier], &loopback);
                    }
                }
            }
            let suppressor = &conditioner.suppression.as_ref().unwrap().1;
            view.push((suppressor.playing(), suppressor.estimate(0).iter().sum()));
        }
        (view, conditioner.suppression.as_ref().unwrap().1.restores().to_vec())
    }

    const REFERENCE_TIMINGS: [Option<usize>; 5] = [None, Some(0), Some(1), Some(2), Some(3)];
    const SHORT_PLAYING: std::ops::Range<usize> = 40..70;
    const SHORT_PERIODS: usize = 100;

    #[test]
    fn the_suppressor_is_told_while_the_speaker_plays_and_for_half_a_second_after() {
        let scene = scene(PERIODS, PLAYING);
        for late in REFERENCE_TIMINGS {
            let (view, _) = suppressor_view(&scene, late);
            let first = view.iter().position(|&(playing, _)| playing).unwrap();
            assert!(first <= PLAYING.start + 1 + late.map_or(0, |reads| reads + 1), "{late:?} {first}");
            assert!(view[..PLAYING.start].iter().all(|&(playing, _)| !playing));
            assert!(view[first..PLAYING.end + 14].iter().all(|&(playing, _)| playing));
            assert!(view[PLAYING.end + 20 + late.unwrap_or(0)..].iter().all(|&(playing, _)| !playing));
        }
    }

    #[test]
    fn the_plain_estimate_does_not_keep_what_it_learned_in_the_reads_before_the_flag_at_any_phase() {
        let scene = scene(SHORT_PERIODS, SHORT_PLAYING);
        let scenes: Vec<_> = (1..=8).map(|hops| silenced(&scene, SETTLE_SAMPLES + hops * HOP)).collect();
        for late in REFERENCE_TIMINGS {
            let mut phases = std::collections::BTreeSet::new();
            for (hops, scene) in (1..=8).zip(&scenes) {
                let (view, restores) = suppressor_view(scene, late);
                phases.extend(restores);
                let before = view[SHORT_PLAYING.start - 2].1;
                let flagged = view.iter().position(|&(playing, _)| playing).unwrap();
                let worst = view[flagged..SHORT_PLAYING.end + 10].iter().map(|&(_, total)| total).fold(0.0, f32::max);
                assert!(worst < 1.1 * before, "{hops} {late:?} {worst} {before}");
            }
            assert_eq!(phases, (0..8).collect(), "{late:?}");
        }
    }

    #[test]
    #[ignore = "needs WALLVIEW_REPLAY_INPUT and WALLVIEW_REPLAY_OUTPUT"]
    fn writes_the_wake_path_of_a_recording() {
        let (Some(input), Some(output)) = (std::env::var_os("WALLVIEW_REPLAY_INPUT"), std::env::var_os("WALLVIEW_REPLAY_OUTPUT")) else {
            return;
        };
        let suppress = std::env::var_os("WALLVIEW_REPLAY_SUPPRESS").is_some_and(|value| value == "1");
        let recording = std::fs::read(input).unwrap();
        let mut conditioner = Conditioner::new().suppressing(suppress.then(|| Suppression::new(AtomicBool::new(true))));
        let mut wake = vec![0u8; SETTLE_SAMPLES * 2];
        for piece in recording.chunks(CHUNK_SAMPLES * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES) {
            wake.extend(conditioner.push(piece, 0).into_iter().flat_map(|chunk| chunk.wake.0));
        }
        std::fs::write(output, wake).unwrap();
    }
}
