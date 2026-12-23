use std::collections::VecDeque;
use std::io::Read;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use super::aec::{low_pass, Canceller, Preset, BLOCK};
use crate::media::Biquad;

pub const REFERENCE_DEVICE: &str = "hw:CARD=Pro,DEV=0";
pub const REFERENCE_RATE: u32 = 48_000;
pub const REFERENCE_CHANNELS: usize = 2;
pub const PERIOD_MICROSECONDS: &str = "32000";
pub const BUFFER_MICROSECONDS: &str = "256000";
const REFERENCE_SAMPLE_BYTES: usize = 2;
pub const DECIMATION: usize = 3;
pub const DECIMATOR_TAPS: usize = 121;
const DECIMATOR_HZ: f64 = 7600.0;
const DECIMATOR_BETA: f64 = 7.0;
const ALIGNMENT_MARGIN: usize = 256;
const FIFO_LIMIT: usize = 4096;
pub const LINEAR_QUEUE_LIMIT: usize = 1000;
const LINEAR_QUEUE_HOLD: usize = 16_000;
const NOTICE_INTERVAL_SAMPLES: u64 = 60 * 16_000;
const REFERENCE_LIMIT: usize = 2 * (FIFO_LIMIT + ALIGNMENT_MARGIN);
const FULL_SCALE: f64 = 32_768.0;
const REFERENCE_AUDIBLE: f64 = 1e-7;

pub struct Decimator {
    filter: Vec<f64>,
    history: Vec<f64>,
    position: usize,
    phase: usize,
}

impl Decimator {
    pub fn new() -> Self {
        let filter = low_pass(DECIMATOR_TAPS, DECIMATOR_HZ / REFERENCE_RATE as f64, DECIMATOR_BETA);
        Decimator { history: vec![0.0; 2 * filter.len()], filter, position: 0, phase: 0 }
    }

    pub fn push(&mut self, sample: f64) -> Option<f64> {
        let length = self.filter.len();
        self.history[self.position] = sample;
        self.history[self.position + length] = sample;
        self.position += 1;
        if self.position == length {
            self.position = 0;
        }
        self.phase = (self.phase + 1) % DECIMATION;
        if self.phase != 0 {
            return None;
        }
        let window = &self.history[self.position..self.position + length];
        Some(self.filter.iter().zip(window.iter().rev()).map(|(weight, sample)| weight * sample).sum())
    }
}

#[derive(Default)]
pub struct Loopback {
    samples: VecDeque<f32>,
    received: bool,
    overflowed: bool,
    ended: bool,
}

impl Loopback {
    pub fn received(&self) -> bool {
        self.received
    }
}

pub type SharedLoopback = Arc<Mutex<Loopback>>;

pub struct ReferenceConditioner {
    decimator: Decimator,
    high_pass: Biquad,
    settle: usize,
    partial: Vec<u8>,
}

impl ReferenceConditioner {
    pub fn new(high_pass: Biquad, settle: usize) -> Self {
        ReferenceConditioner { decimator: Decimator::new(), high_pass, settle, partial: Vec::new() }
    }

    pub fn push(&mut self, interleaved: &[u8]) -> Vec<f32> {
        let frame_bytes = REFERENCE_CHANNELS * REFERENCE_SAMPLE_BYTES;
        self.partial.extend_from_slice(interleaved);
        let whole = self.partial.len() / frame_bytes * frame_bytes;
        let mut output = Vec::new();
        for frame in self.partial.drain(..whole).collect::<Vec<u8>>().chunks_exact(frame_bytes) {
            let Some(sample) = self.decimator.push(i16::from_le_bytes([frame[0], frame[1]]) as f64) else {
                continue;
            };
            let filtered = self.high_pass.run(sample);
            if self.settle > 0 {
                self.settle -= 1;
                continue;
            }
            output.push((filtered / FULL_SCALE) as f32);
        }
        output
    }
}

