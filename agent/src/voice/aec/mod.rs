mod delay;
pub mod fft;
mod mdf;
mod res;

use delay::DelayEstimator;
use mdf::{Filter, Mdf};
use res::Res;

pub use delay::low_pass;


pub const SAMPLE_RATE: usize = 16_000;
pub const BLOCK: usize = 128;
const PARTITIONS: usize = 6;
const PRE_EMPHASIS: f64 = 0.9;
const EPS: f64 = 1e-20;
const MAX_DELAY: usize = 3200;
const TARGET_DELAY: usize = 32;
const KEEP_LOW: i64 = 16;
const KEEP_HIGH: i64 = 48;
const HISTORY_BLOCKS: usize = PARTITIONS + 3;
const HISTORY: usize = MAX_DELAY + HISTORY_BLOCKS * BLOCK + 1;
const SNAPSHOT_BLOCKS: u64 = 64;
const SNAPSHOT_COUNT: usize = 6;
const TINY: f64 = 1e-300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Balanced,
    Near,
    Strong,
}

impl Preset {
    fn suppressor(self) -> (f64, f64) {
        match self {
            Preset::Balanced => (1.5, 1.5),
            Preset::Near => (1.0, 1.5),
            Preset::Strong => (2.0, 2.0),
        }
    }
}

fn dot(first: &[f32], second: &[f32]) -> f64 {
    first.iter().zip(second).map(|(&a, &b)| a as f64 * b as f64).sum()
}

struct Snapshot {
    quality: f64,
    filter: Filter,
    position: Option<i64>,
}

pub struct Canceller {
    mdf: Mdf,
    res: Option<Res>,
    estimator: DelayEstimator,
    history: Vec<f32>,
    delay: usize,
    lag: Option<usize>,
    error_last: f32,
    echo_last: f32,
    blocks: u64,
    snapshots: Vec<Snapshot>,
    snapshot_microphone: f64,
    snapshot_error: f64,
    last_change: Option<(u64, usize, usize)>,
    linear: [f32; BLOCK],
}

impl Canceller {
    pub fn new(preset: Preset) -> Self {
        Canceller::build(Some(Res::new(preset)))
    }

    pub fn linear_only() -> Self {
        Canceller::build(None)
    }

    fn build(res: Option<Res>) -> Self {
        Canceller {
            mdf: Mdf::new(),
            res,
            estimator: DelayEstimator::new(),
            history: vec![0.0; HISTORY],
            delay: 0,
            lag: None,
            error_last: 0.0,
            echo_last: 0.0,
            blocks: 0,
            snapshots: Vec::new(),
            snapshot_microphone: 0.0,
            snapshot_error: 0.0,
            last_change: None,
            linear: [0.0; BLOCK],
        }
    }

    pub fn locked(&self) -> bool {
        self.lag.is_some()
    }

    pub fn last_change(&self) -> Option<(u64, usize, usize)> {
        self.last_change
    }

    pub fn linear(&self) -> &[f32; BLOCK] {
        &self.linear
    }

    fn emphasise(&self, delay: usize, output: &mut [f32]) {
        let end = HISTORY - delay;
        let start = end - output.len() - 1;
        for (slot, pair) in output.iter_mut().zip(self.history[start..end].windows(2)) {
            *slot = (pair[1] as f64 - PRE_EMPHASIS * pair[0] as f64) as f32;
        }
    }

    pub fn process(&mut self, reference: &[f32], microphone: &[f32]) -> [f32; BLOCK] {
        self.blocks += 1;
        self.history.copy_within(BLOCK.., 0);
        self.history[HISTORY - BLOCK..].copy_from_slice(reference);
        if let Some(lag) = self.estimator.push(reference, microphone) {
            self.apply_lag(lag);
        }
        let mut recent = [0.0f32; 2 * BLOCK];
        self.emphasise(self.delay, &mut recent);
        let (error, echo) = self.mdf.process(&recent[..BLOCK], &recent[BLOCK..], microphone);
        self.snapshot(microphone, &error);
        let error = deemphasise(&error, &mut self.error_last);
        let echo = deemphasise(&echo, &mut self.echo_last);
        self.linear = error;
        match &mut self.res {
            Some(res) => res.process(&error, &echo, microphone, self.mdf.reference_active()),
            None => error,
        }
    }

