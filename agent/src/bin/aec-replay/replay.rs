use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use num_complex::Complex64;

use crate::voice::aec::fft::Fft;
use crate::voice::aec::{Preset, BLOCK};
use crate::voice::echo::{self, EchoPath, ReferenceConditioner, SharedLoopback, DECIMATION, DECIMATOR_TAPS, REFERENCE_CHANNELS, REFERENCE_RATE};
use crate::voice::microphone::{high_pass, Conditioner, CAPTURE_CHANNELS, CAPTURE_SAMPLE_BYTES, SAMPLE_RATE, SETTLE_SAMPLES};

pub const MICROPHONE_PERIOD: usize = 512;
pub const REFERENCE_PERIOD: usize = 1536;
pub const SEGMENT_SAMPLES: usize = SAMPLE_RATE as usize / 4;
pub const BANDS_HZ: [(f64, f64); 6] = [(300.0, 7000.0), (300.0, 500.0), (500.0, 1000.0), (1000.0, 2000.0), (2000.0, 4000.0), (4000.0, 7000.0)];
const REFERENCE_FRAME_BYTES: usize = REFERENCE_CHANNELS * 2;
const MICROPHONE_FRAME_BYTES: usize = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
const WELCH_SIZE: usize = 512;
const WELCH_HOP: usize = 256;
const ONSET_FRAME: usize = SAMPLE_RATE as usize / 200;
const ONSET_SPAN: usize = 12;
const ONSET_SUSTAIN: usize = 8;
const ONSET_BELOW_PEAK_DB: f64 = 35.0;
const ONSET_OVER_NOISE_DB: f64 = 6.0;
const ONSET_NOISE_QUANTILE: f64 = 0.01;
const ONSET_RUN: usize = 3;
const FULL_SCALE: f64 = 32768.0;

pub struct Stream {
    pub data: Vec<u8>,
    pub start_s: f64,
}

pub struct Input {
    pub microphone: Vec<u8>,
    pub references: Vec<Stream>,
    pub microphone_period: usize,
    pub reference_period: usize,
}

#[derive(Debug, PartialEq)]
pub struct Change {
    pub time_s: f64,
    pub lag: usize,
    pub delay: usize,
}

pub struct Replay {
    pub microphone: Vec<i16>,
    pub output: Vec<i16>,
    pub linear: Vec<f32>,
    pub changes: Vec<Change>,
    pub resyncs: Vec<f64>,
    pub blocks: usize,
    pub processing: Duration,
    pub slowest_block: Duration,
}

enum Event {
    Reference { stream: usize, chunk: usize },
    Microphone { chunk: usize },
}

fn schedule(input: &Input) -> Vec<(f64, Event)> {
    let mut events = Vec::new();
    let microphone_bytes = input.microphone_period * MICROPHONE_FRAME_BYTES;
    for chunk in 0..input.microphone.len().div_ceil(microphone_bytes) {
        events.push(((chunk + 1) as f64 * input.microphone_period as f64 / SAMPLE_RATE as f64, Event::Microphone { chunk }));
    }
    let reference_bytes = input.reference_period * REFERENCE_FRAME_BYTES;
    for (stream, reference) in input.references.iter().enumerate() {
        for chunk in 0..reference.data.len().div_ceil(reference_bytes) {
            let time = reference.start_s + (chunk + 1) as f64 * input.reference_period as f64 / REFERENCE_RATE as f64;
            events.push((time, Event::Reference { stream, chunk }));
        }
    }
    events.sort_by(|a, b| {
        let rank = |event: &Event| matches!(event, Event::Microphone { .. }) as u8;
        a.0.total_cmp(&b.0).then(rank(&a.1).cmp(&rank(&b.1)))
    });
    events
}

fn samples(chunks: Vec<Vec<u8>>, target: &mut Vec<i16>) {
    for chunk in chunks {
        target.extend(chunk.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])));
    }
}

