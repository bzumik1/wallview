const _: &str = "WallView adapted SpeexDSP mdf.c for Rust with different floors and regularisation. See agent/notices/VOICE.md.";

use num_complex::Complex32;

use super::delay::MinTracker;
use super::fft::Fft;
use super::{dot, BLOCK, EPS, PARTITIONS, PRE_EMPHASIS, SAMPLE_RATE};

const BINS: usize = BLOCK + 1;
const STEP_SCALE: f64 = 0.5;
const MAX_RER: f64 = 0.5;
const RER_FLOOR: f64 = 1e-3;
const REGULARISATION: f64 = 0.3;
const LEAK_MAX: f64 = 1.0;
const INITIAL_RATE: f64 = 0.25;
const REFERENCE_ACTIVITY: f64 = 10.0;
const FLOOR_WINDOW: usize = 64;
const FLOOR_COUNT: usize = 4;
const FLOOR_DROP: f64 = 0.5;
const STEADY_SPREAD: f64 = 4.0;
const RELEASE_LEVEL: f64 = 100.0;
const HOLD_LIMIT: usize = 600 * SAMPLE_RATE / BLOCK;
const POWER_SMOOTHING: f64 = 0.35 / PARTITIONS as f64;
const SPECTRUM_SMOOTHING: f64 = BLOCK as f64 / SAMPLE_RATE as f64;
const LEAK_BETA: f64 = 2.0 * BLOCK as f64 / SAMPLE_RATE as f64;
const LEAK_BETA_MAX: f64 = 0.5 * BLOCK as f64 / SAMPLE_RATE as f64;
const TINY: f64 = 1e-300;
const DIFFERENCE_FLOOR: f64 = 1e-3;

pub type Filter = Vec<[Complex32; BINS]>;

pub struct Mdf {
    spectra: Vec<[Complex32; BINS]>,
    background: Filter,
    foreground: Filter,
    error: [Complex32; BINS],
    power: [f32; BINS],
    step: [f32; BINS],
    proportion: [f32; PARTITIONS],
    error_history: [f32; BINS],
    echo_history: [f32; BINS],
    pey: f64,
    pyy: f64,
    leak: f64,
    difference: [f64; 4],
    adapted_sum: f64,
    adapted: bool,
    microphone_last: f32,
    count: u64,
    floors: Floors,
    fade_in: [f32; BLOCK],
    fade_out: [f32; BLOCK],
    fft: Fft<f32>,
    frame: [f32; 2 * BLOCK],
    spectrum: [Complex32; BINS],
}

fn empty_filter() -> Filter {
    vec![[Complex32::default(); BINS]; PARTITIONS]
}

struct Floor {
    tracker: MinTracker,
    pushed: usize,
    bound: f64,
}

impl Floor {
    fn new() -> Self {
        Floor { tracker: MinTracker::new(FLOOR_WINDOW, FLOOR_COUNT), pushed: 0, bound: 0.0 }
    }

    fn level(&self) -> f64 {
        self.tracker.floor()
    }

    fn push(&mut self, energy: f64, holding: bool) {
        let current = self.tracker.floor();
        if self.pushed.is_multiple_of(FLOOR_WINDOW) || self.bound == 0.0 {
            self.bound = FLOOR_DROP * current;
        }
        if holding && current > 0.0 && !(self.bound..current).contains(&energy) {
            return;
        }
        self.tracker.push(energy.max(self.bound));
        self.pushed += 1;
    }
}

struct Floors {
    reference: Floor,
    microphone: Floor,
    active: bool,
    held: usize,
    recent: [f64; FLOOR_WINDOW],
    blocks: usize,
    idle: bool,
}

impl Floors {
    fn new() -> Self {
        Floors { reference: Floor::new(), microphone: Floor::new(), active: false, held: 0, recent: [0.0; FLOOR_WINDOW], blocks: 0, idle: false }
    }

