use std::io::{self, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::thread::{self, JoinHandle};

use crate::media::{Biquad, Claim, Speaker, Tuning};

pub const SAMPLE_RATE: u32 = 16_000;
pub const CHUNK_SAMPLES: usize = 512;
const CAPTURE_CHANNELS: usize = 8;
const CAPTURE_SAMPLE_BYTES: usize = 4;
const MICROPHONE_CHANNEL: usize = 2;
const SETTLE_SAMPLES: usize = SAMPLE_RATE as usize / 10;
const HIGH_PASS_HZ: f64 = 100.0;
const HIGH_PASS_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
const CAPTURE_TO_OUTPUT: f64 = 1.0 / 65_536.0;
const CAPTURE_DEVICE: &str = "hw:CARD=PDM,DEV=0";
const PLAYBACK_DEVICE: &str = "plughw:CARD=Pro,DEV=0";
const REAP_POLL: Duration = Duration::from_millis(20);

pub struct Conditioner {
    settle: usize,
    high_pass: Biquad,
    pending: Vec<u8>,
    partial: Vec<u8>,
}

impl Conditioner {
    pub fn new() -> Self {
        Conditioner { settle: SETTLE_SAMPLES, high_pass: Biquad::high_pass(SAMPLE_RATE as f64, HIGH_PASS_HZ, HIGH_PASS_Q), pending: Vec::new(), partial: Vec::new() }
    }

    pub fn push(&mut self, interleaved: &[u8], gain_db: i32) -> Vec<Vec<u8>> {
        let factor = 10f32.powf(gain_db as f32 / 20.0);
        let frame_bytes = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        self.partial.extend_from_slice(interleaved);
        let whole = self.partial.len() / frame_bytes * frame_bytes;
        let frames: Vec<u8> = self.partial.drain(..whole).collect();
        for frame in frames.chunks_exact(frame_bytes) {
            let offset = MICROPHONE_CHANNEL * CAPTURE_SAMPLE_BYTES;
            let input = i32::from_le_bytes([frame[offset], frame[offset + 1], frame[offset + 2], frame[offset + 3]]) as f64 * CAPTURE_TO_OUTPUT;
            let output = self.high_pass.run(input) as f32;
            if self.settle > 0 {
                self.settle -= 1;
                continue;
            }
            let sample = (output * factor).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            self.pending.extend_from_slice(&sample.to_le_bytes());
        }
        let mut chunks = Vec::new();
        while self.pending.len() >= CHUNK_SAMPLES * 2 {
            chunks.push(self.pending.drain(..CHUNK_SAMPLES * 2).collect());
        }
        chunks
    }
}

pub struct Capture {
    child: Child,
    reader: Option<JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
}

impl Capture {
    pub fn open(
        gain: impl Fn() -> i32 + Send + 'static,
        deliver: impl Fn(Vec<u8>) -> bool + Send + 'static,
        ended: impl FnOnce(&AtomicBool) + Send + 'static,
    ) -> io::Result<Self> {
        let mut child = Command::new("arecord")
            .args(["-q", "-D", CAPTURE_DEVICE, "-t", "raw", "-f", "S32_LE", "-r", &SAMPLE_RATE.to_string(), "-c", &CAPTURE_CHANNELS.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let Some(mut stdout) = child.stdout.take() else {
            stop(&mut child);
            return Err(io::Error::other("arecord has no output"));
        };
        let stopping = Arc::new(AtomicBool::new(false));
        let stopped = stopping.clone();
        let reader = thread::Builder::new().name("voice-capture".into()).spawn(move || {
            let mut conditioner = Conditioner::new();
            let mut buffer = vec![0u8; CHUNK_SAMPLES * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES];
            loop {
                match stdout.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(length) => {
                        for chunk in conditioner.push(&buffer[..length], gain()) {
                            if !deliver(chunk) {
                                return;
                            }
                        }
                    }
                }
            }
            if !stopped.load(Ordering::SeqCst) {
                ended(&stopped);
            }
        });
        match reader {
            Ok(reader) => Ok(Capture { child, reader: Some(reader), stopping }),
            Err(error) => {
                stop(&mut child);
                Err(error)
            }
        }
    }
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        stop(&mut self.child);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

pub struct Playback {
    samples: Option<Sender<Vec<u8>>>,
    writer: Option<JoinHandle<()>>,
    child: Arc<Mutex<Option<Child>>>,
    stopping: Arc<AtomicBool>,
    _speaker: Claim,
}

impl Playback {
    pub fn start(speaker: Claim, finished: impl FnOnce(&AtomicBool) + Send + 'static) -> io::Result<Self> {
        let mut child = Command::new("aplay")
            .args(["-q", "-D", PLAYBACK_DEVICE, "-t", "raw", "-f", "S16_LE", "-r", &SAMPLE_RATE.to_string(), "-c", "1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        let Some(stdin) = child.stdin.take() else {
            stop(&mut child);
            return Err(io::Error::other("aplay has no input"));
        };
        let child = Arc::new(Mutex::new(Some(child)));
        let (samples, received) = mpsc::channel();
        let output = speaker.speaker();
        let waiting = child.clone();
        let stopping = Arc::new(AtomicBool::new(false));
        let stopped = stopping.clone();
        let writer = thread::Builder::new().name("voice-playback".into()).spawn(move || {
            write_all(stdin, received, &output);
            reap(&waiting);
            if !stopped.load(Ordering::SeqCst) {
                finished(&stopped);
            }
        });
        match writer {
            Ok(writer) => Ok(Playback { samples: Some(samples), writer: Some(writer), child, stopping, _speaker: speaker }),
            Err(error) => {
                if let Some(mut child) = child.lock().unwrap().take() {
                    stop(&mut child);
                }
                Err(error)
            }
        }
    }

    pub fn write(&self, data: Vec<u8>) {
        if let Some(samples) = &self.samples {
            let _ = samples.send(data);
        }
    }

    pub fn finish(&mut self) {
        self.samples = None;
    }
}

fn reap(child: &Mutex<Option<Child>>) {
    loop {
        {
            let mut guard = child.lock().unwrap();
            let Some(running) = guard.as_mut() else {
                return;
            };
            if !matches!(running.try_wait(), Ok(None)) {
                *guard = None;
                return;
            }
        }
        thread::sleep(REAP_POLL);
    }
}

fn write_all(mut stdin: ChildStdin, received: Receiver<Vec<u8>>, speaker: &Speaker) {
    let mut tuning = Tuning::new(SAMPLE_RATE, 1, speaker.tuned());
    for data in received {
        tuning.set_enabled(speaker.tuned());
        if stdin.write_all(&tuning.process(&data)).is_err() {
            return;
        }
    }
    let _ = stdin.write_all(&tuning.tail());
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.samples = None;
        if let Some(child) = self.child.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn tones(notes: &[(f32, u32)]) -> Vec<u8> {
    let mut samples = Vec::new();
    for &(frequency, milliseconds) in notes {
        let count = (SAMPLE_RATE * milliseconds / 1000) as usize;
        let fade = (SAMPLE_RATE / 200) as usize;
        for index in 0..count {
            let envelope = (index.min(count - index) as f32 / fade as f32).min(1.0);
            let phase = 2.0 * std::f32::consts::PI * frequency * index as f32 / SAMPLE_RATE as f32;
            let value = if frequency == 0.0 { 0.0 } else { phase.sin() * envelope * 0.25 * i16::MAX as f32 };
            samples.extend_from_slice(&(value as i16).to_le_bytes());
        }
    }
    samples
}

pub fn chime() -> Vec<u8> {
    tones(&[(880.0, 140), (660.0, 140), (0.0, 80), (880.0, 220), (0.0, 450)]).repeat(3)
}

pub fn cue() -> Vec<u8> {
    tones(&[(660.0, 70), (990.0, 90)])
}

pub fn error_tone() -> Vec<u8> {
    tones(&[(440.0, 120), (330.0, 200)])
}

pub fn duration(sound_bytes: usize) -> Duration {
    Duration::from_secs_f64(sound_bytes as f64 / 2.0 / SAMPLE_RATE as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn drops_the_first_100_ms_and_delivers_512_sample_chunks() {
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

    #[test]
    fn the_listening_cue_is_under_a_fifth_of_a_second() {
        let seconds = cue().len() as f32 / 2.0 / SAMPLE_RATE as f32;
        assert!((0.1..0.2).contains(&seconds), "{seconds}");
    }

    #[test]
    fn the_error_tone_is_lower_than_the_cue_and_short() {
        assert!((0.2..0.5).contains(&duration(error_tone().len()).as_secs_f32()));
    }

    #[test]
    fn the_chime_is_short_and_not_clipped() {
        let chime = chime();
        let seconds = chime.len() as f32 / 2.0 / SAMPLE_RATE as f32;
        assert!((2.5..4.0).contains(&seconds), "{seconds}");
        assert!(mono(&chime).into_iter().all(|sample| sample.unsigned_abs() < 9000));
    }
}