pub fn run(input: &Input, preset: Preset) -> Replay {
    let loopback = SharedLoopback::default();
    let microphone_overrun = Arc::new(AtomicBool::new(false));
    let reference_overrun = Arc::new(AtomicBool::new(false));
    let mut path = EchoPath::new(preset, loopback.clone(), vec![microphone_overrun, reference_overrun.clone()]);
    path.record_linear();
    let mut cancelling = Conditioner::with_echo(path);
    let mut plain = Conditioner::new();
    let mut reference = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
    let mut replay = Replay {
        microphone: Vec::new(),
        output: Vec::new(),
        linear: Vec::new(),
        changes: Vec::new(),
        resyncs: Vec::new(),
        blocks: 0,
        processing: Duration::ZERO,
        slowest_block: Duration::ZERO,
    };
    let mut frames = 0;
    let mut last_change = None;
    let mut resyncs = 0;
    let microphone_bytes = input.microphone_period * MICROPHONE_FRAME_BYTES;
    let reference_bytes = input.reference_period * REFERENCE_FRAME_BYTES;
    for (time, event) in schedule(input) {
        match event {
            Event::Reference { stream, chunk } => {
                if stream > 0 && chunk == 0 {
                    reference_overrun.store(true, Ordering::SeqCst);
                }
                let data = &input.references[stream].data;
                let end = ((chunk + 1) * reference_bytes).min(data.len() / REFERENCE_FRAME_BYTES * REFERENCE_FRAME_BYTES);
                if chunk * reference_bytes < end {
                    echo::deliver(&mut reference, &data[chunk * reference_bytes..end], &loopback);
                }
            }
            Event::Microphone { chunk } => {
                let end = ((chunk + 1) * microphone_bytes).min(input.microphone.len() / MICROPHONE_FRAME_BYTES * MICROPHONE_FRAME_BYTES);
                if chunk * microphone_bytes >= end {
                    continue;
                }
                let bytes = &input.microphone[chunk * microphone_bytes..end];
                frames += bytes.len() / MICROPHONE_FRAME_BYTES;
                samples(plain.push(bytes, 0), &mut replay.microphone);
                let started = Instant::now();
                let delivered = cancelling.push(bytes, 0);
                let elapsed = started.elapsed();
                samples(delivered, &mut replay.output);
                let Some(path) = cancelling.echo_mut() else {
                    continue;
                };
                let linear = path.take_linear();
                let blocks = linear.len() / BLOCK;
                if blocks > 0 {
                    replay.blocks += blocks;
                    replay.processing += elapsed;
                    replay.slowest_block = replay.slowest_block.max(elapsed / blocks as u32);
                    let end = frames.saturating_sub(SETTLE_SAMPLES) - path.queued();
                    let start = end - linear.len();
                    if replay.linear.len() < end {
                        replay.linear.resize(end, f32::NAN);
                    }
                    replay.linear[start..end].copy_from_slice(&linear);
                }
                if path.last_change() != last_change {
                    last_change = path.last_change();
                    if let Some((_, lag, delay)) = last_change {
                        replay.changes.push(Change { time_s: time, lag, delay });
                    }
                }
                if path.resyncs() != resyncs {
                    resyncs = path.resyncs();
                    replay.resyncs.push(time);
                }
            }
        }
    }
    replay
}

pub fn microphone_time(sample: usize) -> f64 {
    (SETTLE_SAMPLES + sample) as f64 / SAMPLE_RATE as f64
}

pub struct Spectrum {
    fft: Fft<f64>,
    window: Vec<f64>,
    spectrum: Vec<Complex64>,
}

impl Spectrum {
    pub fn new() -> Self {
        let window = (0..WELCH_SIZE).map(|index| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * index as f64 / WELCH_SIZE as f64).cos()).collect();
        Spectrum { fft: Fft::new(WELCH_SIZE), window, spectrum: vec![Complex64::default(); WELCH_SIZE / 2 + 1] }
    }

    pub fn bands(&mut self, segment: &[f64]) -> Vec<f64> {
        let mut power = vec![0.0; WELCH_SIZE / 2 + 1];
        let mut frames = 0;
        let mut start = 0;
        while start + WELCH_SIZE <= segment.len() {
            let frame: Vec<f64> = segment[start..start + WELCH_SIZE].iter().zip(&self.window).map(|(sample, weight)| sample * weight).collect();
            self.fft.forward(&frame, &mut self.spectrum);
            for (total, bin) in power.iter_mut().zip(&self.spectrum) {
                *total += bin.norm_sqr();
            }
            frames += 1;
            start += WELCH_HOP;
        }
        let hertz = SAMPLE_RATE as f64 / WELCH_SIZE as f64;
        let energy: f64 = self.window.iter().map(|weight| weight * weight).sum();
        let scale = 2.0 / (WELCH_SIZE as f64 * energy * FULL_SCALE * FULL_SCALE * frames.max(1) as f64);
        BANDS_HZ
            .iter()
            .map(|&(low, high)| {
                let sum: f64 = power.iter().enumerate().filter(|(bin, _)| (low..high).contains(&(*bin as f64 * hertz))).map(|(_, value)| value).sum();
                10.0 * (sum * scale + 1e-30).log10()
            })
            .collect()
    }
}

