use std::collections::VecDeque;
use std::f64::consts::PI;

const HIGH_PASS_HZ: f64 = 300.0;
const HIGH_PASS_Q: [f64; 2] = [0.541_196_1, 1.306_562_96];
const BASS: Peak = Peak { hz: 450.0, q: 1.0, gain_db: 3.0 };
const PRESENCE: Peak = Peak { hz: 3000.0, q: 0.9, gain_db: 2.0 };
const MAKEUP_DB: f64 = 4.0;
const CEILING_DBFS: f64 = -1.0;
const LOOKAHEAD_SECONDS: f64 = 0.005;
const RELEASE_SECONDS: f64 = 0.1;
const CROSSFADE_SECONDS: f64 = 0.02;
const MAXIMUM_PEAK_FRACTION: f64 = 0.4;
const FLUSH_BELOW: f64 = 1e-20;
const FULL_SCALE: f64 = 32768.0;

struct Peak {
    hz: f64,
    q: f64,
    gain_db: f64,
}

fn linear(decibels: f64) -> f64 {
    10f64.powf(decibels / 20.0)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Biquad {
    fn new(b: [f64; 3], a: [f64; 3]) -> Self {
        Biquad { b0: b[0] / a[0], b1: b[1] / a[0], b2: b[2] / a[0], a1: a[1] / a[0], a2: a[2] / a[0], x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0 }
    }

    pub(crate) fn high_pass(rate: f64, hz: f64, q: f64) -> Self {
        let omega = 2.0 * PI * hz / rate;
        let (cosine, alpha) = (omega.cos(), omega.sin() / (2.0 * q));
        Biquad::new([(1.0 + cosine) / 2.0, -(1.0 + cosine), (1.0 + cosine) / 2.0], [1.0 + alpha, -2.0 * cosine, 1.0 - alpha])
    }

    fn peaking(rate: f64, peak: &Peak) -> Self {
        let amplitude = 10f64.powf(peak.gain_db / 40.0);
        let omega = 2.0 * PI * peak.hz / rate;
        let (cosine, alpha) = (omega.cos(), omega.sin() / (2.0 * peak.q));
        Biquad::new(
            [1.0 + alpha * amplitude, -2.0 * cosine, 1.0 - alpha * amplitude],
            [1.0 + alpha / amplitude, -2.0 * cosine, 1.0 - alpha / amplitude],
        )
    }

    pub(crate) fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        (self.x2, self.x1, self.y2, self.y1) = (self.x1, x, self.y1, y);
        y
    }

    fn flush_denormals(&mut self) {
        for state in [&mut self.x1, &mut self.x2, &mut self.y1, &mut self.y2] {
            if state.abs() < FLUSH_BELOW {
                *state = 0.0;
            }
        }
    }

    #[cfg(test)]
    fn magnitude_db(&self, rate: f64, hz: f64) -> f64 {
        let omega = 2.0 * PI * hz / rate;
        let (c1, s1, c2, s2) = (omega.cos(), -omega.sin(), (2.0 * omega).cos(), -(2.0 * omega).sin());
        let numerator = (self.b0 + self.b1 * c1 + self.b2 * c2, self.b1 * s1 + self.b2 * s2);
        let denominator = (1.0 + self.a1 * c1 + self.a2 * c2, self.a1 * s1 + self.a2 * s2);
        10.0 * ((numerator.0.powi(2) + numerator.1.powi(2)) / (denominator.0.powi(2) + denominator.1.powi(2))).log10()
    }
}

fn filters(rate: f64) -> Vec<Biquad> {
    let mut filters: Vec<Biquad> = HIGH_PASS_Q.iter().map(|&q| Biquad::high_pass(rate, HIGH_PASS_HZ, q)).collect();
    for peak in [&BASS, &PRESENCE] {
        if peak.hz <= MAXIMUM_PEAK_FRACTION * rate && peak.gain_db != 0.0 {
            filters.push(Biquad::peaking(rate, peak));
        }
    }
    filters
}

struct Limiter {
    lookahead: usize,
    release: f64,
    ceiling: f64,
    delay: VecDeque<f64>,
    minimums: VecDeque<(u64, f64)>,
    index: u64,
    smoothed: f64,
    window: VecDeque<f64>,
    window_sum: f64,
}