pub fn deliver(conditioner: &mut ReferenceConditioner, interleaved: &[u8], loopback: &SharedLoopback) {
    let samples = conditioner.push(interleaved);
    if !samples.is_empty() {
        let mut shared = loopback.lock().unwrap();
        shared.samples.extend(samples);
        shared.received = true;
        if shared.samples.len() > REFERENCE_LIMIT {
            let excess = shared.samples.len() - REFERENCE_LIMIT;
            shared.samples.drain(..excess);
            shared.overflowed = true;
        }
    }
}

pub fn read_reference(mut stdout: impl Read, mut conditioner: ReferenceConditioner, loopback: &SharedLoopback) {
    let mut buffer = vec![0u8; 6144];
    loop {
        match stdout.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(length) => deliver(&mut conditioner, &buffer[..length], loopback),
        }
    }
    loopback.lock().unwrap().ended = true;
}

pub struct Reference {
    pub child: Child,
    pub threads: Vec<JoinHandle<()>>,
}

pub enum Echo {
    Samples(Vec<f32>),
    Ended(Vec<f32>),
}

pub struct EchoPath {
    canceller: Canceller,
    loopback: SharedLoopback,
    overruns: Vec<Arc<AtomicBool>>,
    microphone: VecDeque<f32>,
    synced: bool,
    skip: usize,
    previous: [f32; BLOCK],
    holding: bool,
    drop_next: bool,
    was_locked: bool,
    resyncs: u64,
    last_change: Option<(u64, usize, usize)>,
    linear: Option<Vec<f32>>,
    pushed: u64,
    suppressing: bool,
    audible: bool,
    queue_limit: usize,
    queue_hold: usize,
    over: usize,
    noticed: Option<u64>,
}

impl EchoPath {
    pub fn new(preset: Preset, loopback: SharedLoopback, overruns: Vec<Arc<AtomicBool>>) -> Self {
        EchoPath::with_canceller(Canceller::new(preset), true, loopback, overruns)
    }

    pub fn linear_only(loopback: SharedLoopback, overruns: Vec<Arc<AtomicBool>>) -> Self {
        EchoPath::with_canceller(Canceller::linear_only(), false, loopback, overruns)
    }

    fn with_canceller(canceller: Canceller, suppressing: bool, loopback: SharedLoopback, overruns: Vec<Arc<AtomicBool>>) -> Self {
        EchoPath {
            canceller,
            loopback,
            overruns,
            microphone: VecDeque::new(),
            synced: false,
            skip: 0,
            previous: [0.0; BLOCK],
            holding: false,
            drop_next: false,
            was_locked: false,
            resyncs: 0,
            last_change: None,
            linear: None,
            pushed: 0,
            suppressing,
            audible: false,
            queue_limit: if suppressing { FIFO_LIMIT } else { LINEAR_QUEUE_LIMIT },
            queue_hold: if suppressing { 0 } else { LINEAR_QUEUE_HOLD },
            over: 0,
            noticed: None,
        }
    }

    pub fn suppressing(&self) -> bool {
        self.suppressing
    }

    pub fn take_audible(&mut self) -> bool {
        std::mem::take(&mut self.audible)
    }

    pub fn locked(&self) -> bool {
        self.canceller.locked()
    }

    pub fn linear_end(&self) -> u64 {
        self.pushed - self.microphone.len() as u64
    }

    pub fn resume_at(&mut self, pushed: u64) {
        self.pushed = pushed;
    }

    pub fn record_linear(&mut self) {
        self.linear = Some(Vec::new());
    }

    pub fn take_linear(&mut self) -> Vec<f32> {
        self.linear.as_mut().map(std::mem::take).unwrap_or_default()
    }

    pub fn held_samples(&self) -> usize {
        self.microphone.len() + if self.holding { BLOCK } else { 0 }
    }