pub struct Segment {
    pub start_s: f64,
    pub reference_dbfs: f64,
    pub microphone_db: Vec<f64>,
    pub output_db: Vec<f64>,
    pub linear_db: Option<Vec<f64>>,
}

pub struct Conditioned {
    pub first_s: f64,
    pub samples: Vec<f64>,
}

pub fn condition(references: &[Stream]) -> Vec<Conditioned> {
    let output_delay = (DECIMATOR_TAPS - 1) as f64 / 2.0 - (DECIMATION - 1) as f64;
    references
        .iter()
        .map(|stream| {
            let mut conditioner = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
            let samples = conditioner.push(&stream.data).iter().map(|&value| value as f64 * FULL_SCALE).collect();
            let first_s = stream.start_s + ((SETTLE_SAMPLES * DECIMATION) as f64 - output_delay) / REFERENCE_RATE as f64;
            Conditioned { first_s, samples }
        })
        .collect()
}

pub fn reference_dbfs(references: &[Conditioned], start_s: f64, end_s: f64) -> f64 {
    let mut squares = 0.0;
    let mut count = 0usize;
    for stream in references {
        let index = |time_s: f64| (((time_s - stream.first_s) * SAMPLE_RATE as f64).ceil().max(0.0) as usize).min(stream.samples.len());
        for value in &stream.samples[index(start_s)..index(end_s)] {
            squares += value * value;
            count += 1;
        }
    }
    if count == 0 {
        return -200.0;
    }
    10.0 * (squares / count as f64 / (FULL_SCALE * FULL_SCALE) + 1e-30).log10()
}

fn frame_levels(samples: &[f64]) -> Vec<f64> {
    samples
        .chunks_exact(ONSET_FRAME)
        .map(|frame| 10.0 * (frame.iter().map(|value| value * value).sum::<f64>() / ONSET_FRAME as f64 / (FULL_SCALE * FULL_SCALE) + 1e-30).log10())
        .collect()
}

pub fn reference_onset(references: &[Conditioned]) -> Option<f64> {
    let levels: Vec<Vec<f64>> = references.iter().map(|stream| frame_levels(&stream.samples)).collect();
    let mut sorted: Vec<f64> = levels.iter().flatten().copied().collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(f64::total_cmp);
    let noise = sorted[((sorted.len() - 1) as f64 * ONSET_NOISE_QUANTILE) as usize];
    let threshold = (sorted[sorted.len() - 1] - ONSET_BELOW_PEAK_DB).max(noise + ONSET_OVER_NOISE_DB);
    let amplitude = FULL_SCALE * 10f64.powf(threshold / 20.0);
    references
        .iter()
        .zip(&levels)
        .filter_map(|(stream, levels)| {
            let sustained = |index: usize| levels[index] >= threshold && levels[index..(index + ONSET_SPAN).min(levels.len())].iter().filter(|&&level| level >= threshold).count() >= ONSET_SUSTAIN;
            let window = (0..levels.len()).find(|&index| sustained(index))?;
            let end = (window + ONSET_SPAN).min(levels.len());
            let frame = (window..end).find(|&index| index + ONSET_RUN <= end && levels[index..index + ONSET_RUN].iter().all(|&level| level >= threshold)).unwrap_or(window);
            let first = frame * ONSET_FRAME;
            let sample = stream.samples[first..first + ONSET_FRAME].iter().position(|value| value.abs() >= amplitude).unwrap_or(0);
            Some(stream.first_s + (first + sample) as f64 / SAMPLE_RATE as f64)
        })
        .min_by(f64::total_cmp)
}