impl Limiter {
    fn new(rate: f64) -> Self {
        let lookahead = ((LOOKAHEAD_SECONDS * rate).round() as usize).max(1);
        Limiter {
            lookahead,
            release: (-1.0 / (RELEASE_SECONDS * rate)).exp(),
            ceiling: linear(CEILING_DBFS),
            delay: VecDeque::from(vec![0.0; lookahead]),
            minimums: VecDeque::new(),
            index: 0,
            smoothed: 1.0,
            window: VecDeque::from(vec![1.0; lookahead + 1]),
            window_sum: (lookahead + 1) as f64,
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        let need = if x.abs() <= self.ceiling { 1.0 } else { self.ceiling / x.abs() };
        let index = self.index;
        self.index += 1;
        while self.minimums.back().is_some_and(|&(_, value)| value >= need) {
            self.minimums.pop_back();
        }
        self.minimums.push_back((index, need));
        while self.minimums.front().is_some_and(|&(start, _)| start + self.lookahead as u64 + 1 <= index) {
            self.minimums.pop_front();
        }
        let window_minimum = self.minimums.front().map_or(1.0, |&(_, value)| value);
        self.smoothed = if window_minimum < self.smoothed { window_minimum } else { window_minimum + self.release * (self.smoothed - window_minimum) };
        self.window_sum += self.smoothed - self.window.pop_front().unwrap_or(1.0);
        self.window.push_back(self.smoothed);
        let gain = self.window_sum / self.window.len() as f64;
        self.delay.push_back(x);
        let delayed = self.delay.pop_front().unwrap_or(0.0);
        (delayed * gain).clamp(-self.ceiling, self.ceiling)
    }

    fn resync(&mut self) {
        self.window_sum = self.window.iter().sum();
    }
}

pub struct Tuning {
    channels: usize,
    filters: Vec<Biquad>,
    makeup: f64,
    limiter: Limiter,
    bypass: VecDeque<f64>,
    fade_step: f64,
    mix: f64,
    target: f64,
    partial: Vec<u8>,
}

impl Tuning {
    pub fn new(rate: u32, channels: u16, enabled: bool) -> Self {
        let rate = f64::from(rate.max(1));
        let channels = usize::from(channels.max(1));
        let limiter = Limiter::new(rate);
        let mix = if enabled { 1.0 } else { 0.0 };
        Tuning {
            channels,
            filters: filters(rate),
            makeup: linear(MAKEUP_DB),
            bypass: VecDeque::from(vec![0.0; limiter.lookahead * channels]),
            limiter,
            fade_step: 1.0 / (CROSSFADE_SECONDS * rate).round().max(1.0),
            mix,
            target: mix,
            partial: Vec::new(),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.target = if enabled { 1.0 } else { 0.0 };
    }

    pub fn process(&mut self, data: &[u8]) -> Vec<u8> {
        let frame_bytes = 2 * self.channels;
        self.partial.extend_from_slice(data);
        let whole = self.partial.len() / frame_bytes * frame_bytes;
        let input: Vec<u8> = self.partial.drain(..whole).collect();
        let mut output = Vec::with_capacity(whole);
        let mut frame = vec![0.0; self.channels];
        for bytes in input.chunks_exact(frame_bytes) {
            for (sample, pair) in frame.iter_mut().zip(bytes.chunks_exact(2)) {
                *sample = f64::from(i16::from_le_bytes([pair[0], pair[1]])) / FULL_SCALE;
            }
            self.frame(&mut frame);
            for sample in &frame {
                output.extend_from_slice(&quantize(*sample).to_le_bytes());
            }
        }
        for filter in &mut self.filters {
            filter.flush_denormals();
        }
        self.limiter.resync();
        output
    }

    pub fn tail(&mut self) -> Vec<u8> {
        self.partial.clear();
        let silence = vec![0u8; self.limiter.lookahead * 2 * self.channels];
        self.process(&silence)
    }

    fn frame(&mut self, frame: &mut [f64]) {
        let mut mono = frame.iter().sum::<f64>() / self.channels as f64;
        for filter in &mut self.filters {
            mono = filter.run(mono);
        }
        let wet = self.limiter.run(mono * self.makeup);
        if self.mix < self.target {
            self.mix = (self.mix + self.fade_step).min(self.target);
        } else if self.mix > self.target {
            self.mix = (self.mix - self.fade_step).max(self.target);
        }
        let weight = 0.5 - 0.5 * (PI * self.mix).cos();
        for sample in frame.iter_mut() {
            self.bypass.push_back(*sample);
            let dry = self.bypass.pop_front().unwrap_or(0.0);
            *sample = weight * wet + (1.0 - weight) * dry;
        }
    }
}

fn quantize(sample: f64) -> i16 {
    (sample * FULL_SCALE).round().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, hz: f64, seconds: f64, dbfs: f64, channels: u16) -> Vec<u8> {
        let amplitude = linear(dbfs) * f64::from(i16::MAX);
        (0..(f64::from(rate) * seconds) as usize)
            .flat_map(|index| {
                let value = (amplitude * (2.0 * PI * hz * index as f64 / f64::from(rate)).sin()).round() as i16;
                std::iter::repeat(value).take(usize::from(channels))
            })
            .flat_map(i16::to_le_bytes)
            .collect()
    }

    fn samples(bytes: &[u8]) -> Vec<i16> {
        bytes.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect()
    }

    fn response_db(rate: f64, hz: f64) -> f64 {
        filters(rate).iter().map(|filter| filter.magnitude_db(rate, hz)).sum::<f64>() + MAKEUP_DB
    }

