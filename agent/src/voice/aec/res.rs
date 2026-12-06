use num_complex::Complex64;

use super::fft::Fft;
use super::{Preset, BLOCK};

const BINS: usize = BLOCK + 1;
const FRAME: usize = 2 * BLOCK;
const BAND_EDGES: [usize; 16] = [0, 3, 4, 6, 7, 10, 12, 16, 21, 27, 35, 46, 59, 77, 99, 129];
const BANDS: usize = BAND_EDGES.len() - 1;
const REGRESSORS: usize = 2;
const COVARIANCE_SMOOTHING: f64 = 0.02;
const ACTIVE_BAND: f64 = 1e-3;
const RIDGE: f64 = 1e-3;
const COEFFICIENT_MAX: f64 = 2.0;
const ECHO_COEFFICIENT_MIN: f64 = 0.003;
const INITIAL_ECHO_COEFFICIENT: f64 = 0.1;
const RELEASE: f64 = 0.6;
const HARMONIC_START: usize = 4;
const SINGLE_TALK_BINS: std::ops::Range<usize> = 5..113;
const SINGLE_TALK_BOOST: f64 = 4.0;
const INITIAL_SINGLE_TALK_RATIO: f64 = 1e9;
const DECISION_DIRECTED: f64 = 0.9;
const GAIN_FLOOR: f64 = 0.031_622_776_601_683_79;
const NOISE_WINDOW: u32 = 100;
const NOISE_OVERESTIMATE: f64 = 1.5;
const NOISE_RISE: f64 = 0.1;
const COMFORT_NOISE: f64 = 1.5;
const COMFORT_NOISE_SEED: u32 = 0x2545_F491;
const TINY: f64 = 1e-300;
const RESIDUAL_FLOOR: f64 = 1e-30;

struct XorShift32(u32);

impl XorShift32 {
    fn uniform(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f64 * (2.0 / 16_777_216.0) - 1.0
    }
}

pub struct Res {
    band: [usize; BINS],
    window: [f64; FRAME],
    error_frame: [f64; FRAME],
    echo_frame: [f64; FRAME],
    microphone_frame: [f64; FRAME],
    overlap: [f64; BLOCK],
    mean_error: [f64; BANDS],
    mean_regressor: [[f64; REGRESSORS]; BANDS],
    covariance: [[[f64; REGRESSORS]; REGRESSORS]; BANDS],
    cross: [[f64; REGRESSORS]; BANDS],
    coefficients: [[f64; REGRESSORS]; BANDS],
    previous_residual: [f64; BINS],
    previous_clean: [f64; BINS],
    single_talk_ratio: f64,
    noise: [f64; BINS],
    noise_minimum: Option<([f64; BINS], [f64; BINS])>,
    noise_count: u32,
    random: XorShift32,
    overdrive: f64,
    single_talk_threshold: f64,
    fft: Fft<f64>,
    scratch: [f64; FRAME],
}

fn band_sums(band: &[usize; BINS], values: &[f64; BINS]) -> [f64; BANDS] {
    let mut sums = [0.0; BANDS];
    for (bin, &value) in values.iter().enumerate() {
        sums[band[bin]] += value;
    }
    sums
}

fn solve(covariance: &[[f64; 2]; 2], target: &[f64; 2]) -> [f64; 2] {
    let ([mut a, mut b], mut first, mut second) = (*covariance, target[0], target[1]);
    if a[0].abs() < b[0].abs() {
        std::mem::swap(&mut a, &mut b);
        std::mem::swap(&mut first, &mut second);
    }
    let factor = b[0] / a[0];
    let x1 = (second - factor * first) / (b[1] - factor * a[1]);
    let x0 = (first - a[1] * x1) / a[0];
    [x0, x1]
}