    pub fn push(&mut self, samples: &[f32]) -> Echo {
        self.pushed += samples.len() as u64;
        let loopback = self.loopback.clone();
        let mut shared = loopback.lock().unwrap();
        let mut output = Vec::new();
        if shared.ended {
            self.flush(&mut output);
            output.extend_from_slice(samples);
            return Echo::Ended(output);
        }
        let overrun = self.overruns.iter().fold(false, |any, flag| flag.swap(false, Ordering::SeqCst) | any);
        self.over = if self.microphone.len() > self.queue_limit { self.over + samples.len() } else { 0 };
        let overfull = shared.overflowed || shared.samples.len() > FIFO_LIMIT + ALIGNMENT_MARGIN || (self.microphone.len() > self.queue_limit && self.over >= self.queue_hold);
        if self.synced && (overrun || overfull) {
            self.resyncs += 1;
            if self.noticed.is_none_or(|at| self.pushed >= at + NOTICE_INTERVAL_SAMPLES) {
                self.noticed = Some(self.pushed);
                crate::log_notice!("voice: echo canceller streams realigned ({}, {} so far, at most one notice a minute)", if overrun { "overrun" } else { "buffer limit" }, self.resyncs);
            }
            self.flush(&mut output);
            output.extend_from_slice(samples);
            self.align(&mut shared);
            return Echo::Samples(output);
        }
        if !self.synced {
            if !shared.received || samples.is_empty() {
                return Echo::Samples(samples.to_vec());
            }
            self.align(&mut shared);
        }
        self.microphone.extend(samples);
        while self.skip > 0 && !shared.samples.is_empty() {
            shared.samples.pop_front();
            self.skip -= 1;
        }
        while self.skip == 0 && self.microphone.len() >= BLOCK && shared.samples.len() >= BLOCK {
            let mut reference = [0.0f32; BLOCK];
            let mut microphone = [0.0f32; BLOCK];
            for (slot, sample) in reference.iter_mut().zip(shared.samples.drain(..BLOCK)) {
                *slot = sample;
            }
            for (slot, sample) in microphone.iter_mut().zip(self.microphone.drain(..BLOCK)) {
                *slot = sample;
            }
            let block = self.process(&reference, &microphone);
            if self.drop_next {
                self.drop_next = false;
                self.was_locked = false;
            } else {
                output.extend(block);
            }
        }
        Echo::Samples(output)
    }

    fn flush(&mut self, output: &mut Vec<f32>) {
        if self.holding {
            output.extend(self.previous);
            self.holding = false;
            self.drop_next = true;
        }
        output.extend(self.microphone.drain(..));
    }

    fn align(&mut self, shared: &mut Loopback) {
        shared.samples.clear();
        shared.overflowed = false;
        self.skip = ALIGNMENT_MARGIN;
        self.synced = true;
    }

    fn process(&mut self, reference: &[f32], microphone: &[f32]) -> [f32; BLOCK] {
        let energy = reference.iter().map(|&sample| f64::from(sample).powi(2)).sum::<f64>() / BLOCK as f64;
        self.audible |= energy >= REFERENCE_AUDIBLE;
        let cancelled = self.canceller.process(reference, microphone);
        if let Some(linear) = &mut self.linear {
            linear.extend_from_slice(self.canceller.linear());
        }
        let delayed = self.previous;
        self.previous.copy_from_slice(microphone);
        self.holding = true;
        let change = self.canceller.last_change();
        if change != self.last_change {
            if let Some((_, lag, delay)) = change {
                crate::log_info!("voice: echo canceller lag {lag} samples, reference delay {delay} samples");
            }
            self.last_change = change;
        }
        let locked = self.canceller.locked();
        let output = match (self.was_locked, locked) {
            (_, false) => delayed,
            (true, true) => cancelled,
            (false, true) => std::array::from_fn(|index| {
                let fade = (0.5 - 0.5 * (std::f64::consts::PI * (index as f64 + 0.5) / BLOCK as f64).cos()) as f32;
                (1.0 - fade) * delayed[index] + fade * cancelled[index]
            }),
        };
        self.was_locked = locked;
        output
    }
}

#[allow(dead_code)]
impl EchoPath {
    pub fn queued(&self) -> usize {
        self.microphone.len()
    }