    fn apply_lag(&mut self, lag: usize) {
        let relative = lag as i64 - self.delay as i64;
        let delay = if (KEEP_LOW..=KEEP_HIGH).contains(&relative) { self.delay } else { lag.saturating_sub(TARGET_DELAY).min(MAX_DELAY) };
        if delay != self.delay {
            let delta = match self.lag {
                None if lag.saturating_sub(self.delay) > PARTITIONS * BLOCK => {
                    self.mdf.restart();
                    0
                }
                None => delay as i64 - self.delay as i64,
                Some(previous) => {
                    let best = self.snapshots.iter().filter(|snapshot| snapshot.position.is_some()).fold(None::<&Snapshot>, |best, snapshot| match best {
                        Some(current) if current.quality >= snapshot.quality => Some(current),
                        _ => Some(snapshot),
                    });
                    let (filter, position) = match best {
                        Some(snapshot) => (snapshot.filter.clone(), snapshot.position.unwrap_or_default()),
                        None => (self.mdf.foreground().clone(), previous as i64 - self.delay as i64),
                    };
                    self.mdf.restore(&filter);
                    position - (lag as i64 - delay as i64)
                }
            };
            self.mdf.shift_filters(delta);
            self.delay = delay;
            let mut blocks = vec![0.0f32; HISTORY_BLOCKS * BLOCK];
            self.emphasise(delay, &mut blocks);
            let slices: Vec<&[f32]> = blocks.as_chunks::<BLOCK>().0.iter().map(|block| block.as_slice()).collect();
            self.mdf.set_history(&slices);
        }
        self.lag = Some(lag);
        self.last_change = Some((self.blocks, lag, delay));
    }

    fn snapshot(&mut self, microphone: &[f32], error: &[f32]) {
        if self.mdf.reference_active() {
            self.snapshot_microphone += dot(microphone, microphone);
            self.snapshot_error += dot(error, error);
        }
        if self.blocks.is_multiple_of(SNAPSHOT_BLOCKS) {
            if self.snapshot_microphone > 0.0 {
                let quality = self.snapshot_microphone / (self.snapshot_error + TINY);
                let position = self.lag.map(|lag| lag as i64 - self.delay as i64);
                self.snapshots.push(Snapshot { quality, filter: self.mdf.foreground().clone(), position });
                if self.snapshots.len() > SNAPSHOT_COUNT {
                    self.snapshots.remove(0);
                }
            }
            self.snapshot_microphone = 0.0;
            self.snapshot_error = 0.0;
        }
    }
}