pub fn segments(replay: &Replay, references: &[Conditioned]) -> Vec<Segment> {
    let mut spectrum = Spectrum::new();
    let count = replay.microphone.len().min(replay.output.len().saturating_sub(BLOCK));
    let mut result = Vec::new();
    let mut start = 0;
    while start + SEGMENT_SAMPLES <= count {
        let range = start..start + SEGMENT_SAMPLES;
        let microphone: Vec<f64> = replay.microphone[range.clone()].iter().map(|&value| value as f64).collect();
        let output: Vec<f64> = replay.output[start + BLOCK..start + BLOCK + SEGMENT_SAMPLES].iter().map(|&value| value as f64).collect();
        let linear = replay.linear.get(range.clone()).filter(|values| values.iter().all(|value| value.is_finite()));
        let linear_db = linear.map(|values| {
            let scaled: Vec<f64> = values.iter().map(|&value| value as f64 * FULL_SCALE).collect();
            spectrum.bands(&scaled)
        });
        let start_s = microphone_time(start);
        result.push(Segment {
            start_s,
            reference_dbfs: reference_dbfs(references, start_s, start_s + SEGMENT_SAMPLES as f64 / SAMPLE_RATE as f64),
            microphone_db: spectrum.bands(&microphone),
            output_db: spectrum.bands(&output),
            linear_db,
        });
        start += SEGMENT_SAMPLES;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic(seconds: usize) -> (Vec<u8>, Vec<u8>) {
        let count = seconds * SAMPLE_RATE as usize;
        let mut state = 0x1234_5678u32;
        let mut smooth = 0.0;
        let source: Vec<f64> = (0..count)
            .map(|index| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                smooth = 0.6 * smooth + 0.4 * (state as f64 / u32::MAX as f64 - 0.5);
                let gate = if (index / 2400) % 3 == 2 { 0.0 } else { 1.0 };
                smooth * gate * 12000.0
            })
            .collect();
        let reference: Vec<u8> = source.iter().flat_map(|&value| std::iter::repeat_n(value, 3)).flat_map(|value| [(value as i16).to_le_bytes(), 0i16.to_le_bytes()].concat()).collect();
        let delay = 320;
        let microphone: Vec<u8> = (0..count)
            .flat_map(|index| {
                let echo = if index >= delay { 0.3 * source[index - delay] } else { 0.0 };
                (0..CAPTURE_CHANNELS).flat_map(move |channel| (if channel == 2 { (echo as i32) << 16 } else { 0 }).to_le_bytes())
            })
            .collect();
        (microphone, reference)
    }

    #[test]
    fn the_replay_matches_the_echo_path_fed_directly() {
        let (microphone, reference) = synthetic(4);
        let input = Input { microphone: microphone.clone(), references: vec![Stream { data: reference.clone(), start_s: 0.0 }], microphone_period: MICROPHONE_PERIOD, reference_period: REFERENCE_PERIOD };
        let replay = run(&input, Preset::Balanced);

        let loopback = SharedLoopback::default();
        let mut direct = Conditioner::with_echo(EchoPath::new(Preset::Balanced, loopback.clone(), Vec::new()));
        let mut conditioner = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
        let mut output = Vec::new();
        let mut changes = Vec::new();
        let mut last = None;
        let microphone_chunks = microphone.chunks(MICROPHONE_PERIOD * MICROPHONE_FRAME_BYTES);
        let reference_chunks = reference.chunks(REFERENCE_PERIOD * REFERENCE_FRAME_BYTES);
        for (index, (microphone, reference)) in microphone_chunks.zip(reference_chunks).enumerate() {
            echo::deliver(&mut conditioner, reference, &loopback);
            samples(direct.push(microphone, 0), &mut output);
            let change = direct.echo_mut().and_then(|path| path.last_change());
            if change != last {
                last = change;
                if let Some((_, lag, delay)) = change {
                    changes.push(Change { time_s: (index + 1) as f64 * MICROPHONE_PERIOD as f64 / SAMPLE_RATE as f64, lag, delay });
                }
            }
        }

        assert!(replay.blocks > 0);
        assert!(!replay.changes.is_empty());
        assert_eq!(replay.output, output);
        assert_eq!(replay.changes, changes);
        let processed = replay.linear.iter().filter(|value| value.is_finite()).count();
        assert_eq!(processed, replay.blocks * BLOCK);
    }

    #[test]
    fn a_second_reference_stream_realigns_without_a_reset() {
        let (microphone, reference) = synthetic(6);
        let split = reference.len() / 2 / (REFERENCE_PERIOD * REFERENCE_FRAME_BYTES) * (REFERENCE_PERIOD * REFERENCE_FRAME_BYTES);
        let gap = 4800 * REFERENCE_FRAME_BYTES;
        let second = Stream { data: reference[split + gap..].to_vec(), start_s: (split + gap) as f64 / REFERENCE_FRAME_BYTES as f64 / REFERENCE_RATE as f64 };
        let input = Input {
            microphone,
            references: vec![Stream { data: reference[..split].to_vec(), start_s: 0.0 }, second],
            microphone_period: MICROPHONE_PERIOD,
            reference_period: REFERENCE_PERIOD,
        };
        let replay = run(&input, Preset::Balanced);
        assert_eq!(replay.resyncs.len(), 1);
        assert!(replay.changes.first().is_some_and(|change| change.time_s < replay.resyncs[0]));
    }

    fn loopback(seconds: f64, sound: impl Fn(f64) -> f64) -> Vec<u8> {
        let frames = (seconds * REFERENCE_RATE as f64) as usize;
        let mut state = 0x2468_ace1u32;
        (0..frames)
            .flat_map(|frame| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let time = frame as f64 / REFERENCE_RATE as f64;
                let opening = if time < 0.1 { -400.0 * (1.0 - time / 0.1) } else { 0.0 };
                let noise = 8.0 * (state as f64 / u32::MAX as f64 - 0.5);
                let value = (-40.0 + opening + noise + sound(time)).round() as i16;
                [value.to_le_bytes(), 0i16.to_le_bytes()].concat()
            })
            .collect()
    }

    fn tone(time: f64, from_s: f64, amplitude: f64) -> f64 {
        if time >= from_s { amplitude * (2.0 * std::f64::consts::PI * 1000.0 * time).sin() } else { 0.0 }
    }

    fn click(time: f64, at_s: f64) -> f64 {
        if (at_s..at_s + 0.0015).contains(&time) { 260.0 } else { 0.0 }
    }

    fn onset_of(data: Vec<u8>) -> Option<f64> {
        reference_onset(&condition(&[Stream { data, start_s: 0.012 }]))
    }

    #[test]
    fn the_onset_ignores_a_loopback_offset() {
        let streams = [Stream { data: loopback(4.0, |time| tone(time, 2.0, 300.0)), start_s: 0.012 }];
        let conditioned = condition(&streams);
        let onset = reference_onset(&conditioned).unwrap();
        assert!((onset - 2.012).abs() < 0.0005, "{onset}");
        assert!(reference_dbfs(&conditioned, 1.0, 1.25) < -70.0, "{}", reference_dbfs(&conditioned, 1.0, 1.25));
        let tone = reference_dbfs(&conditioned, 3.0, 3.25);
        assert!((tone - 20.0 * (300.0 / FULL_SCALE / 2f64.sqrt()).log10()).abs() < 0.3, "{tone}");
    }

    #[test]
    fn a_click_in_silence_is_no_onset() {
        assert_eq!(onset_of(loopback(4.0, |time| click(time, 2.0))), None);
        assert_eq!(onset_of(loopback(4.0, |_| 0.0)), None);
    }

    #[test]
    fn a_click_before_the_sound_is_not_the_onset() {
        let onset = onset_of(loopback(4.0, |time| click(time, 1.0) + tone(time, 2.0, 300.0))).unwrap();
        assert!((onset - 2.012).abs() < 0.0005, "{onset}");
    }

    #[test]
    fn a_click_just_before_the_sound_is_not_the_onset() {
        let onset = onset_of(loopback(4.0, |time| click(time, 1.985) + tone(time, 2.0, 300.0))).unwrap();
        assert!((onset - 2.012).abs() < 0.0005, "{onset}");
    }

    #[test]
    fn sound_through_almost_the_whole_stream_has_an_onset() {
        let onset = onset_of(loopback(4.0, |time| tone(time, 0.3, 30.0) + tone(time, 0.6, 300.0))).unwrap();
        assert!((onset - 0.312).abs() < 0.002, "{onset}");
    }

    #[test]
    fn a_quiet_start_within_35_db_of_the_loudest_frame_is_the_onset() {
        let onset = onset_of(loopback(4.0, |time| tone(time, 2.0, 24.0) + tone(time, 2.5, 300.0))).unwrap();
        assert!((onset - 2.012).abs() < 0.002, "{onset}");
    }

    #[test]
    fn segments_compare_the_output_one_block_late() {
        let replay = Replay {
            microphone: vec![1000; 3 * SEGMENT_SAMPLES],
            output: [vec![0; BLOCK], vec![100; 3 * SEGMENT_SAMPLES]].concat(),
            linear: Vec::new(),
            changes: Vec::new(),
            resyncs: Vec::new(),
            blocks: 0,
            processing: Duration::ZERO,
            slowest_block: Duration::ZERO,
        };
        let result = segments(&replay, &[]);
        assert_eq!(result.len(), 3);
        let tone: Vec<f64> = (0..SEGMENT_SAMPLES).map(|index| 3276.8 * (2.0 * std::f64::consts::PI * 1000.0 * index as f64 / SAMPLE_RATE as f64).sin()).collect();
        let level = Spectrum::new().bands(&tone);
        assert!((level[0] + 23.01).abs() < 0.2, "{level:?}");
        assert!((level[3] + 23.01).abs() < 1.0, "{level:?}");
        assert!(level[5] < -80.0, "{level:?}");
        assert!((result[0].start_s - microphone_time(0)).abs() < 1e-9);
        for segment in &result {
            assert!(segment.linear_db.is_none());
            assert_eq!(segment.reference_dbfs, -200.0);
        }
    }
}