    pub fn last_change(&self) -> Option<(u64, usize, usize)> {
        self.last_change
    }

    pub fn resyncs(&self) -> u64 {
        self.resyncs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path() -> (EchoPath, SharedLoopback, Arc<AtomicBool>) {
        let loopback = SharedLoopback::default();
        let overrun = Arc::new(AtomicBool::new(false));
        (EchoPath::new(Preset::Balanced, loopback.clone(), vec![overrun.clone()]), loopback, overrun)
    }

    fn feed(loopback: &SharedLoopback, samples: usize) {
        let mut shared = loopback.lock().unwrap();
        shared.samples.extend(std::iter::repeat_n(0.0, samples));
        shared.received = true;
    }

    fn samples(output: Echo) -> Vec<f32> {
        match output {
            Echo::Samples(samples) => samples,
            Echo::Ended(_) => panic!("ended"),
        }
    }

    #[test]
    fn passes_the_microphone_until_the_reference_arrives() {
        let (mut path, _, _) = path();
        let chunk: Vec<f32> = (0..512).map(|index| index as f32 / 1000.0).collect();
        assert_eq!(samples(path.push(&chunk)), chunk);
    }

    #[test]
    fn cuts_512_sample_chunks_into_128_sample_blocks_after_the_margin() {
        let (mut path, loopback, _) = path();
        feed(&loopback, 10);
        assert_eq!(samples(path.push(&[0.0; 512])).len(), 0);
        feed(&loopback, ALIGNMENT_MARGIN + 300);
        assert_eq!(samples(path.push(&[0.0; 512])).len(), 256);
        feed(&loopback, 212);
        assert_eq!(samples(path.push(&[0.0; 512])).len(), 256);
        feed(&loopback, 2048);
        assert_eq!(samples(path.push(&[0.0; 512])).len(), 1536);
        assert_eq!(path.microphone.len(), 0);
        assert_eq!(loopback.lock().unwrap().samples.len(), 512);
    }

    #[test]
    fn delays_the_microphone_by_one_block_before_the_lock() {
        let (mut path, loopback, _) = path();
        feed(&loopback, 1);
        let chunk: Vec<f32> = (0..512).map(|index| (index as f32 * 0.37).sin() * 0.01).collect();
        assert!(samples(path.push(&chunk)).is_empty());
        feed(&loopback, ALIGNMENT_MARGIN + 512);
        let output = samples(path.push(&chunk));
        assert_eq!(&output[..BLOCK], &[0.0; BLOCK]);
        assert_eq!(&output[BLOCK..], &chunk[..512 - BLOCK]);
    }

    #[test]
    fn an_overrun_or_a_full_buffer_realigns_the_streams() {
        let (mut path, loopback, overrun) = path();
        feed(&loopback, 1);
        path.push(&[0.0; 512]);
        feed(&loopback, ALIGNMENT_MARGIN + 512);
        path.push(&[0.0; 512]);
        overrun.store(true, Ordering::SeqCst);
        feed(&loopback, 512);
        assert_eq!(samples(path.push(&[0.0; 512])).len(), BLOCK + 1024);
        assert_eq!(path.resyncs, 1);
        assert_eq!(path.skip, ALIGNMENT_MARGIN);
        feed(&loopback, FIFO_LIMIT + 2 * ALIGNMENT_MARGIN + 1);
        path.push(&[0.0; 512]);
        assert_eq!(path.resyncs, 2);
        assert!(loopback.lock().unwrap().samples.is_empty());
    }

    #[test]
    fn a_linear_only_path_realigns_after_one_second_above_the_wake_entry_lag_and_a_suppressing_path_at_4096() {
        let run = |linear_only: bool, pushes: usize| {
            let loopback = SharedLoopback::default();
            let mut path = if linear_only { EchoPath::linear_only(loopback.clone(), Vec::new()) } else { EchoPath::new(Preset::Balanced, loopback.clone(), Vec::new()) };
            feed(&loopback, 1);
            for _ in 0..pushes {
                path.push(&[0.0; 512]);
            }
            path.resyncs()
        };
        assert_eq!(run(true, 12), 0);
        assert_eq!(run(true, 33), 0);
        assert_eq!(run(true, 34), 1);
        assert_eq!(run(false, 12), 1);
    }

    fn supplied(supply: impl Fn(usize) -> usize, pushes: usize) -> Vec<(usize, usize)> {
        let loopback = SharedLoopback::default();
        let mut path = EchoPath::linear_only(loopback.clone(), Vec::new());
        feed(&loopback, 1);
        let (mut above, mut realigned) = (0, Vec::new());
        for push in 0..pushes {
            above = if path.queued() > LINEAR_QUEUE_LIMIT { above + 1 } else { 0 };
            let before = path.resyncs();
            path.push(&[0.0; 512]);
            if path.resyncs() != before {
                realigned.push((push, above));
            }
            if supply(push) > 0 {
                feed(&loopback, supply(push));
            }
        }
        realigned
    }

    #[test]
    fn a_lag_parked_between_the_entry_and_the_old_limit_is_realigned_after_one_second() {
        let parked = |push: usize| if push == 0 { 0 } else { 512 };
        assert_eq!(supplied(parked, 33), vec![]);
        assert_eq!(supplied(parked, 120), vec![(33, 32)]);
    }

    #[test]
    fn a_dip_below_the_threshold_restarts_the_count_of_the_second() {
        let dipping = |push: usize| match push {
            0 | 21 => 0,
            20 => 1024,
            _ => 512,
        };
        let realigned = supplied(dipping, 120);
        assert_eq!(realigned.len(), 1, "{realigned:?}");
        assert_eq!(realigned[0].1, 32);
        assert!(realigned[0].0 > 50, "{realigned:?}");
    }

    #[test]
    fn the_realign_threshold_of_the_wake_only_path_is_the_wake_feed_entry_lag() {
        assert_eq!(LINEAR_QUEUE_LIMIT, 1000);
    }

    #[test]
    fn alignment_waits_for_the_first_microphone_samples() {
        let (mut path, loopback, _) = path();
        feed(&loopback, 2000);
        assert!(samples(path.push(&[])).is_empty());
        feed(&loopback, 2000);
        assert!(samples(path.push(&[])).is_empty());
        assert!(!path.synced);
        assert!(samples(path.push(&[0.0; 512])).is_empty());
        assert!(path.synced);
        assert_eq!(path.skip, ALIGNMENT_MARGIN);
        assert_eq!(path.microphone.len(), 512);
        assert!(loopback.lock().unwrap().samples.is_empty());
    }

    #[test]
    fn a_stalled_microphone_bounds_the_reference_and_realigns() {
        let shared = SharedLoopback::default();
        let conditioner = ReferenceConditioner::new(Biquad::high_pass(16_000.0, 100.0, std::f64::consts::FRAC_1_SQRT_2), 0);
        let bytes = DECIMATION * REFERENCE_CHANNELS * REFERENCE_SAMPLE_BYTES * (REFERENCE_LIMIT + 1000);
        read_reference(std::io::Cursor::new(vec![0u8; bytes]), conditioner, &shared);
        let shared = shared.lock().unwrap();
        assert_eq!(shared.samples.len(), REFERENCE_LIMIT);
        assert!(shared.overflowed);
        let (mut path, loopback, _) = path();
        feed(&loopback, 1);
        path.push(&[0.0; 512]);
        loopback.lock().unwrap().overflowed = true;
        assert_eq!(samples(path.push(&[0.0; 512])).len(), 1024);
        assert_eq!(path.resyncs, 1);
        assert!(!loopback.lock().unwrap().overflowed);
    }

    #[test]
    fn a_realignment_and_an_end_keep_the_held_block_in_order() {
        let (mut path, loopback, overrun) = path();
        let ramp: Vec<f32> = (0..2048).map(|index| index as f32 / 10_000.0).collect();
        feed(&loopback, 1);
        let mut output = samples(path.push(&ramp[..512]));
        feed(&loopback, ALIGNMENT_MARGIN + 384);
        output.extend(samples(path.push(&ramp[512..1024])));
        overrun.store(true, Ordering::SeqCst);
        output.extend(samples(path.push(&ramp[1024..1536])));
        assert_eq!(path.resyncs, 1);
        feed(&loopback, ALIGNMENT_MARGIN + 256);
        output.extend(samples(path.push(&ramp[1536..])));
        loopback.lock().unwrap().ended = true;
        match path.push(&[]) {
            Echo::Ended(rest) => output.extend(rest),
            Echo::Samples(_) => panic!("not ended"),
        }
        let expected: Vec<f32> = std::iter::repeat_n(0.0, BLOCK).chain(ramp.iter().copied()).collect();
        assert_eq!(output, expected);
    }

    #[test]
    fn an_ended_reference_returns_the_microphone_unprocessed() {
        let (mut path, loopback, _) = path();
        feed(&loopback, ALIGNMENT_MARGIN + 1);
        path.push(&[0.5; 100]);
        loopback.lock().unwrap().ended = true;
        match path.push(&[0.25; 512]) {
            Echo::Ended(samples) => assert_eq!(samples.len(), 612),
            Echo::Samples(_) => panic!("not ended"),
        }
    }

    #[test]
    fn the_decimator_passes_speech_and_rejects_aliases() {
        let level = |hz: f64| {
            let mut decimator = Decimator::new();
            let output: Vec<f64> = (0..48_000).filter_map(|index| decimator.push((2.0 * std::f64::consts::PI * hz * index as f64 / 48_000.0).sin())).collect();
            let tail = &output[8000..];
            10.0 * (tail.iter().map(|value| value * value).sum::<f64>() / tail.len() as f64 * 2.0).log10()
        };
        assert!(level(1000.0).abs() < 0.05);
        assert!(level(6000.0).abs() < 0.05);
        assert!(level(7000.0) > -0.5);
        assert!(level(9000.0) < -70.0);
        assert!(level(15000.0) < -70.0);
    }

    #[test]
    fn the_decimator_matches_the_direct_convolution() {
        let filter = low_pass(DECIMATOR_TAPS, DECIMATOR_HZ / REFERENCE_RATE as f64, DECIMATOR_BETA);
        let mut state = 0x2545_F491u32;
        let input: Vec<f64> = (0..5000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as f64 / u32::MAX as f64 - 0.5
            })
            .collect();
        let mut decimator = Decimator::new();
        for (index, &sample) in input.iter().enumerate() {
            let output = decimator.push(sample);
            if (index + 1) % DECIMATION != 0 {
                assert_eq!(output, None);
                continue;
            }
            let expected: f64 = filter.iter().enumerate().map(|(tap, weight)| weight * if tap <= index { input[index - tap] } else { 0.0 }).sum();
            assert_eq!(output.map(f64::to_bits), Some(expected.to_bits()), "{index}");
        }
    }

    #[test]
    fn the_reference_takes_channel_0_at_16_khz() {
        let mut conditioner = ReferenceConditioner::new(Biquad::high_pass(16_000.0, 100.0, std::f64::consts::FRAC_1_SQRT_2), 0);
        let frames: Vec<u8> = (0..4800)
            .flat_map(|index| {
                let value = ((2.0 * std::f64::consts::PI * 1000.0 * index as f64 / 48_000.0).sin() * 16384.0) as i16;
                [value.to_le_bytes(), 1000i16.to_le_bytes()].concat()
            })
            .collect();
        let output = conditioner.push(&frames[..frames.len() - 3]);
        assert_eq!(output.len(), 1599);
        assert_eq!(conditioner.push(&frames[frames.len() - 3..]).len(), 1);
        let peak = output[800..].iter().fold(0.0f32, |peak, value| peak.max(value.abs()));
        assert!((peak - 0.5).abs() < 0.01, "{peak}");
    }
}