    fn push(&mut self, reference: f64, microphone: f64) {
        let holding = self.active && !self.idle && self.held < HOLD_LIMIT;
        self.reference.push(reference, holding);
        self.microphone.push(microphone, holding);
        let floor = self.reference.level();
        self.active = reference > REFERENCE_ACTIVITY * floor + BLOCK as f64 * EPS;
        self.held = if self.active { self.held + 1 } else { 0 };
        self.recent[self.blocks % FLOOR_WINDOW] = reference;
        self.blocks += 1;
        let (low, high) = self.recent.iter().fold((f64::INFINITY, 0.0f64), |(low, high), &energy| (low.min(energy), high.max(energy)));
        self.idle = self.blocks >= FLOOR_WINDOW && high <= STEADY_SPREAD * low && high < RELEASE_LEVEL * floor;
    }
}

fn norm(value: Complex32) -> f32 {
    value.re * value.re + value.im * value.im
}

impl Mdf {
    pub fn new() -> Self {
        let mut fade_in = [0.0; BLOCK];
        let mut fade_out = [0.0; BLOCK];
        for index in 0..BLOCK {
            let ramp = 0.5 - 0.5 * (std::f64::consts::PI * (index as f64 + 0.5) / BLOCK as f64).cos();
            fade_in[index] = ramp as f32;
            fade_out[index] = (1.0 - ramp) as f32;
        }
        Mdf {
            spectra: vec![[Complex32::default(); BINS]; PARTITIONS + 1],
            background: empty_filter(),
            foreground: empty_filter(),
            error: [Complex32::default(); BINS],
            power: [0.0; BINS],
            step: [0.0; BINS],
            proportion: [(0.99 / PARTITIONS as f64) as f32; PARTITIONS],
            error_history: [0.0; BINS],
            echo_history: [0.0; BINS],
            pey: 0.0,
            pyy: 0.0,
            leak: 0.0,
            difference: [0.0; 4],
            adapted_sum: 0.0,
            adapted: false,
            microphone_last: 0.0,
            count: 0,
            floors: Floors::new(),
            fade_in,
            fade_out,
            fft: Fft::new(2 * BLOCK),
            frame: [0.0; 2 * BLOCK],
            spectrum: [Complex32::default(); BINS],
        }
    }

    pub fn reference_active(&self) -> bool {
        self.floors.active
    }

    pub fn foreground(&self) -> &Filter {
        &self.foreground
    }

    pub fn restore(&mut self, filter: &Filter) {
        self.foreground.clone_from(filter);
        self.background.clone_from(filter);
    }

    fn transform(&mut self, first: &[f32], second: &[f32]) -> [Complex32; BINS] {
        self.frame[..BLOCK].copy_from_slice(first);
        self.frame[BLOCK..].copy_from_slice(second);
        let mut output = [Complex32::default(); BINS];
        self.fft.forward_scaled(&self.frame, &mut output);
        output
    }

    fn filter_output(&mut self, background: bool) -> [f32; BLOCK] {
        let filter = if background { &self.background } else { &self.foreground };
        let mut sum = [Complex32::default(); BINS];
        for (weights, spectrum) in filter.iter().zip(&self.spectra) {
            for bin in 0..BINS {
                sum[bin] += weights[bin] * spectrum[bin];
            }
        }
        self.fft.inverse(&sum, &mut self.frame);
        let mut output = [0.0; BLOCK];
        output.copy_from_slice(&self.frame[BLOCK..]);
        output
    }

    pub fn set_history(&mut self, blocks: &[&[f32]]) {
        for partition in 0..=PARTITIONS {
            self.spectra[partition] = self.transform(blocks[PARTITIONS - partition], blocks[PARTITIONS + 1 - partition]);
        }
    }

    pub fn restart(&mut self) {
        self.background = empty_filter();
        self.foreground = empty_filter();
        self.error_history = [0.0; BINS];
        self.echo_history = [0.0; BINS];
        self.pey = 0.0;
        self.pyy = 0.0;
        self.leak = 0.0;
        self.adapted_sum = 0.0;
        self.adapted = false;
        self.error = [Complex32::default(); BINS];
        self.difference = [0.0; 4];
    }