    fn peak(samples: &[i16]) -> i32 {
        samples.iter().map(|sample| i32::from(*sample).abs()).max().unwrap_or(0)
    }

    #[test]
    fn the_response_matches_the_design_at_16_and_48_khz() {
        let expected = [(100.0, -34.0), (150.0, -20.0), (200.0, -9.5), (450.0, 6.9), (1000.0, 5.0), (3000.0, 6.1), (5000.0, 5.0)];
        for rate in [16_000.0, 48_000.0] {
            for (hz, decibels) in expected {
                let actual = response_db(rate, hz);
                assert!((actual - decibels).abs() < 0.6, "{rate} Hz rate, {hz} Hz: {actual:.2} dB, expected {decibels} dB");
            }
        }
    }

    #[test]
    fn a_full_scale_tone_never_exceeds_the_ceiling() {
        let ceiling = quantize(linear(CEILING_DBFS)) as i32;
        for (rate, channels) in [(48_000, 2), (44_100, 2), (22_050, 1), (16_000, 1)] {
            for hz in [500.0, 1000.0, 3000.0] {
                let mut tuning = Tuning::new(rate, channels, true);
                let output = samples(&tuning.process(&sine(rate, hz, 0.3, 0.0, channels)));
                assert!(peak(&output) <= ceiling, "{rate} {hz}: {} > {ceiling}", peak(&output));
            }
        }
    }

    #[test]
    fn a_quiet_tone_passes_with_the_designed_gain() {
        let mut tuning = Tuning::new(48_000, 1, true);
        let output = samples(&tuning.process(&sine(48_000, 1000.0, 0.2, -20.0, 1)));
        let measured = 20.0 * (f64::from(peak(&output[4800..])) / f64::from(i16::MAX)).log10();
        assert!((measured - (-20.0 + response_db(48_000.0, 1000.0))).abs() < 0.2, "{measured:.2} dBFS");
    }

    #[test]
    fn stereo_is_mixed_to_mono_on_both_channels() {
        let mut tuning = Tuning::new(48_000, 2, true);
        let left_only: Vec<u8> = sine(48_000, 1000.0, 0.1, -20.0, 1).chunks_exact(2).flat_map(|pair| [pair[0], pair[1], 0, 0]).collect();
        let output = samples(&tuning.process(&left_only));
        assert!(output.chunks_exact(2).all(|frame| frame[0] == frame[1]));
        assert!(peak(&output) > 0);
    }

    #[test]
    fn disabled_is_the_input_delayed_by_the_lookahead() {
        let input = sine(48_000, 1000.0, 0.1, -6.0, 2);
        let mut tuning = Tuning::new(48_000, 2, false);
        let mut output = tuning.process(&input);
        output.extend(tuning.tail());
        let delay = 240 * 4;
        assert_eq!(output.len(), input.len() + delay);
        assert!(output[..delay].iter().all(|byte| *byte == 0));
        assert_eq!(&output[delay..], &input[..]);
    }

    #[test]
    fn the_tail_returns_the_last_lookahead_and_keeps_the_length() {
        let input = sine(16_000, 1000.0, 0.1, -20.0, 1);
        let mut tuning = Tuning::new(16_000, 1, true);
        let mut output = tuning.process(&input);
        output.extend(tuning.tail());
        assert_eq!(output.len(), input.len() + 80 * 2);
        assert!(peak(&samples(&output[output.len() - 40..])) > 0);
    }

    #[test]
    fn partial_frames_wait_for_the_next_chunk() {
        let input = sine(48_000, 1000.0, 0.05, -20.0, 2);
        let mut whole = Tuning::new(48_000, 2, true);
        let expected = whole.process(&input);
        let mut split = Tuning::new(48_000, 2, true);
        let mut output = Vec::new();
        for chunk in input.chunks(1001) {
            output.extend(split.process(chunk));
        }
        assert_eq!(output, expected);
    }

    #[test]
    fn a_toggle_mid_stream_does_not_click() {
        let input = sine(48_000, 1000.0, 0.2, -12.0, 2);
        let mut tuning = Tuning::new(48_000, 2, false);
        let mut output = tuning.process(&input[..input.len() / 2]);
        tuning.set_enabled(true);
        output.extend(tuning.process(&input[input.len() / 2..]));
        let left: Vec<i32> = samples(&output).chunks_exact(2).map(|frame| i32::from(frame[0])).collect();
        let largest_step = left.windows(2).map(|pair| (pair[1] - pair[0]).abs()).max().unwrap_or(0);
        let sine_step = linear(-12.0 + 6.1) * f64::from(i16::MAX) * 2.0 * PI * 1000.0 / 48_000.0;
        assert!(f64::from(largest_step) < sine_step * 1.2, "{largest_step} vs {sine_step:.0}");
    }

    #[test]
    fn peaks_near_nyquist_are_dropped() {
        assert_eq!(filters(16_000.0).len(), 4);
        assert_eq!(filters(6_000.0).len(), 3);
    }
}
