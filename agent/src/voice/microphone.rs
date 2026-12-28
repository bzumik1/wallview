use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::echo::{Echo, EchoPath};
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

pub type Meter = Box<dyn FnMut(f64) + Send>;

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

pub fn queued_samples(backlog_bytes: usize, echo_samples: usize, lookahead: usize, pending_samples: usize) -> usize {
    backlog_bytes.div_ceil(CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES) + echo_samples + lookahead + pending_samples
}

pub fn capture_start(now: Instant, queued_samples: usize, chunks_from_the_end: usize) -> Instant {
    let samples = queued_samples + CHUNK_SAMPLES * chunks_from_the_end;
    now.checked_sub(Duration::from_secs_f64(samples as f64 / f64::from(SAMPLE_RATE))).unwrap_or(now)
}

pub struct Conditioner {
    settle: usize,
    high_pass: Biquad,
    output_high_pass: [Biquad; 2],
    partial: Vec<u8>,
    received: u64,
    reads: VecDeque<(u64, Instant)>,
    stream: Output,
    wake: Output,
    echo: Option<EchoPath>,
    meter: Option<Meter>,
    metered_sum: f64,
    metered_samples: usize,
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
            partial: Vec::new(),
            received: 0,
            reads: VecDeque::new(),
            stream: Output::new(),
            wake: Output::new(),
            echo: None,
            meter: None,
            metered_sum: 0.0,
            metered_samples: 0,
        }
    }

    pub fn metered(self, meter: Meter) -> Self {
        Conditioner { meter: Some(meter), ..self }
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
        self.wake.emit(filtered, wake_factor);
    }

    pub fn with_echo(echo: EchoPath) -> Self {
        Conditioner { echo: Some(echo), ..Conditioner::new() }
    }

    #[allow(dead_code)]
    pub fn echo_mut(&mut self) -> Option<&mut EchoPath> {
        self.echo.as_mut()
    }

    pub fn push(&mut self, interleaved: &[u8], gain_db: i32) -> Vec<Chunk> {
        self.push_at(interleaved, gain_db, Instant::now(), 0)
    }

    pub fn push_at(&mut self, interleaved: &[u8], gain_db: i32, read_at: Instant, backlog_bytes: usize) -> Vec<Chunk> {
        let (stream_factor, wake_factor) = (factor(gain_db), factor(WAKE_GAIN_DB));
        let frame_bytes = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let frames = |bytes: u64| bytes.div_ceil(frame_bytes as u64);
        let before = frames(self.received);
        self.received += interleaved.len() as u64;
        let end = frames(self.received);
        let read_end = capture_start(read_at, queued_samples(backlog_bytes, 0, 0, 0), 0);
        if end > before {
            self.reads.push_back((end, read_end));
        }
        self.partial.extend_from_slice(interleaved);
        let whole = self.partial.len() / frame_bytes * frame_bytes;
        let frames: Vec<u8> = self.partial.drain(..whole).collect();
        let mut normalised = Vec::new();
        for frame in frames.chunks_exact(frame_bytes) {
            let input = MICROPHONE_CHANNELS.iter().map(|&channel| sample(frame, channel)).sum::<f64>() / MICROPHONE_CHANNELS.len() as f64 * CAPTURE_TO_OUTPUT;
            let filtered = self.high_pass.run(input);
            if self.settle > 0 {
                self.settle -= 1;
                continue;
            }
            self.measure(filtered);
            let output = filtered as f32;
            match self.echo {
                None => self.emit(output, stream_factor, wake_factor),
                Some(_) => normalised.push(output / FULL_SCALE as f32),
            }
        }
        let processed = match &mut self.echo {
            None => Vec::new(),
            Some(path) => match path.push(&normalised) {
                Echo::Samples(samples) => samples,
                Echo::Ended(samples) => {
                    crate::log_warning!("voice: the speaker loopback ended, echo cancellation off until the microphone reopens");
                    self.echo = None;
                    samples
                }
            },
        };
        for sample in processed {
            self.emit(sample * FULL_SCALE as f32, stream_factor, wake_factor);
        }
        self.stream.limiter.resync();
        self.wake.limiter.resync();
        let ready = self.stream.pending.len() / (CHUNK_SAMPLES * 2);
        let queued = queued_samples(0, self.echo.as_ref().map_or(0, EchoPath::held_samples), self.stream.limiter.lookahead(), self.stream.pending.len() % (CHUNK_SAMPLES * 2) / 2);
        let mut chunks = Vec::new();
        for index in 0..ready {
            let stream = self.stream.pending.drain(..CHUNK_SAMPLES * 2).collect();
            let wake = WakeChunk(self.wake.pending.drain(..CHUNK_SAMPLES * 2).collect());
            let behind = queued + CHUNK_SAMPLES * (ready - index);
            let Some(first) = (self.received / frame_bytes as u64).checked_sub(behind as u64) else { continue };
            while self.reads.front().is_some_and(|&(end, _)| end <= first) {
                self.reads.pop_front();
            }
            let Some(&(end, at)) = self.reads.front() else { continue };
            let captured = capture_start(at, (end - first) as usize, 0).min(capture_start(read_end, behind, 0));
            chunks.push(Chunk { wake, stream, captured });
        }
        chunks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::aec::Preset;
    use crate::voice::echo::SharedLoopback;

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
    fn echo_backlog_flushed_after_a_gap_keeps_the_earlier_capture_time() {
        use crate::voice::echo::{deliver, ReferenceConditioner};

        let loopback = SharedLoopback::default();
        let mut reference = ReferenceConditioner::new(high_pass(), 0);
        deliver(&mut reference, &[0; 6144], &loopback);
        let mut conditioner = Conditioner::with_echo(EchoPath::new(Preset::Balanced, loopback.clone(), Vec::new()));
        let shown = Instant::now();
        let data = capture(&vec![(512, 0); SETTLE_SAMPLES + CHUNK_SAMPLES]);
        assert!(conditioner.push_at(&data, 0, shown, 0).is_empty());
        deliver(&mut reference, &[0; 24576], &loopback);
        let later = shown + Duration::from_millis(300);
        let chunks = conditioner.push_at(&capture(&[(0, 0); CHUNK_SAMPLES]), 0, later, 0);
        assert!(chunks.len() >= 2);
        assert!(chunks[0].captured < shown && chunks[1].captured < shown);
    }

    #[test]
    fn a_split_frame_keeps_its_original_time_across_a_stall() {
        let mut conditioner = Conditioner::new();
        let data = capture(&vec![(512, 0); SETTLE_SAMPLES + CHUNK_SAMPLES]);
        assert!(conditioner.push(&data[..data.len() - 1], 0).is_empty());
        let shown = Instant::now();
        std::thread::sleep(Duration::from_millis(150));
        let chunks = conditioner.push(&data[data.len() - 1..], 0);
        assert!(chunks[0].captured < shown);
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
        assert_eq!(queued_samples(512 * frame + frame - 1, 0, 0, 0), 513);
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
        let behind = Conditioner::new().push_at(&data, 0, Instant::now(), 8000 * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES);
        assert_eq!(plain.len(), behind.len());
        let shift = plain[3].captured.duration_since(behind[3].captured);
        assert!(shift.abs_diff(Duration::from_millis(500)) < Duration::from_millis(50), "{shift:?}");
    }

    #[test]
    fn drops_the_first_250_ms_and_delivers_512_sample_chunks() {
        let mut conditioner = Conditioner::new();
        let second = capture(&vec![(0, 0); SAMPLE_RATE as usize]);
        let chunks = conditioner.push(&second, 0);
        assert_eq!(chunks.len(), (SAMPLE_RATE as usize - SETTLE_SAMPLES) / CHUNK_SAMPLES);
        assert!(chunks.iter().all(|chunk| chunk.stream.len() == CHUNK_SAMPLES * 2 && chunk.wake.0.len() == CHUNK_SAMPLES * 2));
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
        let parts: Vec<Chunk> = pieces.iter().flat_map(|piece| split.push(piece, 0)).collect();
        assert_eq!(parts, whole);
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
        let peak = |chunk: &[u8]| mono(chunk).into_iter().map(|sample| sample.unsigned_abs()).max().unwrap();
        let quiet = Conditioner::new().push(&tone(1000.0), 0);
        let last = quiet.last().unwrap();
        let ratio = peak(&last.wake.0) as f32 / peak(&last.stream) as f32;
        assert!((ratio - factor(WAKE_GAIN_DB)).abs() < 0.1, "{ratio}");
        let louder = Conditioner::new().push(&tone(1000.0), WAKE_GAIN_DB);
        assert_eq!(quiet.iter().map(|chunk| &chunk.wake.0).collect::<Vec<_>>(), louder.iter().map(|chunk| &chunk.stream).collect::<Vec<_>>());
        let ceiling = (10f64.powf(crate::media::CEILING_DBFS / 20.0) * FULL_SCALE).round() as u16;
        let loud = Conditioner::new().push(&tone(3000.0), 0);
        assert!((2950..=3050).contains(&peak(&loud.last().unwrap().stream)));
        let wake_peak = peak(&loud.last().unwrap().wake.0);
        assert!(wake_peak <= ceiling && wake_peak + 2 >= ceiling, "{wake_peak} {ceiling}");
        assert!(loud.iter().flat_map(|chunk| mono(&chunk.wake.0)).all(|sample| sample.unsigned_abs() <= ceiling));
    }
}