    #[cfg(test)]
    pub fn adapted(&self) -> bool {
        self.adapted
    }

    pub fn shift_filters(&mut self, delta: i64) {
        if delta == 0 {
            return;
        }
        let length = PARTITIONS * BLOCK;
        for background in [true, false] {
            let mut taps = vec![0.0f32; length];
            for partition in 0..PARTITIONS {
                let weights = if background { self.background[partition] } else { self.foreground[partition] };
                self.fft.inverse(&weights, &mut self.frame);
                taps[partition * BLOCK..(partition + 1) * BLOCK].copy_from_slice(&self.frame[..BLOCK]);
            }
            let mut shifted = vec![0.0f32; length];
            let amount = delta.unsigned_abs() as usize;
            if amount < length {
                if delta > 0 {
                    shifted[..length - amount].copy_from_slice(&taps[amount..]);
                } else {
                    shifted[amount..].copy_from_slice(&taps[..length - amount]);
                }
            }
            for partition in 0..PARTITIONS {
                let spectrum = self.transform(&shifted[partition * BLOCK..(partition + 1) * BLOCK], &[0.0; BLOCK]);
                if background {
                    self.background[partition] = spectrum;
                } else {
                    self.foreground[partition] = spectrum;
                }
            }
        }
        self.difference = [0.0; 4];
    }

    fn adjust_proportion(&mut self) {
        let mut weights = [0.0f64; PARTITIONS];
        for (weight, partition) in weights.iter_mut().zip(&self.background) {
            *weight = (EPS + partition.iter().map(|value| (value.re as f64).powi(2) + (value.im as f64).powi(2)).sum::<f64>()).sqrt();
        }
        let maximum = weights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        weights.iter_mut().for_each(|weight| *weight += 0.1 * maximum);
        let sum: f64 = weights.iter().sum();
        for (proportion, weight) in self.proportion.iter_mut().zip(weights) {
            *proportion = (0.99 * weight / sum) as f32;
        }
    }

