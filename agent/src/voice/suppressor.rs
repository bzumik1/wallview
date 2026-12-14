use num_complex::Complex;

use super::aec::fft::Fft;

pub const FRAME: usize = 256;
pub const HOP: usize = FRAME / 2;
const BINS: usize = FRAME / 2 + 1;
const SOURCES: usize = 2;
const PLAIN: usize = 0;
const WARM_UP: usize = 16;
const SNAPSHOT_EVERY: usize = 8;
const SNAPSHOTS: usize = 3;
const NOISE_RISE: f32 = 0.0005;
const NOISE_FALL: f32 = 0.02;
const NOISE_MARGIN: f32 = 3.0;
const SMOOTHING: f32 = 0.98;
const GAIN_FLOOR: f32 = 0.1;
const POWER_FLOOR: f32 = 1e-9;
const SILENCE_POWER: f32 = POWER_FLOOR * BINS as f32;
const INVERSE_SCALE: f32 = 1.0 / FRAME as f32;

struct Estimate {
    noise: Vec<f32>,
    learned: usize,
}

impl Estimate {
    fn new() -> Self {
        Estimate { noise: vec![0.0; BINS], learned: 0 }
    }

    fn keep(&mut self, noise: &[f32], learned: usize) {
        self.noise.copy_from_slice(noise);
        self.learned = learned;
    }

    fn copy_from(&mut self, other: &Estimate) {
        self.noise.copy_from_slice(&other.noise);
        self.learned = other.learned;
    }

    fn clear(&mut self) {
        self.noise.fill(0.0);
        self.learned = 0;
    }
}

pub struct Suppressor {
    fft: Fft<f32>,
    window: Vec<f32>,
    input: Vec<f32>,
    fill: usize,
    noise: [Vec<f32>; SOURCES],
    learned: [usize; SOURCES],
    source: usize,
    since_switch: usize,
    playing: bool,
    was_playing: bool,
    snapshots: [Estimate; SNAPSHOTS],
    since_snapshot: usize,
    #[cfg(test)]
    restores: Vec<usize>,
    gain: Vec<f32>,
    fresh: bool,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<f32>,
    overlap: Vec<f32>,
    block: Vec<f32>,
}