impl Res {
    pub fn new(preset: Preset) -> Self {
        let mut band = [0; BINS];
        for index in 0..BANDS {
            band[BAND_EDGES[index]..BAND_EDGES[index + 1]].fill(index);
        }
        let mut window = [0.0; FRAME];
        for (index, value) in window.iter_mut().enumerate() {
            *value = (0.5 - 0.5 * (2.0 * std::f64::consts::PI * (index as f64 + 0.5) / FRAME as f64).cos()).sqrt();
        }
        let (overdrive, single_talk_threshold) = preset.suppressor();
        Res {
            band,
            window,
            error_frame: [0.0; FRAME],
            echo_frame: [0.0; FRAME],
            microphone_frame: [0.0; FRAME],
            overlap: [0.0; BLOCK],
            mean_error: [0.0; BANDS],
            mean_regressor: [[0.0; REGRESSORS]; BANDS],
            covariance: [[[0.0; REGRESSORS]; REGRESSORS]; BANDS],
            cross: [[0.0; REGRESSORS]; BANDS],
            coefficients: [[INITIAL_ECHO_COEFFICIENT, 0.0]; BANDS],
            previous_residual: [0.0; BINS],
            previous_clean: [0.0; BINS],
            single_talk_ratio: INITIAL_SINGLE_TALK_RATIO,
            noise: [0.0; BINS],
            noise_minimum: None,
            noise_count: 0,
            random: XorShift32(COMFORT_NOISE_SEED),
            overdrive,
            single_talk_threshold,
            fft: Fft::new(FRAME),
            scratch: [0.0; FRAME],
        }
    }

    fn spectrum(&mut self, frame: [f64; FRAME]) -> ([Complex64; BINS], [f64; BINS]) {
        for index in 0..FRAME {
            self.scratch[index] = frame[index] * self.window[index];
        }
        let mut spectrum = [Complex64::default(); BINS];
        let scratch = self.scratch;
        self.fft.forward_scaled(&scratch, &mut spectrum);
        let power = spectrum.map(|value| value.norm_sqr());
        (spectrum, power)
    }

    fn solve_coefficients(&mut self) {
        for band in 0..BANDS {
            let covariance = self.covariance[band];
            let scale: [f64; REGRESSORS] = std::array::from_fn(|index| if covariance[index][index] > 0.0 { covariance[index][index].sqrt() } else { 1.0 });
            let mut normalised = [[0.0; REGRESSORS]; REGRESSORS];
            for row in 0..REGRESSORS {
                for column in 0..REGRESSORS {
                    normalised[row][column] = covariance[row][column] / (scale[row] * scale[column]) + if row == column { RIDGE } else { 0.0 };
                }
            }
            let target: [f64; REGRESSORS] = std::array::from_fn(|index| self.cross[band][index] / scale[index]);
            let solution = solve(&normalised, &target);
            let best = if solution.iter().all(|&value| value >= 0.0) {
                solution
            } else {
                let mut best = [0.0; REGRESSORS];
                let mut best_cost = f64::INFINITY;
                for index in 0..REGRESSORS {
                    let value = (target[index] / normalised[index][index]).max(0.0);
                    let cost = normalised[index][index] * value * value - 2.0 * value * target[index];
                    if cost < best_cost {
                        best_cost = cost;
                        best = [0.0; REGRESSORS];
                        best[index] = value;
                    }
                }
                best
            };
            for index in 0..REGRESSORS {
                let minimum = if index == 0 { ECHO_COEFFICIENT_MIN } else { 0.0 };
                self.coefficients[band][index] = (best[index] / scale[index]).clamp(0.0, COEFFICIENT_MAX).clamp(minimum, COEFFICIENT_MAX);
            }
        }
    }

    fn update_noise(&mut self, error_power: &[f64; BINS]) {
        let (mut minimum, mut candidate) = self.noise_minimum.unwrap_or((*error_power, *error_power));
        for bin in 0..BINS {
            candidate[bin] = candidate[bin].min(error_power[bin]);
            minimum[bin] = minimum[bin].min(error_power[bin]);
        }
        self.noise_count += 1;
        if self.noise_count >= NOISE_WINDOW {
            for bin in 0..BINS {
                minimum[bin] = candidate[bin].min(error_power[bin]);
            }
            candidate = *error_power;
            self.noise_count = 0;
        }
        self.noise_minimum = Some((minimum, candidate));
        for bin in 0..BINS {
            let target = minimum[bin] * NOISE_OVERESTIMATE;
            let noise = self.noise[bin];
            self.noise[bin] = if noise < target { (1.0 - NOISE_RISE) * noise + NOISE_RISE * target } else { 0.5 * noise.min(target) + 0.5 * noise };
        }
    }