fn deemphasise(block: &[f32; BLOCK], last: &mut f32) -> [f32; BLOCK] {
    let emphasis = PRE_EMPHASIS as f32;
    let mut output = [0.0; BLOCK];
    for (target, &sample) in output.iter_mut().zip(block) {
        *last = sample + emphasis * *last;
        *target = *last;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn data(name: &str) -> String {
        format!("{}/tests/data/aec/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    fn read_wav(name: &str) -> (usize, Vec<f32>) {
        let bytes = std::fs::read(data(name)).unwrap();
        let mut offset = 12;
        let mut channels = 0;
        loop {
            let id = &bytes[offset..offset + 4];
            let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let body = &bytes[offset + 8..offset + 8 + size];
            if id == b"fmt " {
                channels = u16::from_le_bytes([body[2], body[3]]) as usize;
            } else if id == b"data" {
                let samples = body.as_chunks::<2>().0.iter().map(|&pair| i16::from_le_bytes(pair) as f32 / 32768.0).collect();
                return (channels, samples);
            }
            offset += 8 + size + size % 2;
        }
    }

    struct Biquad([f64; 5]);

    impl Biquad {
        fn new(low_pass: bool, hz: f64, q: f64) -> Self {
            let omega = 2.0 * std::f64::consts::PI * hz / SAMPLE_RATE as f64;
            let (cosine, alpha) = (omega.cos(), omega.sin() / (2.0 * q));
            let a0 = 1.0 + alpha;
            let b = if low_pass { [(1.0 - cosine) / 2.0, 1.0 - cosine, (1.0 - cosine) / 2.0] } else { [(1.0 + cosine) / 2.0, -(1.0 + cosine), (1.0 + cosine) / 2.0] };
            Biquad([b[0] / a0, b[1] / a0, b[2] / a0, -2.0 * cosine / a0, (1.0 - alpha) / a0])
        }

        fn run(&self, input: &[f64]) -> Vec<f64> {
            let [b0, b1, b2, a1, a2] = self.0;
            let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
            input
                .iter()
                .map(|&x| {
                    let y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
                    (x2, x1, y2, y1) = (x1, x, y1, y);
                    y
                })
                .collect()
        }
    }

    fn band_pass(signal: &[f32]) -> Vec<f64> {
        let mut values: Vec<f64> = signal.iter().map(|&value| value as f64).collect();
        for _ in 0..2 {
            for (low_pass, hz) in [(false, 300.0), (true, 7000.0)] {
                for q in [0.541_196_100_146_197, 1.306_562_964_876_376_5] {
                    values = Biquad::new(low_pass, hz, q).run(&values);
                }
            }
            values.reverse();
        }
        values
    }

    fn erle(microphone: &[f32], output: &[f32], delay: usize, window: (f64, f64)) -> f64 {
        let (microphone, output) = (band_pass(microphone), band_pass(output));
        let range = (window.0 * SAMPLE_RATE as f64) as usize..(window.1 * SAMPLE_RATE as f64) as usize;
        let energy = |signal: &[f64], shift: usize| signal[range.start + shift..range.end + shift].iter().map(|value| value * value).sum::<f64>();
        10.0 * (energy(&microphone, delay) / energy(&output, delay)).log10()
    }

    fn blocks<'a>(reference: &'a [f32], microphone: &'a [f32]) -> impl Iterator<Item = (&'a [f32], &'a [f32])> {
        reference.as_chunks::<BLOCK>().0.iter().zip(microphone.as_chunks::<BLOCK>().0).map(|(reference, microphone)| (reference.as_slice(), microphone.as_slice()))
    }

    struct Run {
        output: Vec<f32>,
        linear: Vec<f32>,
        changes: Vec<(u64, usize, usize)>,
        locked: bool,
    }

    fn run(reference: &[f32], microphone: &[f32]) -> Run {
        let mut canceller = Canceller::new(Preset::Balanced);
        let mut result = Run { output: Vec::new(), linear: Vec::new(), changes: Vec::new(), locked: false };
        for (reference, microphone) in blocks(reference, microphone) {
            result.output.extend(canceller.process(reference, microphone));
            result.linear.extend(canceller.linear());
            if let Some(change) = canceller.last_change().filter(|change| change.0 == canceller.blocks) {
                result.changes.push(change);
            }
        }
        result.locked = canceller.locked();
        result
    }

    fn golden(prefix: &str) {
        let (channels, input) = read_wav(&format!("{prefix}input.wav"));
        assert_eq!(channels, 2);
        let reference: Vec<f32> = input.iter().step_by(2).copied().collect();
        let microphone: Vec<f32> = input.iter().skip(1).step_by(2).copied().collect();
        let (_, expected) = read_wav(&format!("{prefix}expected.wav"));
        let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data(&format!("{prefix}expected.json"))).unwrap()).unwrap();
        let scale = meta["scale_out"].as_f64().unwrap() as f32;
        let expected: Vec<f32> = expected.iter().map(|&value| value / scale).collect();
        let start = Instant::now();
        let Run { output, linear, changes, .. } = run(&reference, &microphone);
        let per_block = start.elapsed().as_secs_f64() * 1e6 / (output.len() / BLOCK) as f64;
        let error: f64 = output.iter().zip(&expected).map(|(&a, &b)| ((a - b) as f64).powi(2)).sum();
        let power: f64 = expected.iter().map(|&value| (value as f64).powi(2)).sum();
        let snr = 10.0 * (power / error).log10();
        let locks: Vec<(u64, usize, usize)> = meta["delay_locks_block_lag_delay"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| (entry[0].as_u64().unwrap(), entry[1].as_u64().unwrap() as usize, entry[2].as_u64().unwrap() as usize))
            .collect();
        eprintln!("{prefix}golden: output SNR {snr:.1} dB, locks {changes:?}, {per_block:.1} us per block (test profile)");
        assert!(snr >= meta["tolerance"]["output_snr_db"].as_f64().unwrap(), "output SNR {snr:.1} dB");
        assert_eq!(changes, locks);
        let microphone = &microphone[..output.len()];
        for window in meta["erle"].as_array().unwrap() {
            let bounds = (window["window_s"][0].as_f64().unwrap(), window["window_s"][1].as_f64().unwrap());
            let output_erle = erle(microphone, &output, BLOCK, bounds);
            let expected_erle = erle(microphone, &expected, BLOCK, bounds);
            let linear_erle = erle(microphone, &linear, 0, bounds);
            eprintln!(
                "{prefix}golden {bounds:?}: ERLE output {output_erle:.2} dB (expected output {expected_erle:.2}, stored {}), linear {linear_erle:.2} dB (stored {})",
                window["out_db"], window["lin_db"]
            );
            assert!((output_erle - expected_erle).abs() <= 0.2, "{output_erle} {expected_erle}");
            assert!((output_erle - window["out_db"].as_f64().unwrap()).abs() <= 1.0);
            assert!((linear_erle - window["lin_db"].as_f64().unwrap()).abs() <= 1.0);
        }
    }

    #[test]
    fn matches_the_golden_vector() {
        golden("");
    }

    #[test]
    fn matches_the_golden_vector_with_a_delay_step() {
        golden("step_");
    }

    struct Noise(u64);

    impl Noise {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) as f32
        }

        fn signal(&mut self, samples: usize, amplitude: f32) -> Vec<f32> {
            (0..samples).map(|_| self.next() * amplitude).collect()
        }

        fn bursts(&mut self, samples: usize, amplitude: f32) -> Vec<f32> {
            (0..samples).map(|index| if index % 8000 < 5000 { self.next() * amplitude } else { 0.0 }).collect()
        }
    }

    fn power(signal: &[f32]) -> f64 {
        signal.iter().map(|&value| (value as f64).powi(2)).sum::<f64>() / signal.len() as f64
    }

    #[test]
    fn silence_stays_silent_and_a_quiet_microphone_passes_unchanged() {
        let zeros = vec![0.0; 2 * SAMPLE_RATE];
        assert!(run(&zeros, &zeros).output.iter().all(|&value| value == 0.0));
        let microphone = Noise(7).signal(4 * SAMPLE_RATE, 1e-3);
        let Run { output, locked, .. } = run(&vec![0.0; microphone.len()], &microphone);
        assert!(!locked);
        let tail = SAMPLE_RATE;
        let ratio = 10.0 * (power(&output[tail..]) / power(&microphone[tail - BLOCK..microphone.len() - BLOCK])).log10();
        assert!(ratio.abs() < 0.1, "{ratio}");
    }

    #[test]
    fn never_amplifies_with_an_unrelated_reference() {
        let mut noise = Noise(11);
        let reference = noise.signal(6 * SAMPLE_RATE, 0.3);
        let microphone = noise.signal(6 * SAMPLE_RATE, 0.01);
        let output = run(&reference, &microphone).output;
        let segment = SAMPLE_RATE / 4;
        for start in (SAMPLE_RATE..output.len() - segment).step_by(segment) {
            let excess = 10.0 * (power(&output[start..start + segment]) / power(&microphone[start - BLOCK..start + segment - BLOCK])).log10();
            assert!(excess < 0.5, "{start}: {excess}");
        }
    }

    fn echo(reference: &[f32], delays: &[(usize, usize)]) -> Vec<f32> {
        (0..reference.len())
            .map(|index| {
                let delay = delays.iter().rev().find(|(from, _)| index >= *from).map_or(0, |&(_, delay)| delay);
                if index >= delay {
                    0.5 * reference[index - delay]
                } else {
                    0.0
                }
            })
            .collect()
    }

    #[test]
    fn the_delay_estimator_follows_a_jump() {
        let mut noise = Noise(3);
        let reference = noise.bursts(8 * SAMPLE_RATE, 0.1);
        let microphone: Vec<f32> = echo(&reference, &[(0, 400), (4 * SAMPLE_RATE, 1040)]).iter().map(|&value| value + noise.next() * 1e-4).collect();
        let mut estimator = DelayEstimator::new();
        let mut lags = Vec::new();
        for (block, (reference, microphone)) in blocks(&reference, &microphone).enumerate() {
            if let Some(lag) = estimator.push(reference, microphone) {
                lags.push((block * BLOCK, lag));
            }
        }
        assert_eq!(lags.len(), 2, "{lags:?}");
        assert_eq!(lags[0].1, 400);
        assert_eq!(lags[1].1, 1040);
        assert!(lags[0].0 < 3 * SAMPLE_RATE && (4 * SAMPLE_RATE..6 * SAMPLE_RATE).contains(&lags[1].0), "{lags:?}");
    }

    #[test]
    fn the_linear_only_canceller_keeps_the_linear_output_and_skips_the_suppressor() {
        let mut noise = Noise(5);
        let reference = noise.bursts(6 * SAMPLE_RATE, 0.1);
        let microphone: Vec<f32> = echo(&reference, &[(0, 400)]).iter().map(|&value| value + noise.next() * 1e-4).collect();
        let full = run(&reference, &microphone);
        let mut only = Canceller::linear_only();
        let (mut output, mut linear): (Vec<f32>, Vec<f32>) = (Vec::new(), Vec::new());
        for (reference, microphone) in blocks(&reference, &microphone) {
            output.extend(only.process(reference, microphone));
            linear.extend(only.linear());
        }
        assert_eq!(linear, full.linear);
        assert_eq!(output, linear);
        assert_ne!(full.output, full.linear);
        assert!(only.locked());
    }

    #[test]
    fn rejects_a_lag_at_the_lower_edge() {
        let mut noise = Noise(5);
        let reference = noise.bursts(4 * SAMPLE_RATE, 0.1);
        let microphone = echo(&reference, &[(0, 4)]);
        let mut estimator = DelayEstimator::new();
        let locked = blocks(&reference, &microphone).any(|(reference, microphone)| estimator.push(reference, microphone).is_some());
        assert!(!locked);
    }

    #[test]
    fn cancels_a_pure_delayed_echo() {
        let mut noise = Noise(9);
        let reference = noise.bursts(6 * SAMPLE_RATE, 0.1);
        let microphone: Vec<f32> = echo(&reference, &[(0, 600)]).iter().map(|&value| value + noise.next() * 1e-5).collect();
        let Run { output, changes, .. } = run(&reference, &microphone);
        assert_eq!(changes.first().map(|change| (change.1, change.2)), Some((600, 568)));
        let tail = 4 * SAMPLE_RATE;
        let reduction = 10.0 * (power(&microphone[tail - BLOCK..output.len() - BLOCK]) / power(&output[tail..])).log10();
        assert!(reduction > 30.0, "{reduction}");
    }

    fn syllables(noise: &mut Noise, samples: usize, amplitude: f32) -> Vec<f32> {
        let mut signal = vec![0.0; samples];
        let mut start = 0;
        while start < samples {
            let length = 2400 + (noise.next().abs() * 2400.0) as usize;
            for index in 0..length.min(samples - start) {
                let shape = (std::f32::consts::PI * index as f32 / length as f32).sin();
                signal[start + index] = noise.next() * amplitude * shape;
            }
            start += length + 800 + (noise.next().abs() * 1600.0) as usize;
        }
        signal
    }

    fn chords(noise: &mut Noise, samples: usize, amplitude: f32) -> Vec<f32> {
        let chord = SAMPLE_RATE / 2;
        let mut phases = [0.0f64; 3];
        let mut frequencies = [0.0f64; 3];
        let mut output = Vec::with_capacity(samples);
        for index in 0..samples {
            if index % chord == 0 {
                for frequency in frequencies.iter_mut() {
                    *frequency = 110.0 * 2f64.powf(2.5 * (noise.next() as f64 + 1.0) / 2.0);
                }
            }
            let mut sample = 0.0;
            for (phase, frequency) in phases.iter_mut().zip(frequencies) {
                *phase += 2.0 * std::f64::consts::PI * frequency / SAMPLE_RATE as f64;
                for harmonic in (1..=6).filter(|&harmonic| frequency * harmonic as f64 <= 7000.0) {
                    sample += (*phase * harmonic as f64).sin() / harmonic as f64;
                }
            }
            output.push(amplitude * sample as f32 + 0.01 * amplitude * noise.next());
        }
        output
    }

    fn room(reference: &[f32], lag: usize, noise: &mut Noise) -> Vec<f32> {
        let response: Vec<f32> = (0..400).map(|tap| if tap == 0 { 1.0 } else { 0.05 * noise.next() * (-(tap as f32) / 60.0).exp() }).collect();
        (0..reference.len())
            .map(|index| {
                let taps = (index + 1).saturating_sub(lag).min(response.len());
                let echo: f32 = response[..taps].iter().enumerate().map(|(tap, weight)| weight * reference[index - lag - tap]).sum();
                0.5 * echo + noise.next() * 1e-4
            })
            .collect()
    }

    struct Locks {
        changes: Vec<(u64, usize, bool, bool)>,
        linear: Vec<f32>,
        microphone: Vec<f32>,
    }

    fn locks(lags: &[(usize, usize)], seconds: usize, seed: u64) -> Locks {
        let mut noise = Noise(seed);
        let mut reference = vec![0.0; SAMPLE_RATE];
        reference.extend(syllables(&mut noise, seconds * SAMPLE_RATE, 0.1));
        let echoes: Vec<Vec<f32>> = lags.iter().map(|&(_, lag)| room(&reference, lag, &mut noise)).collect();
        let microphone: Vec<f32> = (0..reference.len()).map(|index| echoes[lags.iter().rposition(|&(from, _)| index >= from).unwrap_or(0)][index]).collect();
        let mut canceller = Canceller::new(Preset::Balanced);
        let mut result = Locks { changes: Vec::new(), linear: Vec::new(), microphone: microphone.clone() };
        for (reference, microphone) in blocks(&reference, &microphone) {
            let adapted = canceller.mdf.adapted();
            canceller.process(reference, microphone);
            result.linear.extend(canceller.linear());
            if let Some(change) = canceller.last_change().filter(|change| change.0 == canceller.blocks) {
                result.changes.push((change.0, change.1, adapted, canceller.mdf.adapted()));
            }
        }
        result
    }

    #[test]
    fn reconverges_quickly_after_a_first_lock_beyond_the_filter() {
        for lag in [772, 780, 900, 1300, 2400] {
            let Locks { changes, linear, microphone } = locks(&[(0, lag)], 3, 17 + lag as u64);
            let &(block, locked, adapted_before, adapted_after) = changes.first().expect("locks");
            assert_eq!(locked, lag, "lag {lag}");
            assert!(adapted_before && !adapted_after, "lag {lag}: adapted {adapted_before} before and {adapted_after} after the lock");
            let lock = block as usize * BLOCK;
            let window = lock + SAMPLE_RATE / 4..lock + 3 * SAMPLE_RATE / 4;
            let reduction = 10.0 * (power(&microphone[window.clone()]) / power(&linear[window])).log10();
            eprintln!("lag {lag}: lock at {:.2} s, linear ERLE {reduction:.1} dB in 0.25-0.75 s after it", lock as f64 / SAMPLE_RATE as f64);
            assert!(reduction > 7.5, "lag {lag}: {reduction}");
        }
    }

    #[test]
    fn keeps_the_filter_on_a_first_lock_inside_it_and_on_a_later_lock() {
        for lag in [400, 764, 768] {
            let changes = locks(&[(0, lag)], 3, 17 + lag as u64).changes;
            assert!(matches!(changes.first(), Some(&(_, locked, true, true)) if locked == lag), "lag {lag}: {changes:?}");
        }
        let changes = locks(&[(0, 400), (5 * SAMPLE_RATE, 1300)], 7, 23).changes;
        assert!(changes.len() >= 2 && changes[1..].iter().all(|&(_, _, before, after)| before && after), "{changes:?}");
    }

    fn idle(noise: &mut Noise, samples: usize) -> Vec<f32> {
        (0..samples).map(|_| (noise.next() * 3.0).round() / 32768.0).collect()
    }

    struct Quiet {
        lead_s: f64,
        at_s: f64,
        blocks: usize,
        scale: f32,
    }

    fn music_between_idle(quiet: &Quiet) -> (f64, f64, f64) {
        let mut noise = Noise(17);
        let lead = (quiet.lead_s * SAMPLE_RATE as f64) as usize;
        let mut reference = idle(&mut noise, lead);
        reference.extend(chords(&mut noise, 12 * SAMPLE_RATE, 0.05));
        reference.extend(idle(&mut noise, 4 * SAMPLE_RATE));
        let at = (quiet.at_s * SAMPLE_RATE as f64) as usize;
        let quiet_samples: Vec<f32> = idle(&mut noise, quiet.blocks * BLOCK).iter().map(|value| value * quiet.scale).collect();
        reference[at..at + quiet.blocks * BLOCK].copy_from_slice(&quiet_samples);
        let microphone = room(&reference, 600, &mut noise);
        let mut canceller = Canceller::new(Preset::Balanced);
        let mut linear = Vec::new();
        let (mut playing, mut after) = (Vec::new(), Vec::new());
        for (index, (reference, microphone)) in blocks(&reference, &microphone).enumerate() {
            canceller.process(reference, microphone);
            linear.extend(canceller.linear());
            let seconds = (index * BLOCK) as f64 / SAMPLE_RATE as f64 - quiet.lead_s;
            if (3.5..12.0).contains(&seconds) {
                playing.push(canceller.mdf.reference_active());
            } else if seconds >= 13.0 {
                after.push(canceller.mdf.reference_active());
            }
        }
        let share = |values: &[bool], active: bool| values.iter().filter(|&&value| value == active).count() as f64 / values.len() as f64;
        (share(&playing, true), share(&after, false), erle(&microphone[..linear.len()], &linear, 0, (quiet.lead_s + 7.5, quiet.lead_s + 11.5)))
    }

    #[test]
    fn keeps_adapting_through_continuous_music() {
        let cases = [
            Quiet { lead_s: 0.5, at_s: 6.5, blocks: 2, scale: 0.0 },
            Quiet { lead_s: 0.5, at_s: 6.5, blocks: 2, scale: 0.3 },
            Quiet { lead_s: 0.5, at_s: 6.5, blocks: 3, scale: 0.0 },
            Quiet { lead_s: 0.5, at_s: 6.5, blocks: 8, scale: 0.0 },
            Quiet { lead_s: 0.5, at_s: 6.5, blocks: 8, scale: 0.3 },
            Quiet { lead_s: 0.3, at_s: 6.3, blocks: 8, scale: 0.3 },
            Quiet { lead_s: 2.0, at_s: 1.0, blocks: 2, scale: 0.1 },
        ];
        for quiet in &cases {
            let (active, inactive_after, reduction) = music_between_idle(quiet);
            let case = format!("{} reference blocks at {} s scaled {} after {} s of idle", quiet.blocks, quiet.at_s, quiet.scale, quiet.lead_s);
            assert!(active >= 0.95, "{case}: reference active in {active} of the music");
            assert!(inactive_after >= 0.9, "{case}: reference inactive in {inactive_after} of the idle after it");
            assert!(reduction >= 24.0, "{case}: {reduction}");
        }
    }

    fn activity(reference: &[f32]) -> Vec<bool> {
        let mut noise = Noise(23);
        let microphone = room(reference, 600, &mut noise);
        let mut canceller = Canceller::new(Preset::Balanced);
        blocks(reference, &microphone)
            .map(|(reference, microphone)| {
                canceller.process(reference, microphone);
                canceller.mdf.reference_active()
            })
            .collect()
    }

    fn music_with_dropout(noise: &mut Noise, at_s: f64, quiet: Vec<f32>, idle_s: usize) -> Vec<f32> {
        let mut reference = idle(noise, SAMPLE_RATE / 2);
        let mut music = chords(noise, 12 * SAMPLE_RATE, 0.05);
        let at = (at_s * SAMPLE_RATE as f64) as usize;
        music[at..at + quiet.len()].copy_from_slice(&quiet);
        reference.extend(music);
        reference.extend(idle(noise, idle_s * SAMPLE_RATE));
        reference
    }

    #[test]
    fn the_floor_gate_lets_go_of_idle_noise() {
        let mut noise = Noise(19);
        let second = SAMPLE_RATE;
        let quiet_idle = |noise: &mut Noise, samples: usize, scale: f32| idle(noise, samples).iter().map(|value| value * scale).collect::<Vec<f32>>();
        let zero_short = music_with_dropout(&mut noise, 6.0, vec![0.0; 3 * second / 2], 6);
        let quiet = quiet_idle(&mut noise, 3 * second, 0.316);
        let quiet_dropout = music_with_dropout(&mut noise, 4.0, quiet, 6);
        let mut idle_dip = idle(&mut noise, 2 * second);
        idle_dip.extend(quiet_idle(&mut noise, 2 * second, 0.316));
        idle_dip.extend(idle(&mut noise, 6 * second));
        let mut partial = vec![0.0; 2 * 64 * BLOCK];
        let first = idle(&mut noise, BLOCK);
        partial.extend((0..BLOCK).map(|index| if index % 16 == 0 { first[index].max(1.0 / 32768.0) } else { 0.0 }));
        partial.extend(idle(&mut noise, 6 * second));
        let cases = [
            ("music with 1.5 s of digital zero", zero_short),
            ("music with 3 s of idle 10 dB lower", quiet_dropout),
            ("idle 10 dB lower for 2 s", idle_dip),
            ("a first block with 8 non-zero samples", partial),
        ];
        let tail = 2 * second / BLOCK;
        let latched: Vec<String> = cases
            .iter()
            .filter_map(|(case, reference)| {
                let active = activity(reference);
                let last = &active[active.len() - tail..];
                let inactive = last.iter().filter(|&&value| !value).count() as f64 / last.len() as f64;
                (inactive < 0.95).then(|| format!("{case}: reference inactive in {inactive} of the last 2 s"))
            })
            .collect();
        assert!(latched.is_empty(), "{latched:#?}");
    }

    #[test]
    #[ignore]
    fn time_per_block() {
        let mut noise = Noise(13);
        let reference = noise.bursts(20 * SAMPLE_RATE, 0.1);
        let microphone: Vec<f32> = echo(&reference, &[(0, 600)]).iter().map(|&value| value + noise.next() * 1e-3).collect();
        let start = Instant::now();
        let output = run(&reference, &microphone).output;
        let blocks = output.len() / BLOCK;
        let elapsed = start.elapsed().as_secs_f64();
        eprintln!("{blocks} blocks, {:.1} us per block, {:.2} % of real time", elapsed * 1e6 / blocks as f64, 100.0 * elapsed / (output.len() as f64 / SAMPLE_RATE as f64));
    }
}