    pub fn process(&mut self, previous: &[f32], reference: &[f32], microphone: &[f32]) -> ([f32; BLOCK], [f32; BLOCK]) {
        let emphasis = PRE_EMPHASIS as f32;
        let mut input = [0.0f32; BLOCK];
        let mut last = self.microphone_last;
        for (target, &sample) in input.iter_mut().zip(microphone) {
            *target = sample - emphasis * last;
            last = sample;
        }
        self.microphone_last = last;
        self.spectra.rotate_right(1);
        self.spectra[0] = self.transform(previous, reference);
        let sxx = dot(reference, reference);
        let input_energy = dot(&input, &input);
        self.floors.push(sxx, input_energy);
        let see_floor = self.floors.microphone.level() + BLOCK as f64 * EPS;
        let reference_power: [f32; BINS] = self.spectra[0].map(norm);
        let foreground_output = self.filter_output(false);
        let mut foreground_error = [0.0f32; BLOCK];
        for index in 0..BLOCK {
            foreground_error[index] = input[index] - foreground_output[index];
        }
        let sff = dot(&foreground_error, &foreground_error);
        self.adjust_proportion();
        if self.count > 0 {
            for partition in 0..PARTITIONS {
                let proportion = self.proportion[partition];
                for bin in 0..BINS {
                    self.background[partition][bin] += self.spectra[partition + 1][bin].conj() * (proportion * self.step[bin]) * self.error[bin];
                }
            }
            for partition in 0..PARTITIONS {
                if partition == 0 || (self.count % (PARTITIONS as u64 - 1)) + 1 == partition as u64 {
                    let weights = self.background[partition];
                    self.fft.inverse(&weights, &mut self.frame);
                    self.frame[BLOCK..].fill(0.0);
                    let frame = self.frame;
                    self.fft.forward_scaled(&frame, &mut self.spectrum);
                    self.background[partition] = self.spectrum;
                }
            }
        }
        self.count += 1;
        let background_output = self.filter_output(true);
        let mut background_error = [0.0f32; BLOCK];
        let mut gap = [0.0f32; BLOCK];
        for index in 0..BLOCK {
            background_error[index] = input[index] - background_output[index];
            gap[index] = background_output[index] - foreground_output[index];
        }
        let mut see = dot(&background_error, &background_error);
        let dbf = dot(&gap, &gap) + DIFFERENCE_FLOOR * see_floor;
        let (mut error_out, mut echo_out) = (foreground_error, foreground_output);
        let (mut error_step, mut echo_step) = (background_error, background_output);
        let change = sff - see;
        let [average_1, average_2, variance_1, variance_2] = self.difference;
        let average_1 = 0.6 * average_1 + 0.4 * change;
        let average_2 = 0.85 * average_2 + 0.15 * change;
        let variance_1 = 0.36 * variance_1 + 0.16 * sff * dbf;
        let variance_2 = 0.7225 * variance_2 + 0.0225 * sff * dbf;
        self.difference = [average_1, average_2, variance_1, variance_2];
        if change * change.abs() > sff * dbf || average_1 * average_1.abs() > 0.5 * variance_1 || average_2 * average_2.abs() > 0.25 * variance_2 {
            self.difference = [0.0; 4];
            self.foreground.clone_from(&self.background);
            for index in 0..BLOCK {
                error_out[index] = self.fade_out[index] * foreground_error[index] + self.fade_in[index] * background_error[index];
                echo_out[index] = self.fade_out[index] * foreground_output[index] + self.fade_in[index] * background_output[index];
            }
        } else if -change * change.abs() > 4.0 * sff * dbf || -average_1 * average_1.abs() > 4.0 * variance_1 || -average_2 * average_2.abs() > 4.0 * variance_2 {
            self.background.clone_from(&self.foreground);
            error_step = foreground_error;
            echo_step = foreground_output;
            see = sff;
            self.difference = [0.0; 4];
        }
        self.error = self.transform(&[0.0; BLOCK], &error_step);
        let echo_spectrum = self.transform(&[0.0; BLOCK], &echo_step);
        let sey = dot(&error_step, &echo_step);
        let syy = dot(&echo_step, &echo_step);
        let see = see.max(see_floor);
        let error_power: [f32; BINS] = self.error.map(norm);
        let echo_power: [f32; BINS] = echo_spectrum.map(norm);
        let (keep, take) = ((1.0 - POWER_SMOOTHING) as f32, POWER_SMOOTHING as f32);
        for bin in 0..BINS {
            self.power[bin] = keep * self.power[bin] + take * reference_power[bin];
        }
        let (mut pey, mut pyy) = (0.0f64, 0.0f64);
        for bin in 0..BINS {
            let error_change = (error_power[bin] - self.error_history[bin]) as f64;
            let echo_change = (echo_power[bin] - self.echo_history[bin]) as f64;
            pey += error_change * echo_change;
            pyy += echo_change * echo_change;
        }
        let pyy = pyy.sqrt();
        let pey = pey / (pyy + TINY);
        let (keep, take) = ((1.0 - SPECTRUM_SMOOTHING) as f32, SPECTRUM_SMOOTHING as f32);
        for bin in 0..BINS {
            self.error_history[bin] = keep * self.error_history[bin] + take * error_power[bin];
            self.echo_history[bin] = keep * self.echo_history[bin] + take * echo_power[bin];
        }
        let alpha = (LEAK_BETA * syy).min(LEAK_BETA_MAX * see) / see;
        self.pey = (1.0 - alpha) * self.pey + alpha * pey;
        self.pyy = ((1.0 - alpha) * self.pyy + alpha * pyy).max(TINY);
        self.pey = self.pey.max(0.005 * self.pyy).min(self.pyy);
        self.leak = (self.pey / self.pyy).min(LEAK_MAX);
        let rer = ((RER_FLOOR * see + 3.0 * self.leak * syy) / see).max(sey * sey / (see * syy + TINY)).min(MAX_RER);
        if !self.adapted && self.adapted_sum > PARTITIONS as f64 && self.leak > 0.03 {
            self.adapted = true;
        }
        let mean_power = self.power.iter().map(|&value| value as f64).sum::<f64>() / BINS as f64;
        let regularisation = (REGULARISATION * mean_power + EPS) as f32;
        if self.adapted {
            let leak = self.leak as f32;
            for bin in 0..BINS {
                let energy = error_power[bin] as f64 + see_floor / (4.0 * (BLOCK * BLOCK) as f64);
                let residual = ((leak * echo_power[bin]) as f64).min(0.5 * energy);
                let residual = 0.7 * residual + 0.3 * rer * energy;
                self.step[bin] = (STEP_SCALE * residual / (energy * (self.power[bin] + regularisation) as f64)) as f32;
            }
        } else {
            let rate = if self.floors.active { INITIAL_RATE } else { 0.0 };
            for bin in 0..BINS {
                self.step[bin] = rate as f32 / (self.power[bin] + regularisation);
            }
            self.adapted_sum += rate;
        }
        (error_out, echo_out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: usize = SAMPLE_RATE / BLOCK;

    fn spread(index: usize, low: f64, high: f64) -> f64 {
        low + (high - low) * ((index * 7919) % 101) as f64 / 100.0
    }

    fn idle(index: usize) -> f64 {
        1e-6 * spread(index, 1.0, 2.5)
    }

    fn activity(floors: &mut Floors, energies: impl Iterator<Item = f64>) -> Vec<bool> {
        energies
            .map(|energy| {
                floors.push(energy, 1e-6);
                floors.active
            })
            .collect()
    }

    fn inactive_share(activity: &[bool]) -> f64 {
        activity.iter().filter(|&&active| !active).count() as f64 / activity.len() as f64
    }

    #[test]
    fn loud_playback_holds_until_the_hold_limit() {
        let mut floors = Floors::new();
        activity(&mut floors, (0..2 * SECOND).map(idle));
        let playing = activity(&mut floors, (0..HOLD_LIMIT + 4 * SECOND).map(|index| 1e-3 * spread(index, 0.1, 2.0)));
        assert!(playing[..HOLD_LIMIT].iter().all(|&active| active));
        assert!(inactive_share(&playing[playing.len() - SECOND..]) >= 0.3);
    }

    #[test]
    fn quiet_playback_holds_the_gate() {
        let mut floors = Floors::new();
        activity(&mut floors, (0..2 * SECOND).map(idle));
        let playing = activity(&mut floors, (0..10 * SECOND).map(|index| 3e-5 * spread(index, 0.4, 3.0)));
        assert!(playing.iter().all(|&active| active));
    }

    #[test]
    fn loud_steady_playback_holds_the_gate() {
        let mut floors = Floors::new();
        activity(&mut floors, (0..2 * SECOND).map(idle));
        let playing = activity(&mut floors, (0..10 * SECOND).map(|index| 1e-3 * spread(index, 1.0, 1.5)));
        assert!(playing.iter().all(|&active| active));
    }

    #[test]
    fn a_hold_on_idle_noise_ends_after_it_is_steady() {
        let mut floors = Floors::new();
        activity(&mut floors, (0..2 * SECOND).map(idle));
        activity(&mut floors, (0..10 * SECOND).map(|index| 0.1 * idle(index)));
        let after = activity(&mut floors, (0..4 * SECOND).map(idle));
        assert!(after[..SECOND / 2].iter().any(|&active| active));
        assert!(after[3 * SECOND..].iter().all(|&active| !active));
    }

    #[test]
    fn a_hold_on_idle_noise_far_above_the_floor_ends_at_the_hold_limit() {
        let mut floors = Floors::new();
        activity(&mut floors, (0..2 * SECOND).map(idle));
        activity(&mut floors, (0..5 * SECOND).map(|index| 1e-3 * idle(index)));
        let after = activity(&mut floors, (0..HOLD_LIMIT + 4 * SECOND).map(idle));
        assert!(after[SECOND..HOLD_LIMIT - SECOND].iter().all(|&active| active));
        assert!(after[after.len() - SECOND..].iter().all(|&active| !active));
    }
}