    pub fn process(&mut self, error: &[f32], echo: &[f32], microphone: &[f32]) -> [f32; BLOCK] {
        for (frame, block) in [(&mut self.error_frame, error), (&mut self.echo_frame, echo), (&mut self.microphone_frame, microphone)] {
            frame.copy_within(BLOCK.., 0);
            for (target, &sample) in frame[BLOCK..].iter_mut().zip(block) {
                *target = sample as f64;
            }
        }
        let (mut error_spectrum, mut error_power) = self.spectrum(self.error_frame);
        let (_, echo_power) = self.spectrum(self.echo_frame);
        let (microphone_spectrum, microphone_power) = self.spectrum(self.microphone_frame);
        let error_bands = band_sums(&self.band, &error_power);
        let microphone_bands = band_sums(&self.band, &microphone_power);
        for bin in 0..BINS {
            let band = self.band[bin];
            if error_bands[band] > microphone_bands[band] {
                error_spectrum[bin] = microphone_spectrum[bin];
                error_power[bin] = microphone_power[bin];
            }
        }
        let mut harmonics = [0.0; BINS];
        for bin in HARMONIC_START..BINS {
            harmonics[bin] = echo_power[bin / 2] + echo_power[bin / 3] + echo_power[bin / 4] + echo_power[bin / 5];
        }
        let error_bands = band_sums(&self.band, &error_power);
        let regressor_bands = [band_sums(&self.band, &echo_power), band_sums(&self.band, &harmonics)];
        let strongest = regressor_bands[0].iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mut any_active = false;
        for band in 0..BANDS {
            let active = strongest > 0.0 && regressor_bands[0][band] > ACTIVE_BAND * strongest;
            any_active |= active;
            let rate = if active { COVARIANCE_SMOOTHING } else { 0.0 };
            self.mean_error[band] += rate * (error_bands[band] - self.mean_error[band]);
            let mut deviation = [0.0; REGRESSORS];
            for index in 0..REGRESSORS {
                self.mean_regressor[band][index] += rate * (regressor_bands[index][band] - self.mean_regressor[band][index]);
                deviation[index] = regressor_bands[index][band] - self.mean_regressor[band][index];
            }
            let error_deviation = error_bands[band] - self.mean_error[band];
            for row in 0..REGRESSORS {
                for column in 0..REGRESSORS {
                    self.covariance[band][row][column] += rate * (deviation[row] * deviation[column] - self.covariance[band][row][column]);
                }
                self.cross[band][row] += rate * (error_deviation * deviation[row] - self.cross[band][row]);
            }
        }
        if any_active {
            self.solve_coefficients();
        }
        let mut residual = [0.0; BINS];
        for bin in 0..BINS {
            let [echo_coefficient, harmonic_coefficient] = self.coefficients[self.band[bin]];
            residual[bin] = (0.0 + echo_coefficient * echo_power[bin] + harmonic_coefficient * harmonics[bin]).max(RELEASE * self.previous_residual[bin]);
        }
        self.previous_residual = residual;
        self.update_noise(&error_power);
        let mut effective = residual.map(|value| self.overdrive * value + RESIDUAL_FLOOR);
        let error_sum: f64 = error_power[SINGLE_TALK_BINS].iter().sum();
        let explained: f64 = SINGLE_TALK_BINS.map(|bin| effective[bin] + self.noise[bin]).sum();
        self.single_talk_ratio = 0.5 * self.single_talk_ratio + 0.5 * error_sum / (explained + TINY);
        if self.single_talk_ratio < self.single_talk_threshold {
            effective.iter_mut().for_each(|value| *value *= SINGLE_TALK_BOOST);
        }
        let mut output_spectrum = [Complex64::default(); BINS];
        for bin in 0..BINS {
            let posterior = error_power[bin] / effective[bin];
            let prior = DECISION_DIRECTED * self.previous_clean[bin] / effective[bin] + (1.0 - DECISION_DIRECTED) * (posterior - 1.0).max(0.0);
            let gain = (prior / (1.0 + prior)).clamp(GAIN_FLOOR, 1.0);
            self.previous_clean[bin] = gain * gain * error_power[bin];
            let comfort = ((1.0 - gain * gain).max(0.0) * self.noise[bin] * COMFORT_NOISE).sqrt();
            let real = self.random.uniform();
            let imaginary = self.random.uniform();
            output_spectrum[bin] = error_spectrum[bin] * gain + Complex64::new(real, imaginary) * comfort;
        }
        let mut frame = [0.0; FRAME];
        self.fft.inverse(&output_spectrum, &mut frame);
        let mut output = [0.0f32; BLOCK];
        for index in 0..BLOCK {
            output[index] = (self.overlap[index] + frame[index] * self.window[index]) as f32;
            self.overlap[index] = frame[BLOCK + index] * self.window[BLOCK + index];
        }
        output
    }
}