impl Suppressor {
    pub fn new() -> Self {
        let window = (0..FRAME).map(|index| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * index as f64 / FRAME as f64).cos()).sqrt() as f32).collect();
        Suppressor {
            fft: Fft::new(FRAME),
            window,
            input: vec![0.0; FRAME],
            fill: 0,
            noise: [vec![0.0; BINS], vec![0.0; BINS]],
            learned: [0; SOURCES],
            source: PLAIN,
            since_switch: 0,
            playing: false,
            was_playing: false,
            snapshots: std::array::from_fn(|_| Estimate::new()),
            since_snapshot: 0,
            #[cfg(test)]
            restores: Vec::new(),
            gain: vec![1.0; BINS],
            fresh: true,
            spectrum: vec![Complex::default(); BINS],
            scratch: vec![0.0; FRAME],
            overlap: vec![0.0; HOP],
            block: vec![0.0; HOP],
        }
    }

    pub fn reset(&mut self) {
        self.fill = 0;
        self.learned = [0; SOURCES];
        self.source = PLAIN;
        self.since_switch = 0;
        self.was_playing = false;
        self.since_snapshot = 0;
        for snapshot in &mut self.snapshots {
            snapshot.clear();
        }
        for noise in &mut self.noise {
            noise.fill(0.0);
        }
        self.gain.fill(1.0);
        self.overlap.fill(0.0);
        self.fresh = true;
    }

    pub fn select(&mut self, source: usize) {
        let source = source.min(SOURCES - 1);
        if source != self.source {
            self.source = source;
            self.since_switch = 0;
        }
    }

    pub fn playback(&mut self, playing: bool) {
        self.playing = playing;
    }

    #[cfg(test)]
    pub fn source(&self) -> usize {
        self.source
    }

    #[cfg(test)]
    pub fn restores(&self) -> &[usize] {
        &self.restores
    }

    #[cfg(test)]
    pub fn playing(&self) -> bool {
        self.playing
    }

    #[cfg(test)]
    pub fn estimate(&self, source: usize) -> &[f32] {
        &self.noise[source]
    }

    pub fn pending(&self) -> &[f32] {
        &self.input[..self.fill]
    }

    pub fn run(&mut self, sample: f32) -> Option<&[f32]> {
        self.input[self.fill] = if sample.is_finite() { sample } else { 0.0 };
        self.fill += 1;
        self.since_switch = (self.since_switch + 1).min(FRAME);
        if self.fill < FRAME {
            return None;
        }
        self.process();
        self.input.copy_within(HOP.., 0);
        self.fill = HOP;
        Some(&self.block)
    }

    fn process(&mut self) {
        for ((scratch, &sample), &window) in self.scratch.iter_mut().zip(&self.input).zip(&self.window) {
            *scratch = sample * window;
        }
        self.fft.forward(&self.scratch, &mut self.spectrum);
        let source = self.source;
        if self.playing && !self.was_playing {
            #[cfg(test)]
            self.restores.push(self.since_snapshot);
            let oldest = SNAPSHOTS - 1;
            self.noise[PLAIN].copy_from_slice(&self.snapshots[oldest].noise);
            self.learned[PLAIN] = self.snapshots[oldest].learned;
            let (kept, rest) = self.snapshots.split_at_mut(oldest);
            for snapshot in kept {
                snapshot.copy_from(&rest[0]);
            }
            self.since_snapshot = 0;
        }
        self.was_playing = self.playing;
        let silent = self.spectrum.iter().map(|bin| bin.norm_sqr()).sum::<f32>() < SILENCE_POWER;
        let learning = !silent && self.since_switch >= FRAME && !(self.playing && source == PLAIN);
        let learned = self.learned[source];
        if learning || learned > 0 {
            for ((bin, noise), gain) in self.spectrum.iter_mut().zip(&mut self.noise[source]).zip(&mut self.gain) {
                let power = bin.norm_sqr();
                if learning {
                    let estimate = if learned == 0 {
                        power
                    } else if learned < WARM_UP {
                        *noise + (power - *noise) / (learned + 1) as f32
                    } else {
                        let rate = if power < NOISE_MARGIN * *noise { NOISE_FALL } else { NOISE_RISE };
                        *noise + rate * (power - *noise)
                    };
                    *noise = estimate.max(POWER_FLOOR);
                }
                let ratio = power / *noise;
                let prior = SMOOTHING * *gain * *gain * ratio + (1.0 - SMOOTHING) * (ratio - 1.0).max(0.0);
                *gain = (prior / (1.0 + prior)).max(GAIN_FLOOR);
                *bin *= *gain;
            }
            self.learned[source] = (learned + usize::from(learning)).min(WARM_UP);
        }
        if learning && source == PLAIN {
            self.since_snapshot += 1;
            if self.since_snapshot == SNAPSHOT_EVERY {
                for index in (1..SNAPSHOTS).rev() {
                    let (newer, older) = self.snapshots.split_at_mut(index);
                    older[0].copy_from(&newer[index - 1]);
                }
                self.snapshots[0].keep(&self.noise[PLAIN], self.learned[PLAIN]);
                self.since_snapshot = 0;
            }
        }
        self.fft.inverse(&self.spectrum, &mut self.scratch);
        for (index, output) in self.block.iter_mut().enumerate() {
            *output = self.overlap[index] + self.scratch[index] * self.window[index] * INVERSE_SCALE;
            self.overlap[index] = self.scratch[HOP + index] * self.window[HOP + index] * INVERSE_SCALE;
        }
        if self.fresh {
            for ((output, &window), &sample) in self.block.iter_mut().zip(&self.window).zip(&self.input) {
                *output += (1.0 - window * window) * sample;
            }
            self.fresh = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOLDEN: &str = include_str!("../../tests/data/suppressor/golden.txt");
    const GOLDEN_TOLERANCE: f32 = 1e-6;
    const GOLDEN_LENGTH: usize = 12_288;
    const GOLDEN_LEADING_SILENCE: usize = 300;
    const GOLDEN_TRAILING_SILENCE: usize = 11_800;
    const GOLDEN_BURSTS: [(usize, usize, usize); 2] = [(2900, 3300, 37), (5800, 6300, 37)];
    const GOLDEN_MUSICS: [(usize, usize, usize); 2] = [(8500, 9400, 53), (10_600, 11_200, 53)];
    const GOLDEN_SECOND_SOURCES: [std::ops::Range<usize>; 2] = [3600..6400, 8800..9400];
    const GOLDEN_PLAYBACKS: [std::ops::Range<usize>; 2] = [8600..9600, 10_700..11_300];

    fn golden_source(index: usize) -> usize {
        usize::from(GOLDEN_SECOND_SOURCES.iter().any(|range| range.contains(&index)))
    }

    fn golden_playing(index: usize) -> bool {
        GOLDEN_PLAYBACKS.iter().any(|range| range.contains(&index))
    }

    fn sawtooth(index: usize, period: usize) -> f64 {
        ((index % period) as f64 - (period / 2) as f64) / (period / 2) as f64
    }

    fn golden_input() -> Vec<f32> {
        let mut state = 12345u32;
        (0..GOLDEN_LENGTH)
            .map(|index| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let mut value = f64::from((state >> 16) as u16 as i16) / 32768.0 * 0.01;
                for (begin, end, period) in GOLDEN_BURSTS {
                    if (begin..end).contains(&index) {
                        value += 0.2 * sawtooth(index, period);
                    }
                }
                for (begin, end, period) in GOLDEN_MUSICS {
                    if (begin..end).contains(&index) {
                        value += 0.3 * sawtooth(index, period);
                    }
                }
                if !(GOLDEN_LEADING_SILENCE..GOLDEN_TRAILING_SILENCE).contains(&index) {
                    value = 0.0;
                }
                value as f32
            })
            .collect()
    }

    fn run_all(suppressor: &mut Suppressor, input: &[f32]) -> Vec<f32> {
        input.iter().filter_map(|&sample| suppressor.run(sample).map(<[f32]>::to_vec)).flatten().collect()
    }

    fn noise(count: usize, amplitude: f32, seed: u32) -> Vec<f32> {
        let mut state = seed;
        (0..count)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                f32::from((state >> 16) as u16 as i16) / 32768.0 * amplitude
            })
            .collect()
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn matches_the_python_reference_on_a_golden_vector() {
        let expected: Vec<f32> = GOLDEN.lines().map(|line| line.parse().unwrap()).collect();
        let mut suppressor = Suppressor::new();
        let mut output = Vec::new();
        for (index, &sample) in golden_input().iter().enumerate() {
            suppressor.select(golden_source(index));
            suppressor.playback(golden_playing(index));
            if let Some(block) = suppressor.run(sample) {
                output.extend_from_slice(block);
            }
        }
        assert_eq!(output.len(), expected.len());
        assert_eq!(output.len(), (GOLDEN_LENGTH - FRAME) / HOP * HOP + HOP);
        let error = output.iter().zip(&expected).map(|(value, wanted)| (value - wanted).abs()).fold(0.0, f32::max);
        println!("largest error against the Python reference: {error:e}");
        assert!(error < GOLDEN_TOLERANCE, "{error}");
    }

    #[test]
    fn delivers_a_hop_after_every_hop_once_a_frame_has_arrived() {
        let mut suppressor = Suppressor::new();
        let ready: Vec<usize> = (0..FRAME + 3 * HOP).filter(|_| suppressor.run(0.1).is_some()).collect();
        assert_eq!(ready, [FRAME - 1, FRAME - 1 + HOP, FRAME - 1 + 2 * HOP, FRAME - 1 + 3 * HOP]);
    }

    #[test]
    fn a_reset_forgets_the_past() {
        let mut used = Suppressor::new();
        run_all(&mut used, &noise(6000, 0.3, 1));
        used.reset();
        let quiet = noise(3000, 0.01, 2);
        assert_eq!(run_all(&mut used, &quiet), run_all(&mut Suppressor::new(), &quiet));
    }

    #[test]
    fn takes_steady_noise_down_and_keeps_a_burst() {
        let mut input = noise(16_000, 0.01, 3);
        let burst: Vec<f32> = (0..4000).map(|index| 0.2 * (index as f32 * 0.3).sin()).collect();
        input.extend(burst.iter().zip(noise(4000, 0.01, 4)).map(|(tone, floor)| tone + floor));
        let output = run_all(&mut Suppressor::new(), &input);
        let (before, during) = (rms(&output[8000..16_000]) / rms(&input[8000..16_000]), rms(&output[17_000..19_000]) / rms(&input[17_000..19_000]));
        assert!(before < 0.3, "{before}");
        assert!(during > 0.9, "{during}");
    }

    #[test]
    fn silence_full_scale_and_broken_samples_stay_finite() {
        let mut suppressor = Suppressor::new();
        let mut input = vec![0.0; 20_000];
        input.extend((0..4000).map(|index| if index % 2 == 0 { 1.0 } else { -1.0 }));
        input.extend((0..4000).map(|index| if (index / 32) % 2 == 0 { 1.0 } else { -1.0 }));
        input.extend(vec![0.0; 4000]);
        input.extend([1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0]);
        input.extend(vec![0.0; 2000]);
        input.extend(noise(4000, 1.0, 5));
        let output = run_all(&mut suppressor, &input);
        assert!(output.iter().all(|sample| sample.is_finite() && sample.abs() < 2.0), "{:?}", output.iter().find(|sample| !sample.is_finite() || sample.abs() >= 2.0));
        assert!(output[..20_000 - FRAME].iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn digital_silence_leaves_the_noise_estimate_alone() {
        let room = noise(24_000, 0.01, 7);
        let mut control = room.clone();
        control.extend(noise(8000, 0.01, 8));
        let mut paused = room;
        paused.extend(vec![0.0; 80_000]);
        paused.extend(noise(8000, 0.01, 8));
        let tail = |input: &[f32]| {
            let output = run_all(&mut Suppressor::new(), input);
            rms(&output[output.len() - 4000..]) / rms(&input[input.len() - 4000..])
        };
        let (kept, wanted) = (tail(&paused), tail(&control));
        assert!((kept - wanted).abs() < 0.1 * wanted, "{kept} {wanted}");
    }

    #[test]
    fn leading_silence_does_not_seed_the_noise_estimate() {
        let room = noise(24_000, 0.01, 9);
        let mut delayed = vec![0.0; 40_180];
        delayed.extend(&room);
        let tail = |input: &[f32]| {
            let output = run_all(&mut Suppressor::new(), input);
            rms(&output[output.len() - 4000..]) / rms(&input[input.len() - 4000..])
        };
        let (after_silence, plain) = (tail(&delayed), tail(&room));
        assert!(after_silence < 1.5 * plain, "{after_silence} {plain}");
    }

    #[test]
    fn a_source_keeps_its_own_noise_estimate() {
        let quiet = noise(32_000, 0.01, 10);
        let loud = noise(32_000, 0.4, 11);
        let mut after = noise(1000, 0.01, 12);
        let tone: Vec<f32> = (0..4000).map(|index| 0.008 * (index as f32 * 0.3).sin()).collect();
        after.extend(tone.iter().zip(noise(4000, 0.01, 13)).map(|(tone, floor)| tone + floor));
        let run = |separate: bool| {
            let mut suppressor = Suppressor::new();
            let mut output = Vec::new();
            for (source, part) in [(0, &quiet), (1, &loud), (0, &after)] {
                suppressor.select(if separate { source } else { 0 });
                output.extend(run_all(&mut suppressor, part));
            }
            let start = output.len() - 2000;
            rms(&output[start..]) / rms(&after[after.len() - 2000..])
        };
        let (separate, shared) = (run(true), run(false));
        assert!(separate > 0.5 && separate > 1.5 * shared, "{separate} {shared}");
    }

    fn tone_kept(suppressor: &mut Suppressor, stretches: &[(usize, &[f32])], tone: &[f32]) -> f32 {
        let mut output = Vec::new();
        for &(source, part) in stretches {
            suppressor.select(source);
            output.extend(run_all(suppressor, part));
        }
        let start = output.len() - 2000;
        rms(&output[start..]) / rms(&tone[tone.len() - 2000..])
    }

    fn weak_tone_in_room(count: usize, seed: u32) -> (Vec<f32>, Vec<f32>) {
        let tone: Vec<f32> = (0..count).map(|index| 0.008 * (index as f32 * 0.3).sin()).collect();
        let heard: Vec<f32> = tone.iter().zip(noise(count, 0.01, seed)).map(|(tone, floor)| tone + floor).collect();
        (tone, heard)
    }

    #[test]
    fn a_frame_across_a_switch_does_not_seed_the_other_estimate() {
        let room = noise(16_000, 0.01, 15);
        let music = noise(1000, 0.4, 16);
        let (tone, speech) = weak_tone_in_room(4000, 17);
        let heard: Vec<f32> = noise(8000, 0.01, 24).into_iter().chain(speech).collect();
        let clean = tone_kept(&mut Suppressor::new(), &[(0, &room), (1, &heard)], &tone);
        let across = tone_kept(&mut Suppressor::new(), &[(0, &room), (0, &music[..777]), (1, &heard)], &tone);
        assert!(clean > 0.5, "{clean}");
        assert!(across > 0.8 * clean, "{across} {clean}");
    }

    #[test]
    fn the_plain_estimate_does_not_learn_while_the_speaker_plays() {
        let room = noise(16_000, 0.01, 18);
        let music = noise(24_000, 0.4, 19);
        let (tone, heard) = weak_tone_in_room(8000, 20);
        let run = |frozen: bool| {
            let mut suppressor = Suppressor::new();
            suppressor.select(0);
            let mut output = run_all(&mut suppressor, &room);
            suppressor.playback(frozen);
            output.extend(run_all(&mut suppressor, &music));
            suppressor.playback(false);
            output.extend(run_all(&mut suppressor, &heard));
            rms(&output[output.len() - 2000..]) / rms(&tone[tone.len() - 2000..])
        };
        let (frozen, learning) = (run(true), run(false));
        assert!(frozen > 0.5 && frozen > 1.5 * learning, "{frozen} {learning}");
    }

    #[test]
    fn the_linear_estimate_still_learns_while_the_speaker_plays() {
        let residual = noise(32_000, 0.4, 21);
        let mut suppressor = Suppressor::new();
        suppressor.select(1);
        suppressor.playback(true);
        let output = run_all(&mut suppressor, &residual);
        assert!(rms(&output[16_000..]) < 0.3 * rms(&residual[16_000..]));
    }

    #[test]
    fn a_plain_stream_that_starts_during_playback_passes_until_it_has_an_estimate() {
        let music = noise(8000, 0.4, 22);
        let mut suppressor = Suppressor::new();
        suppressor.playback(true);
        let output = run_all(&mut suppressor, &music);
        let ratio = rms(&output[FRAME..]) / rms(&music[FRAME..]);
        assert!(ratio > 0.99 && ratio < 1.01, "{ratio}");
        suppressor.playback(false);
        let quiet = run_all(&mut suppressor, &noise(16_000, 0.01, 23));
        assert!(rms(&quiet[8000..]) < 0.3 * 0.01 / 3.0f32.sqrt());
    }

    #[test]
    fn the_first_samples_after_a_reset_are_not_faded_in() {
        let input = noise(2000, 0.05, 13);
        let mut suppressor = Suppressor::new();
        run_all(&mut suppressor, &noise(5000, 0.3, 14));
        suppressor.reset();
        let output = run_all(&mut suppressor, &input);
        assert!(output[..4].iter().zip(&input).all(|(value, sample)| (value - sample).abs() < 1e-3), "{:?}", &output[..4]);
        assert!(rms(&output[..HOP]) > 0.5 * rms(&input[..HOP]));
    }

    #[test]
    #[ignore = "timing, run with --release"]
    fn costs_a_small_part_of_real_time() {
        let input = noise(16_000 * 60, 0.05, 6);
        let mut suppressor = Suppressor::new();
        let mut frames = 0;
        let start = std::time::Instant::now();
        for &sample in &input {
            frames += usize::from(suppressor.run(sample).is_some());
        }
        let elapsed = start.elapsed();
        let per_hop = elapsed.as_secs_f64() / frames as f64;
        let real_time = elapsed.as_secs_f64() / 60.0;
        println!("{frames} hops, {:.2} us per hop, {:.3} % of real time", per_hop * 1e6, real_time * 100.0);
        assert!(real_time < 0.05);
    }

    #[test]
    #[ignore = "needs WALLVIEW_SUPPRESS_INPUT and WALLVIEW_SUPPRESS_OUTPUT"]
    fn writes_a_suppressed_recording() {
        let (Some(input), Some(output)) = (std::env::var_os("WALLVIEW_SUPPRESS_INPUT"), std::env::var_os("WALLVIEW_SUPPRESS_OUTPUT")) else {
            return;
        };
        let bytes = std::fs::read(input).unwrap();
        let samples: Vec<f32> = bytes.chunks_exact(4).map(|word| f32::from_le_bytes([word[0], word[1], word[2], word[3]])).collect();
        let mut suppressed = run_all(&mut Suppressor::new(), &samples);
        suppressed.resize(samples.len(), 0.0);
        std::fs::write(output, suppressed.iter().flat_map(|sample| sample.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
    }
}
