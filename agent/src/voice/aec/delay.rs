use num_complex::Complex64;

use super::fft::Fft;
use super::{EPS, SAMPLE_RATE};

const DECIMATION: usize = 4;
const RATE: usize = SAMPLE_RATE / DECIMATION;
const MAX_LAG: usize = 800;
const WINDOW: usize = 512;
const SIZE: usize = 2048;
const BINS: usize = SIZE / 2 + 1;
const SMOOTHING: f64 = 0.75;
const MIN_PEAK: f64 = 0.15;
const MIN_RATIO: f64 = 1.4;
const CONFIRMATIONS: u32 = 2;
const TOLERANCE: usize = 4;
const GUARD: usize = 8;
const MIN_UPDATES: u32 = 6;
const COHERENCE_FLOOR: f64 = 0.2;
const BAND_LOW_HZ: f64 = 250.0;
const BAND_HIGH_HZ: f64 = 0.45 * RATE as f64;
const REFERENCE_ACTIVITY: f64 = 10.0;
const MICROPHONE_ACTIVITY: f64 = 2.0;
const FLOOR_WINDOW: usize = 8;
const FLOOR_COUNT: usize = 8;
const LOW_PASS_TAPS: usize = 129;
const LOW_PASS_HZ: f64 = 1900.0;
const LOW_PASS_BETA: f64 = 6.0;
const TINY: f64 = 1e-300;

pub struct MinTracker {
    window: usize,
    minima: Vec<f64>,
    current: f64,
    pushed: usize,
}

impl MinTracker {
    pub fn new(window: usize, count: usize) -> Self {
        MinTracker { window, minima: vec![f64::INFINITY; count], current: f64::INFINITY, pushed: 0 }
    }

    pub fn push(&mut self, value: f64) {
        self.current = self.current.min(value);
        self.pushed += 1;
        if self.pushed == self.window {
            self.minima.remove(0);
            self.minima.push(self.current);
            self.current = f64::INFINITY;
            self.pushed = 0;
        }
    }

    pub fn floor(&self) -> f64 {
        let minimum = self.minima.iter().copied().fold(f64::INFINITY, f64::min);
        if minimum.is_finite() {
            minimum
        } else if self.current.is_finite() {
            self.current
        } else {
            0.0
        }
    }
}

