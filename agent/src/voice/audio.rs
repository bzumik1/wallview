use std::io::{self, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::thread::{self, JoinHandle};

use super::aec::Preset;
use super::echo::{self, Echo, EchoPath, Reference, ReferenceConditioner, SharedLoopback};
use crate::media::{Biquad, Claim, Speaker, Tuning};

pub const SAMPLE_RATE: u32 = 16_000;
pub const CHUNK_SAMPLES: usize = 512;
const CAPTURE_CHANNELS: usize = 4;
const CAPTURE_SAMPLE_BYTES: usize = 4;
const MICROPHONE_CHANNEL: usize = 2;
const SETTLE_SAMPLES: usize = SAMPLE_RATE as usize / 4;
const HIGH_PASS_HZ: f64 = 100.0;
const HIGH_PASS_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
const CAPTURE_TO_OUTPUT: f64 = 1.0 / 65_536.0;
const CAPTURE_DEVICE: &str = "hw:CARD=PDM,DEV=0";
const PLAYBACK_DEVICE: &str = "plughw:CARD=Pro,DEV=0";
const REAP_POLL: Duration = Duration::from_millis(20);
const FULL_SCALE: f64 = 32_768.0;
const LEVEL_BINS: usize = 120;
const LEVEL_BOTTOM_DB: f64 = -(LEVEL_BINS as f64);
const NOISE_FLOOR_PERCENT: usize = 10;

pub struct Conditioner {
    settle: usize,
    high_pass: Biquad,
    pending: Vec<u8>,
    partial: Vec<u8>,
    echo: Option<EchoPath>,
}

fn high_pass() -> Biquad {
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

    fn with_echo(echo: EchoPath) -> Self {
        Conditioner { echo: Some(echo), ..Conditioner::new() }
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

pub struct Levels {
    streamed: usize,
    counted: usize,
    squares: f64,
    peak: u32,
    clipped: usize,
    blocks: [usize; LEVEL_BINS],
    gain_db: Option<(i32, i32)>,
}

#[derive(Debug)]
pub struct LevelSummary {
    pub streamed: Duration,
    pub counted: Duration,
    pub rms_dbfs: f64,
    pub peak_dbfs: f64,
    pub floor_dbfs: f64,
    pub clipped: usize,
    pub gain_db: (i32, i32),
}

fn dbfs(value: f64) -> f64 {
    20.0 * (value / FULL_SCALE).log10()
}

impl Levels {
    pub fn new() -> Self {
        Levels { streamed: 0, counted: 0, squares: 0.0, peak: 0, clipped: 0, blocks: [0; LEVEL_BINS], gain_db: None }
    }

    fn stream(&mut self, block: &[u8], gain_db: i32) {
        self.streamed += block.len() / 2;
        self.gain_db = Some(self.gain_db.map_or((gain_db, gain_db), |(low, high)| (low.min(gain_db), high.max(gain_db))));
    }

    pub fn hold(&mut self, block: &[u8], gain_db: i32) {
        self.stream(block, gain_db);
    }

    pub fn add(&mut self, block: &[u8], gain_db: i32) {
        self.stream(block, gain_db);
        let samples: Vec<i16> = block.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
        if samples.iter().all(|&sample| sample == 0) {
            return;
        }
        let squares: f64 = samples.iter().map(|&sample| (sample as f64).powi(2)).sum();
        self.counted += samples.len();
        self.squares += squares;
        self.peak = samples.iter().map(|sample| sample.unsigned_abs() as u32).fold(self.peak, u32::max);
        self.clipped += samples.iter().filter(|&&sample| sample == i16::MAX || sample == i16::MIN).count();
        let level = dbfs((squares / samples.len() as f64).sqrt());
        let bin = ((level - LEVEL_BOTTOM_DB).floor().max(0.0) as usize).min(LEVEL_BINS - 1);
        self.blocks[bin] += 1;
    }

    pub fn finish(&mut self) -> Option<LevelSummary> {
        if self.streamed == 0 {
            return None;
        }
        let seconds = |samples: usize| Duration::from_secs_f64(samples as f64 / SAMPLE_RATE as f64);
        let mut summary = LevelSummary {
            streamed: seconds(self.streamed),
            counted: seconds(self.counted),
            rms_dbfs: f64::NEG_INFINITY,
            peak_dbfs: f64::NEG_INFINITY,
            floor_dbfs: f64::NEG_INFINITY,
            clipped: self.clipped,
            gain_db: self.gain_db.unwrap_or_default(),
        };
        if self.counted > 0 {
            summary.rms_dbfs = dbfs((self.squares / self.counted as f64).sqrt());
            summary.peak_dbfs = dbfs(self.peak as f64);
            let total: usize = self.blocks.iter().sum();
            let rank = (total * NOISE_FLOOR_PERCENT).div_ceil(100).max(1);
            let mut seen = 0;
            let bin = self.blocks.iter().position(|&count| {
                seen += count;
                seen >= rank
            });
            summary.floor_dbfs = LEVEL_BOTTOM_DB + bin.unwrap_or(0) as f64;
        }
        *self = Levels::new();
        Some(summary)
    }
}

impl std::fmt::Display for LevelSummary {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(formatter, "{:.1} s, counted {:.1} s", self.streamed.as_secs_f64(), self.counted.as_secs_f64())?;
        if self.counted > Duration::ZERO {
            write!(formatter, ", rms {:.1} dBFS, peak {:.1} dBFS, floor {:.0} dBFS, clipped {}", self.rms_dbfs, self.peak_dbfs, self.floor_dbfs, self.clipped)?;
        }
        match self.gain_db {
            (low, high) if low == high => write!(formatter, ", gain {low} dB"),
            (low, high) => write!(formatter, ", gain {low}–{high} dB"),
        }
    }
}

pub struct Capture {
    child: Child,
    reader: Option<JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
    reference: Option<Reference>,
    watcher: Option<JoinHandle<()>>,
}

impl Capture {
    pub fn open(
        gain: impl Fn() -> i32 + Send + 'static,
        echo_cancellation: Option<Preset>,
        deliver: impl Fn(Vec<u8>) -> bool + Send + 'static,
        ended: impl FnOnce(&AtomicBool) + Send + 'static,
    ) -> io::Result<Self> {
        let (rate, channels) = (SAMPLE_RATE.to_string(), CAPTURE_CHANNELS.to_string());
        let mut arguments = vec!["-q", "-D", CAPTURE_DEVICE, "-t", "raw", "-f", "S32_LE", "-r", &rate, "-c", &channels];
        if echo_cancellation.is_some() {
            arguments.extend(["-F", echo::PERIOD_MICROSECONDS, "-B", echo::BUFFER_MICROSECONDS]);
        }
        let mut child = Command::new("arecord")
            .args(&arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(if echo_cancellation.is_some() { Stdio::piped() } else { Stdio::inherit() })
            .spawn()?;
        let Some(mut stdout) = child.stdout.take() else {
            stop(&mut child);
            return Err(io::Error::other("arecord has no output"));
        };
        let mut conditioner = Conditioner::new();
        let mut reference = None;
        let mut watcher = None;
        if let Some(preset) = echo_cancellation {
            let microphone_overrun = Arc::new(AtomicBool::new(false));
            if let Some(stderr) = child.stderr.take() {
                match echo::watch_overruns(stderr, "voice-capture-log", microphone_overrun.clone()) {
                    Ok(thread) => watcher = Some(thread),
                    Err(error) => {
                        stop(&mut child);
                        return Err(error);
                    }
                }
            }
            match open_reference() {
                Ok((opened, loopback, reference_overrun)) => {
                    conditioner = Conditioner::with_echo(EchoPath::new(preset, loopback, vec![microphone_overrun, reference_overrun]));
                    reference = Some(opened);
                }
                Err(error) => crate::log_warning!("voice: cannot open the speaker loopback, echo cancellation off: {error}"),
            }
        }
        let stopping = Arc::new(AtomicBool::new(false));
        let stopped = stopping.clone();
        let reader = thread::Builder::new().name("voice-capture".into()).spawn(move || {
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
            Ok(reader) => Ok(Capture { child, reader: Some(reader), stopping, reference, watcher }),
            Err(error) => {
                stop(&mut child);
                if let Some(watcher) = watcher {
                    let _ = watcher.join();
                }
                if let Some(mut reference) = reference {
                    stop(&mut reference.child);
                    for thread in reference.threads {
                        let _ = thread.join();
                    }
                }
                Err(error)
            }
        }
    }
}

fn open_reference() -> io::Result<(Reference, SharedLoopback, Arc<AtomicBool>)> {
    let (rate, channels) = (echo::REFERENCE_RATE.to_string(), echo::REFERENCE_CHANNELS.to_string());
    let mut child = Command::new("arecord")
        .args(["-q", "-D", echo::REFERENCE_DEVICE, "-t", "raw", "-f", "S16_LE", "-r", &rate, "-c", &channels, "-F", echo::PERIOD_MICROSECONDS, "-B", echo::BUFFER_MICROSECONDS])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        stop(&mut child);
        return Err(io::Error::other("arecord has no output"));
    };
    let loopback = SharedLoopback::default();
    let overrun = Arc::new(AtomicBool::new(false));
    let shared = loopback.clone();
    let conditioner = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
    let mut threads = Vec::new();
    let spawned = thread::Builder::new()
        .name("voice-reference".into())
        .spawn(move || echo::read_reference(stdout, conditioner, &shared))
        .map(|reader| threads.push(reader))
        .and_then(|()| echo::watch_overruns(stderr, "voice-reference-log", overrun.clone()))
        .map(|watcher| threads.push(watcher));
    if let Err(error) = spawned {
        stop(&mut child);
        for thread in threads {
            let _ = thread.join();
        }
        return Err(error);
    }
    Ok((Reference { child, threads }, loopback, overrun))
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        stop(&mut self.child);
        if let Some(reference) = &mut self.reference {
            stop(&mut reference.child);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
        if let Some(reference) = self.reference.take() {
            for thread in reference.threads {
                let _ = thread.join();
            }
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

    fn block(samples: impl IntoIterator<Item = i16>) -> Vec<u8> {
        samples.into_iter().flat_map(i16::to_le_bytes).collect()
    }

    fn sine(amplitude: f64, samples: usize) -> Vec<u8> {
        block((0..samples).map(|index| (amplitude * (2.0 * std::f64::consts::PI * 1_000.0 * index as f64 / SAMPLE_RATE as f64).sin()).round() as i16))
    }

    #[test]
    fn a_sine_at_minus_twenty_dbfs_peak_reads_its_rms_and_peak() {
        let mut levels = Levels::new();
        let tone = sine(FULL_SCALE / 10.0, SAMPLE_RATE as usize);
        for chunk in tone.chunks(CHUNK_SAMPLES * 2) {
            levels.add(chunk, 18);
        }
        let summary = levels.finish().unwrap();
        assert!((summary.rms_dbfs + 23.01).abs() < 0.05, "{}", summary.rms_dbfs);
        assert!((summary.peak_dbfs + 20.0).abs() < 0.05, "{}", summary.peak_dbfs);
        assert_eq!(summary.floor_dbfs, -24.0);
        assert_eq!(summary.clipped, 0);
        assert_eq!(summary.gain_db, (18, 18));
        assert_eq!(summary.streamed, Duration::from_secs(1));
        assert_eq!(summary.counted, Duration::from_secs(1));
    }

    #[test]
    fn counts_samples_at_either_rail_as_clipped() {
        let mut levels = Levels::new();
        levels.add(&block([i16::MAX, i16::MIN, 100, i16::MAX, -32_767]), 0);
        let summary = levels.finish().unwrap();
        assert_eq!(summary.clipped, 3);
        assert_eq!(summary.peak_dbfs, 0.0);
    }

    #[test]
    fn zero_blocks_count_as_streamed_but_not_in_the_levels() {
        let mut levels = Levels::new();
        let quiet = sine(FULL_SCALE / 700.0, CHUNK_SAMPLES);
        let loud = sine(FULL_SCALE / 10.0, CHUNK_SAMPLES);
        let silence = block(vec![0; CHUNK_SAMPLES]);
        for chunk in [&quiet, &silence, &loud, &silence, &silence, &loud, &loud, &loud, &loud, &loud, &loud, &loud] {
            levels.add(chunk, 0);
        }
        let summary = levels.finish().unwrap();
        assert_eq!(summary.streamed, Duration::from_secs_f64(12.0 * CHUNK_SAMPLES as f64 / SAMPLE_RATE as f64));
        assert_eq!(summary.counted, Duration::from_secs_f64(9.0 * CHUNK_SAMPLES as f64 / SAMPLE_RATE as f64));
        assert_eq!(summary.floor_dbfs, -60.0);
        assert!(summary.rms_dbfs > -24.0, "{}", summary.rms_dbfs);
    }

    #[test]
    fn the_noise_floor_is_the_tenth_percentile_of_block_levels() {
        let mut levels = Levels::new();
        let quiet = sine(FULL_SCALE / 700.0, CHUNK_SAMPLES);
        let loud = sine(FULL_SCALE / 10.0, CHUNK_SAMPLES);
        for index in 0..20 {
            levels.add(if index < 2 { &quiet } else { &loud }, 0);
        }
        assert_eq!(levels.finish().unwrap().floor_dbfs, -60.0);
        for index in 0..20 {
            levels.add(if index < 1 { &quiet } else { &loud }, 0);
        }
        assert_eq!(levels.finish().unwrap().floor_dbfs, -24.0);
    }

    #[test]
    fn nothing_streamed_gives_no_summary_and_finish_starts_a_new_run() {
        let mut levels = Levels::new();
        assert!(levels.finish().is_none());
        levels.add(&sine(FULL_SCALE / 10.0, CHUNK_SAMPLES), 0);
        assert!(levels.finish().is_some());
        assert!(levels.finish().is_none());
    }

    #[test]
    fn an_all_zero_run_reports_only_its_duration_and_gain() {
        let mut levels = Levels::new();
        levels.add(&block(vec![0; SAMPLE_RATE as usize / 2]), 24);
        let summary = levels.finish().unwrap();
        assert_eq!(summary.counted, Duration::ZERO);
        assert_eq!(summary.clipped, 0);
        assert_eq!(summary.to_string(), "0.5 s, counted 0.0 s, gain 24 dB");
    }

    #[test]
    fn the_summary_is_one_compact_line() {
        let summary = LevelSummary {
            streamed: Duration::from_millis(4_200),
            counted: Duration::from_millis(3_100),
            rms_dbfs: -32.14,
            peak_dbfs: -8.36,
            floor_dbfs: -58.0,
            clipped: 2,
            gain_db: (24, 24),
        };
        assert_eq!(summary.to_string(), "4.2 s, counted 3.1 s, rms -32.1 dBFS, peak -8.4 dBFS, floor -58 dBFS, clipped 2, gain 24 dB");
    }

    #[test]
    fn held_blocks_count_only_as_streamed() {
        let mut levels = Levels::new();
        let quiet = sine(FULL_SCALE / 700.0, CHUNK_SAMPLES);
        let echo = sine(FULL_SCALE / 2.0, CHUNK_SAMPLES);
        levels.add(&quiet, 12);
        levels.hold(&echo, 12);
        levels.hold(&echo, 12);
        levels.add(&quiet, 12);
        let summary = levels.finish().unwrap();
        assert_eq!(summary.streamed, Duration::from_secs_f64(4.0 * CHUNK_SAMPLES as f64 / SAMPLE_RATE as f64));
        assert_eq!(summary.counted, Duration::from_secs_f64(2.0 * CHUNK_SAMPLES as f64 / SAMPLE_RATE as f64));
        assert!(summary.peak_dbfs < -55.0, "{}", summary.peak_dbfs);
    }

    #[test]
    fn a_gain_change_during_a_run_logs_its_range() {
        let mut levels = Levels::new();
        let quiet = sine(FULL_SCALE / 700.0, CHUNK_SAMPLES);
        levels.add(&quiet, 24);
        levels.hold(&quiet, 12);
        levels.add(&quiet, 18);
        let summary = levels.finish().unwrap();
        assert_eq!(summary.gain_db, (12, 24));
        assert!(summary.to_string().ends_with(", gain 12–24 dB"), "{summary}");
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
