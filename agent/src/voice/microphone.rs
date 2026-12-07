use super::echo::{Echo, EchoPath};
use crate::media::Biquad;

pub const SAMPLE_RATE: u32 = 16_000;
pub const CHUNK_SAMPLES: usize = 512;
pub const CAPTURE_CHANNELS: usize = 4;
pub const CAPTURE_SAMPLE_BYTES: usize = 4;
const MICROPHONE_CHANNEL: usize = 2;
pub const SETTLE_SAMPLES: usize = SAMPLE_RATE as usize / 4;
const HIGH_PASS_HZ: f64 = 100.0;
const HIGH_PASS_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
const CAPTURE_TO_OUTPUT: f64 = 1.0 / 65_536.0;
const FULL_SCALE: f64 = 32_768.0;

pub struct Conditioner {
    settle: usize,
    high_pass: Biquad,
    pending: Vec<u8>,
    partial: Vec<u8>,
    echo: Option<EchoPath>,
}

pub fn high_pass() -> Biquad {
    Biquad::high_pass(SAMPLE_RATE as f64, HIGH_PASS_HZ, HIGH_PASS_Q)
}

fn emit(pending: &mut Vec<u8>, output: f32, factor: f32) {
    let sample = (output * factor).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    pending.extend_from_slice(&sample.to_le_bytes());
}

impl Conditioner {
    pub fn new() -> Self {
        Conditioner { settle: SETTLE_SAMPLES, high_pass: high_pass(), pending: Vec::new(), partial: Vec::new(), echo: None }
    }

    pub fn with_echo(echo: EchoPath) -> Self {
        Conditioner { echo: Some(echo), ..Conditioner::new() }
    }

    #[allow(dead_code)]
    pub fn echo_mut(&mut self) -> Option<&mut EchoPath> {
        self.echo.as_mut()
    }

    pub fn push(&mut self, interleaved: &[u8], gain_db: i32) -> Vec<Vec<u8>> {
        let factor = 10f32.powf(gain_db as f32 / 20.0);
        let frame_bytes = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        self.partial.extend_from_slice(interleaved);
        let whole = self.partial.len() / frame_bytes * frame_bytes;
        let frames: Vec<u8> = self.partial.drain(..whole).collect();
        let mut normalised = Vec::new();
        for frame in frames.chunks_exact(frame_bytes) {
            let offset = MICROPHONE_CHANNEL * CAPTURE_SAMPLE_BYTES;
            let input = i32::from_le_bytes([frame[offset], frame[offset + 1], frame[offset + 2], frame[offset + 3]]) as f64 * CAPTURE_TO_OUTPUT;
            let output = self.high_pass.run(input) as f32;
            if self.settle > 0 {
                self.settle -= 1;
                continue;
            }
            match self.echo {
                None => emit(&mut self.pending, output, factor),
                Some(_) => normalised.push(output / FULL_SCALE as f32),
            }
        }
        if let Some(path) = &mut self.echo {
            let processed = match path.push(&normalised) {
                Echo::Samples(samples) => samples,
                Echo::Ended(samples) => {
                    crate::log_warning!("voice: the speaker loopback ended, echo cancellation off until the microphone reopens");
                    self.echo = None;
                    samples
                }
            };
            for sample in processed {
                emit(&mut self.pending, sample * FULL_SCALE as f32, factor);
            }
        }
        let mut chunks = Vec::new();
        while self.pending.len() >= CHUNK_SAMPLES * 2 {
            chunks.push(self.pending.drain(..CHUNK_SAMPLES * 2).collect());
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
                    let sample = if channel == MICROPHONE_CHANNEL { microphone } else { other };
                    ((sample as i32) << 16).to_le_bytes()
                })
            })
            .collect()
    }

    fn mono(chunk: &[u8]) -> Vec<i16> {
        chunk.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect()
    }

    #[test]
    fn drops_the_first_250_ms_and_delivers_512_sample_chunks() {
        let mut conditioner = Conditioner::new();
        let second = capture(&vec![(0, 0); SAMPLE_RATE as usize]);
        let chunks = conditioner.push(&second, 0);
        assert_eq!(chunks.len(), (SAMPLE_RATE as usize - SETTLE_SAMPLES) / CHUNK_SAMPLES);
        assert!(chunks.iter().all(|chunk| chunk.len() == CHUNK_SAMPLES * 2));
    }

    #[test]
    fn keeps_the_low_24_bits_before_rounding() {
        let mut conditioner = Conditioner::new();
        let frame = |raw: i32| -> Vec<u8> {
            (0..CAPTURE_CHANNELS).flat_map(|channel| (if channel == MICROPHONE_CHANNEL { raw } else { 0 }).to_le_bytes()).collect()
        };
        let mut data = Vec::new();
        for index in 0..SETTLE_SAMPLES + CHUNK_SAMPLES {
            data.extend(frame(if index % 2 == 0 { 0x0001_A000 } else { -0x0001_A000 }));
        }
        let chunks = conditioner.push(&data, 0);
        let last = mono(chunks.last().unwrap());
        assert!(last.iter().any(|sample| sample.abs() == 2), "{:?}", &last[..8]);
    }

    #[test]
    fn echo_cancellation_without_a_reference_keeps_the_bytes() {
        let tone: Vec<(i16, i16)> = (0..SAMPLE_RATE as usize).map(|index| (((index as f32 * 0.31).sin() * 3000.0) as i16, 0)).collect();
        let data = capture(&tone);
        let plain = Conditioner::new().push(&data, 12);
        let mut echo = Conditioner::with_echo(EchoPath::new(Preset::Balanced, SharedLoopback::default(), Vec::new()));
        assert_eq!(echo.push(&data, 12), plain);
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
        let last = mono(chunks.last().unwrap());
        assert!(last.iter().all(|sample| sample.abs() <= 1), "{:?}", &last[..8]);
    }

    #[test]
    fn applies_the_gain_and_clips() {
        let tone: Vec<(i16, i16)> = (0..SAMPLE_RATE as usize * 2)
            .map(|index| (((index as f32 * 2.0 * std::f32::consts::PI * 1000.0 / SAMPLE_RATE as f32).sin() * 1000.0) as i16, 0))
            .collect();
        let peak = |gain| {
            let mut conditioner = Conditioner::new();
            let chunks = conditioner.push(&capture(&tone), gain);
            mono(chunks.last().unwrap()).into_iter().map(|sample| sample.unsigned_abs()).max().unwrap()
        };
        let plain = peak(0) as f32;
        let louder = peak(20) as f32;
        assert!((louder / plain - 10.0).abs() < 0.2, "{plain} {louder}");
        let loud: Vec<(i16, i16)> = tone.iter().map(|(sample, other)| (sample.saturating_mul(30), *other)).collect();
        let mut conditioner = Conditioner::new();
        let chunks = conditioner.push(&capture(&loud), 30);
        assert_eq!(mono(chunks.last().unwrap()).into_iter().map(|sample| sample.unsigned_abs()).max(), Some(32768));
    }
}