fn bessel_i0(x: f64) -> f64 {
    let (mut term, mut total, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-17 * total {
        term *= (x / (2.0 * k)).powi(2);
        total += term;
        k += 1.0;
    }
    total
}

pub fn low_pass(taps: usize, cutoff: f64, beta: f64) -> Vec<f64> {
    let middle = (taps - 1) as f64 / 2.0;
    let mut filter: Vec<f64> = (0..taps)
        .map(|index| {
            let t = index as f64 - middle;
            let sinc = if t == 0.0 { 2.0 * cutoff } else { (2.0 * std::f64::consts::PI * cutoff * t).sin() / (std::f64::consts::PI * t) };
            sinc * bessel_i0(beta * (1.0 - (t / middle).powi(2)).max(0.0).sqrt()) / bessel_i0(beta)
        })
        .collect();
    let sum: f64 = filter.iter().sum();
    filter.iter_mut().for_each(|tap| *tap /= sum);
    filter
}

struct Decimator {
    filter: Vec<f64>,
    buffer: Vec<f64>,
}

impl Decimator {
    fn new(filter: Vec<f64>) -> Self {
        let buffer = vec![0.0; filter.len() - 1];
        Decimator { filter, buffer }
    }

    fn run(&mut self, block: &[f64], output: &mut Vec<f64>) {
        let history = self.filter.len() - 1;
        self.buffer.extend_from_slice(block);
        for position in (DECIMATION - 1..block.len()).step_by(DECIMATION) {
            let end = history + position;
            output.push(self.filter.iter().enumerate().map(|(tap, weight)| weight * self.buffer[end - tap]).sum());
        }
        self.buffer.drain(..block.len());
    }
}

pub struct DelayEstimator {
    reference_decimator: Decimator,
    microphone_decimator: Decimator,
    pending_reference: Vec<f64>,
    pending_microphone: Vec<f64>,
    reference_input: Vec<f64>,
    microphone_input: Vec<f64>,
    reference_history: Vec<f64>,
    microphone_history: Vec<f64>,
    band: Vec<f64>,
    cross: Vec<Complex64>,
    reference_power: Vec<f64>,
    microphone_power: Vec<f64>,
    updates: u32,
    reference_floor: MinTracker,
    microphone_floor: MinTracker,
    current: Option<usize>,
    pending: Option<usize>,
    pending_count: u32,
    fft: Fft<f64>,
    reference_spectrum: Vec<Complex64>,
    microphone_spectrum: Vec<Complex64>,
    weighted: Vec<Complex64>,
    correlation: Vec<f64>,
}

impl DelayEstimator {
    pub fn new() -> Self {
        let filter = low_pass(LOW_PASS_TAPS, LOW_PASS_HZ / SAMPLE_RATE as f64, LOW_PASS_BETA);
        let band = (0..BINS)
            .map(|bin| {
                let hz = bin as f64 * RATE as f64 / SIZE as f64;
                if (BAND_LOW_HZ..=BAND_HIGH_HZ).contains(&hz) {
                    1.0
                } else {
                    0.0
                }
            })
            .collect();
        DelayEstimator {
            reference_decimator: Decimator::new(filter.clone()),
            microphone_decimator: Decimator::new(filter),
            pending_reference: Vec::with_capacity(WINDOW),
            pending_microphone: Vec::with_capacity(WINDOW),
            reference_input: Vec::new(),
            microphone_input: Vec::new(),
            reference_history: vec![0.0; WINDOW + MAX_LAG],
            microphone_history: vec![0.0; WINDOW],
            band,
            cross: vec![Complex64::default(); BINS],
            reference_power: vec![0.0; BINS],
            microphone_power: vec![0.0; BINS],
            updates: 0,
            reference_floor: MinTracker::new(FLOOR_WINDOW, FLOOR_COUNT),
            microphone_floor: MinTracker::new(FLOOR_WINDOW, FLOOR_COUNT),
            current: None,
            pending: None,
            pending_count: 0,
            fft: Fft::new(SIZE),
            reference_spectrum: vec![Complex64::default(); BINS],
            microphone_spectrum: vec![Complex64::default(); BINS],
            weighted: vec![Complex64::default(); BINS],
            correlation: vec![0.0; SIZE],
        }
    }

    pub fn push(&mut self, reference: &[f32], microphone: &[f32]) -> Option<usize> {
        self.reference_input.clear();
        self.reference_input.extend(reference.iter().map(|&sample| sample as f64));
        self.microphone_input.clear();
        self.microphone_input.extend(microphone.iter().map(|&sample| sample as f64));
        self.reference_decimator.run(&self.reference_input, &mut self.pending_reference);
        self.microphone_decimator.run(&self.microphone_input, &mut self.pending_microphone);
        if self.pending_reference.len() < WINDOW {
            return None;
        }
        let fresh = self.pending_reference.len();
        self.reference_history.drain(..fresh);
        self.reference_history.append(&mut self.pending_reference);
        self.microphone_history.clear();
        self.microphone_history.append(&mut self.pending_microphone);
        self.hop()
    }

    fn hop(&mut self) -> Option<usize> {
        let recent = &self.reference_history[self.reference_history.len() - WINDOW..];
        let reference_energy: f64 = recent.iter().map(|value| value * value).sum();
        let microphone_energy: f64 = self.microphone_history.iter().map(|value| value * value).sum();
        self.reference_floor.push(reference_energy);
        self.microphone_floor.push(microphone_energy);
        let active = reference_energy > REFERENCE_ACTIVITY * self.reference_floor.floor() + WINDOW as f64 * EPS
            && microphone_energy > MICROPHONE_ACTIVITY * self.microphone_floor.floor() + WINDOW as f64 * EPS;
        if !active {
            return None;
        }
        self.fft.forward(&self.reference_history, &mut self.reference_spectrum);
        self.fft.forward(&self.microphone_history, &mut self.microphone_spectrum);
        let smoothing = if self.updates > 0 { SMOOTHING } else { 0.0 };
        for bin in 0..BINS {
            let reference = self.reference_spectrum[bin];
            let microphone = self.microphone_spectrum[bin];
            self.cross[bin] = self.cross[bin] * smoothing + microphone.conj() * reference * (1.0 - smoothing);
            self.reference_power[bin] = smoothing * self.reference_power[bin] + (1.0 - smoothing) * reference.norm_sqr();
            self.microphone_power[bin] = smoothing * self.microphone_power[bin] + (1.0 - smoothing) * microphone.norm_sqr();
        }
        self.updates += 1;
        if self.updates < MIN_UPDATES {
            return None;
        }
        let mut weight_sum = 0.0;
        for bin in 0..BINS {
            let magnitude = self.cross[bin].norm();
            let coherence = magnitude * magnitude / (self.reference_power[bin] * self.microphone_power[bin] + TINY);
            let weight = self.band[bin] * (coherence - COHERENCE_FLOOR).max(0.0) / (1.0 - COHERENCE_FLOOR);
            weight_sum += weight;
            self.weighted[bin] = self.cross[bin] * (weight / (magnitude + TINY));
        }
        self.fft.inverse(&self.weighted, &mut self.correlation);
        let norm = 2.0 * weight_sum / SIZE as f64 + TINY;
        let lags: Vec<f64> = (0..=MAX_LAG).map(|lag| (self.correlation[MAX_LAG - lag] / SIZE as f64).abs() / norm).collect();
        let mut best = 0;
        for (lag, &value) in lags.iter().enumerate() {
            if value > lags[best] {
                best = lag;
            }
        }
        let peak = lags[best];
        let second = lags
            .iter()
            .enumerate()
            .filter(|&(lag, _)| lag + GUARD < best || lag > best + GUARD)
            .map(|(_, &value)| value)
            .fold(0.0, f64::max);
        let ratio = peak / (second + TINY);
        let accepted = peak >= MIN_PEAK && ratio >= MIN_RATIO && (GUARD..=MAX_LAG - GUARD).contains(&best);
        if !accepted {
            return None;
        }
        if self.current.is_some_and(|current| current.abs_diff(best) <= TOLERANCE) {
            self.pending = None;
            self.pending_count = 0;
            return None;
        }
        match self.pending {
            Some(pending) if pending.abs_diff(best) <= TOLERANCE => self.pending_count += 1,
            _ => self.pending_count = 1,
        }
        self.pending = Some(best);
        if self.pending_count >= CONFIRMATIONS {
            self.current = Some(best);
            self.pending = None;
            self.pending_count = 0;
            return Some(best * DECIMATION);
        }
        None
    }
}

