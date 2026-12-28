use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use std::thread::{self, JoinHandle};

use super::aec::Preset;
use super::echo::{self, EchoPath, Reference, ReferenceConditioner, SharedLoopback};
use super::levels::{OutMeter, Tap};
use super::measure::{self, InjectedInput};
use super::microphone::{high_pass, Chunk, Conditioner, Meter, CAPTURE_CHANNELS, CAPTURE_SAMPLE_BYTES, SETTLE_SAMPLES};
use super::prelude::{self, Depth, Ended, Feed, Outlet, Report, Shared, Status, Writer};
use super::sounds::Thinking;
use super::trouble::{self, Notify};
use crate::media::{Claim, Format, Speaker, Tuning, CEILING_DBFS};

pub use super::microphone::{CHUNK_SAMPLES, SAMPLE_RATE};

pub const VOICE_FORMAT: Format = Format { rate: SAMPLE_RATE, channels: 1 };

const CAPTURE_DEVICE: &str = "hw:CARD=PDM,DEV=0";
const PLAYBACK_DEVICE: &str = "plughw:CARD=Pro,DEV=0";
const PLAYBACK_START_MICROSECONDS: &str = "100000";
const PRELUDE_PERIOD_MICROSECONDS: &str = "10000";
const PRELUDE_START_MICROSECONDS: &str = "30000";
const REAP_POLL: Duration = Duration::from_millis(20);
const FULL_SCALE: f64 = 32_768.0;
const LEVEL_BINS: usize = 120;
const LEVEL_BOTTOM_DB: f64 = -(LEVEL_BINS as f64);
const NOISE_FLOOR_PERCENT: usize = 10;
const SPEECH_ABOVE_FLOOR_DB: f64 = 8.0;
const SPEECH_LOWEST_DBFS: f64 = -65.0;
const SPEECH_RUN_BLOCKS: usize = 3;

pub struct Levels {
    streamed: usize,
    counted: usize,
    squares: f64,
    peak: u32,
    limited: usize,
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
    pub limited: usize,
    pub gain_db: (i32, i32),
}

fn limiter_ceiling() -> u16 {
    (10f64.powf(CEILING_DBFS / 20.0) * FULL_SCALE).floor() as u16
}

fn dbfs(value: f64) -> f64 {
    20.0 * (value / FULL_SCALE).log10()
}

impl Levels {
    pub fn new() -> Self {
        Levels { streamed: 0, counted: 0, squares: 0.0, peak: 0, limited: 0, blocks: [0; LEVEL_BINS], gain_db: None }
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
        let ceiling = limiter_ceiling();
        self.limited += samples.iter().filter(|&&sample| sample.unsigned_abs() >= ceiling).count();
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
            limited: self.limited,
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
            write!(formatter, ", rms {:.1} dBFS, peak {:.1} dBFS, floor {:.0} dBFS, limited {}", self.rms_dbfs, self.peak_dbfs, self.floor_dbfs, self.limited)?;
        }
        match self.gain_db {
            (low, high) if low == high => write!(formatter, ", gain {low} dB"),
            (low, high) => write!(formatter, ", gain {low}–{high} dB"),
        }
    }
}

pub struct SpeechDetector {
    blocks: Vec<(Instant, Option<f64>)>,
    quietest: f64,
    zeros: bool,
    peak: u32,
}

#[derive(Debug)]
pub struct SpeechCheck {
    pub last_speech: Option<Instant>,
    pub peak_dbfs: f64,
    pub loudest_block_dbfs: f64,
    pub threshold_dbfs: f64,
}

impl SpeechDetector {
    pub fn new() -> Self {
        SpeechDetector { blocks: Vec::new(), quietest: f64::INFINITY, zeros: false, peak: 0 }
    }

    pub fn clear(&mut self) {
        *self = SpeechDetector::new();
    }

    pub fn add(&mut self, now: Instant, block: &[u8]) -> bool {
        let samples: Vec<i16> = block.as_chunks::<2>().0.iter().map(|&pair| i16::from_le_bytes(pair)).collect();
        self.peak = samples.iter().map(|sample| sample.unsigned_abs() as u32).fold(self.peak, u32::max);
        let level = (!samples.is_empty() && samples.iter().any(|&sample| sample != 0))
            .then(|| dbfs((samples.iter().map(|&sample| (sample as f64).powi(2)).sum::<f64>() / samples.len() as f64).sqrt()));
        self.blocks.push((now, level));
        match level {
            Some(level) => self.quietest = self.quietest.min(level),
            None => self.zeros = true,
        }
        level.is_some_and(|level| level >= self.threshold())
    }

    fn threshold(&self) -> f64 {
        if self.zeros {
            SPEECH_LOWEST_DBFS
        } else {
            (self.quietest + SPEECH_ABOVE_FLOOR_DB).max(SPEECH_LOWEST_DBFS)
        }
    }

    pub fn check(&self) -> SpeechCheck {
        let threshold_dbfs = self.threshold();
        let mut run = 0;
        let mut heard = false;
        let mut last_speech = None;
        for &(at, level) in &self.blocks {
            if level.is_some_and(|level| level >= threshold_dbfs) {
                run += 1;
                heard |= run >= SPEECH_RUN_BLOCKS;
                last_speech = Some(at);
            } else {
                run = 0;
            }
        }
        SpeechCheck {
            last_speech: last_speech.filter(|_| heard),
            peak_dbfs: if self.peak > 0 { dbfs(self.peak as f64) } else { f64::NEG_INFINITY },
            loudest_block_dbfs: self.blocks.iter().filter_map(|&(_, level)| level).fold(f64::NEG_INFINITY, f64::max),
            threshold_dbfs,
        }
    }
}

impl std::fmt::Display for SpeechCheck {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(formatter, "peak {:.1} dBFS, loudest block {:.1} dBFS, speech from {:.1} dBFS", self.peak_dbfs, self.loudest_block_dbfs, self.threshold_dbfs)
    }
}

pub struct Capture {
    child: Option<Child>,
    reader: Option<JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
    reference: Option<Reference>,
    watcher: Option<JoinHandle<()>>,
    test_input: Option<Arc<AtomicBool>>,
}

const CAPTURE_STATUS: &str = "/proc/asound/PDM/pcm0c/sub0/status";

struct CaptureClock {
    owner: u32,
    received: u64,
    trigger: Option<String>,
}

impl CaptureClock {
    fn backlog(&mut self, length: usize, status: &str) -> Option<usize> {
        self.received += length as u64;
        let frame = (CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES) as u64;
        let hardware = self.position(status)?;
        usize::try_from(hardware.checked_sub(self.received / frame)?.checked_mul(frame)?).ok()
    }

    fn position(&mut self, status: &str) -> Option<u64> {
        let field = |name| status.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == name).then(|| value.trim())
        });
        if field("state")? != "RUNNING" || field("owner_pid")?.parse::<u32>().ok()? != self.owner {
            return None;
        }
        let trigger = field("trigger_time")?;
        if self.trigger.get_or_insert_with(|| trigger.to_owned()) != trigger {
            return None;
        }
        field("hw_ptr")?.parse().ok()
    }
}

fn spawn_reader(
    mut source: impl Read + Send + 'static,
    mut conditioner: Conditioner,
    gain: impl Fn() -> i32 + Send + 'static,
    mut backlog: impl FnMut(usize) -> Option<usize> + Send + 'static,
    deliver: impl Fn(Chunk) -> bool + Send + 'static,
    ended: impl FnOnce(&AtomicBool) + Send + 'static,
    stopping: Arc<AtomicBool>,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new().name("voice-capture".into()).spawn(move || {
        let mut buffer = vec![0u8; CHUNK_SAMPLES * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES];
        loop {
            match source.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(length) => {
                    let read_at = Instant::now();
                    let Some(queued) = backlog(length) else {
                        crate::log_warning!("voice: capture timing unavailable, closing microphone");
                        break;
                    };
                    for chunk in conditioner.push_at(&buffer[..length], gain(), read_at, queued) {
                        if !deliver(chunk) {
                            return;
                        }
                    }
                }
            }
        }
        if !stopping.load(Ordering::SeqCst) {
            ended(&stopping);
        }
    })
}

impl Capture {
    pub fn injected(&self) -> bool {
        self.test_input.is_some()
    }

    pub fn start_test_input(&self) {
        if let Some(feeding) = &self.test_input {
            feeding.store(true, Ordering::SeqCst);
        }
    }

    pub fn pause_test_input(&self) {
        if let Some(feeding) = &self.test_input {
            feeding.store(false, Ordering::SeqCst);
        }
    }

    pub fn open(
        gain: impl Fn() -> i32 + Send + 'static,
        echo_cancellation: Option<Preset>,
        injection: Option<measure::Injection>,
        meter: Meter,
        trouble: Notify,
        deliver: impl Fn(Chunk) -> bool + Send + 'static,
        ended: impl FnOnce(&AtomicBool) + Send + 'static,
    ) -> io::Result<Self> {
        if let Some((injection, file)) = injection.and_then(|injection| Some((injection, measure::take_input(Path::new(measure::TEST_DIRECTORY), injection)?))) {
            crate::log_info!("voice: capture from the test input");
            let stopping = Arc::new(AtomicBool::new(false));
            let feeding = Arc::new(AtomicBool::new(injection == measure::Injection::WakeWord));
            let input = InjectedInput::new(file, feeding.clone(), stopping.clone());
            let reader = spawn_reader(input, Conditioner::new().metered(meter), gain, |_| Some(0), deliver, ended, stopping.clone())?;
            return Ok(Capture { child: None, reader: Some(reader), stopping, reference: None, watcher: None, test_input: Some(feeding) });
        }
        let (rate, channels) = (SAMPLE_RATE.to_string(), CAPTURE_CHANNELS.to_string());
        let arguments = ["-q", "-D", CAPTURE_DEVICE, "-t", "raw", "-f", "S32_LE", "-r", &rate, "-c", &channels, "-F", echo::PERIOD_MICROSECONDS, "-B", echo::BUFFER_MICROSECONDS];
        let mut child = Command::new("arecord")
            .args(&arguments)
            .arg("--fatal-errors")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let Some(stdout) = child.stdout.take() else {
            stop(&mut child);
            return Err(io::Error::other("arecord has no output"));
        };
        let mut conditioner = Conditioner::new();
        let mut reference = None;
        let microphone_overrun = Arc::new(AtomicBool::new(false));
        let watcher = match child.stderr.take().map(|stderr| watch_overruns(stderr, "voice-capture-log", microphone_overrun.clone(), trouble.clone())).transpose() {
            Ok(watcher) => watcher,
            Err(error) => {
                stop(&mut child);
                return Err(error);
            }
        };
        if let Some(preset) = echo_cancellation {
            match open_reference(trouble) {
                Ok((opened, loopback, reference_overrun)) => {
                    conditioner = Conditioner::with_echo(EchoPath::new(preset, loopback, vec![microphone_overrun, reference_overrun]));
                    reference = Some(opened);
                }
                Err(error) => crate::log_warning!("voice: cannot open the speaker loopback, echo cancellation off: {error}"),
            }
        }
        let stopping = Arc::new(AtomicBool::new(false));
        let mut clock = CaptureClock { owner: child.id(), received: 0, trigger: None };
        let backlog = move |length| clock.backlog(length, &std::fs::read_to_string(CAPTURE_STATUS).ok()?);
        match spawn_reader(stdout, conditioner.metered(meter), gain, backlog, deliver, ended, stopping.clone()) {
            Ok(reader) => Ok(Capture { child: Some(child), reader: Some(reader), stopping, reference, watcher, test_input: None }),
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

fn open_reference(trouble: Notify) -> io::Result<(Reference, SharedLoopback, Arc<AtomicBool>)> {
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
        .and_then(|()| watch_overruns(stderr, "voice-reference-log", overrun.clone(), trouble))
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

fn watch_overruns(stderr: ChildStderr, name: &'static str, overrun: Arc<AtomicBool>, notify: Notify) -> io::Result<JoinHandle<()>> {
    trouble::watch(stderr, name, notify, move |line| {
        if line.contains("overrun") {
            overrun.store(true, Ordering::SeqCst);
        }
    })
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        if let Some(child) = &mut self.child {
            stop(child);
        }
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

pub struct FirstWritten {
    at: Arc<OnceLock<Instant>>,
    then: Box<dyn Fn() + Send>,
}

impl FirstWritten {
    pub fn new(then: impl Fn() + Send + 'static) -> Self {
        FirstWritten { at: Arc::new(OnceLock::new()), then: Box::new(then) }
    }

    pub fn set(&self, now: Instant) {
        if self.at.set(now).is_ok() {
            (self.then)();
        }
    }

    #[cfg(test)]
    pub fn get(&self) -> Option<&Instant> {
        self.at.get()
    }
}

pub struct Playback {
    samples: Option<Sender<Feed>>,
    writer: Option<JoinHandle<()>>,
    child: Arc<Mutex<Option<Child>>>,
    stopping: Arc<AtomicBool>,
    first_written: Arc<OnceLock<Instant>>,
    prelude: Option<Arc<Shared>>,
    _speaker: Claim,
}

struct Player {
    child: Child,
    stdin: ChildStdin,
}

fn aplay_arguments(format: Format, prelude: bool) -> Vec<String> {
    let rate = format.rate.to_string();
    let channels = format.channels.to_string();
    let mut arguments = vec!["-q", "-D", PLAYBACK_DEVICE, "-t", "raw", "-f", "S16_LE", "-r", &rate, "-c", &channels];
    if prelude {
        arguments.extend(["-F", PRELUDE_PERIOD_MICROSECONDS, "-R", PRELUDE_START_MICROSECONDS]);
    } else {
        arguments.extend(["-R", PLAYBACK_START_MICROSECONDS]);
    }
    arguments.into_iter().map(str::to_string).collect()
}

fn spawn_player(format: Format, prelude: bool) -> io::Result<Player> {
    let mut child = Command::new("aplay")
        .args(aplay_arguments(format, prelude))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let Some(stdin) = child.stdin.take() else {
        stop(&mut child);
        return Err(io::Error::other("aplay has no input"));
    };
    Ok(Player { child, stdin })
}

fn piped_bytes_of(descriptor: std::os::fd::RawFd) -> Option<usize> {
    let mut bytes: libc::c_int = 0;
    let read = unsafe { libc::ioctl(descriptor, libc::FIONREAD as _, &mut bytes) };
    (read == 0).then(|| usize::try_from(bytes).unwrap_or(0))
}

fn piped_samples(stdin: &impl AsRawFd) -> Option<usize> {
    piped_bytes_of(stdin.as_raw_fd()).map(|bytes| bytes / 2)
}

impl Playback {
    pub fn start(speaker: Claim, format: Format, tap: Option<File>, levels: Option<Tap>, trouble: Notify, written: impl Fn() + Send + 'static, finished: impl FnOnce(&AtomicBool, bool) + Send + 'static) -> io::Result<Self> {
        let Player { mut child, stdin } = spawn_player(format, false)?;
        if let Some(stderr) = child.stderr.take() {
            if let Err(error) = trouble::watch(stderr, "voice-playback-log", trouble, |_| {}) {
                stop(&mut child);
                return Err(error);
            }
        }
        let owner = child.id();
        Playback::run(speaker, child, None, written, finished, move |received, output, first_written, _| write_all(stdin, received, output, format, tap, first_written, OutMeter::new(levels, format), owner))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_prelude(speaker: Claim, thinking: Thinking, set: &'static str, stream_tap: Option<File>, levels: Option<Tap>, trouble: Notify, written: impl Fn() + Send + 'static, finished: impl FnOnce(&AtomicBool, bool) + Send + 'static) -> io::Result<Self> {
        let Player { mut child, stdin } = spawn_player(VOICE_FORMAT, true)?;
        let shared = Arc::new(Shared::new(set));
        let watcher = match child.stderr.take().map(|stderr| prelude::count_underruns(stderr, shared.report.clone(), trouble)).transpose() {
            Ok(watcher) => watcher,
            Err(error) => {
                stop(&mut child);
                return Err(error);
            }
        };
        let owner = child.id();
        let writing = shared.clone();
        Playback::run(speaker, child, Some(shared), written, finished, move |received, output, first_written, stopping| {
            let mut status = Status::new(owner);
            let mut depth = || Depth { device: status.read(), piped: piped_samples(&stdin) };
            let mut outlet = Outlet::new(&stdin, output, stream_tap, first_written, &writing, levels);
            let mut writer = Writer::new(thinking, Instant::now());
            if let Some(hold) = measure::filler_hold_samples() {
                writer.set_hold(hold);
            }
            let delivered = prelude::drive(writer, &received, stopping, &mut depth, &mut outlet).is_ok();
            drop(stdin);
            if let Some(watcher) = watcher {
                let _ = watcher.join();
            }
            delivered
        })
    }

    fn run(
        speaker: Claim,
        child: Child,
        prelude: Option<Arc<Shared>>,
        written: impl Fn() + Send + 'static,
        finished: impl FnOnce(&AtomicBool, bool) + Send + 'static,
        write: impl FnOnce(Receiver<Feed>, &Speaker, &FirstWritten, &AtomicBool) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let child = Arc::new(Mutex::new(Some(child)));
        let (samples, received) = mpsc::channel();
        let output = speaker.speaker();
        let waiting = child.clone();
        let stopping = Arc::new(AtomicBool::new(false));
        let stopped = stopping.clone();
        let first = FirstWritten::new(written);
        let first_written = first.at.clone();
        let writer = thread::Builder::new().name("voice-playback".into()).spawn(move || {
            let delivered = write(received, &output, &first, &stopped);
            let exited = reap(&waiting);
            if !stopped.load(Ordering::SeqCst) {
                finished(&stopped, delivered && exited);
            }
        });
        match writer {
            Ok(writer) => Ok(Playback { samples: Some(samples), writer: Some(writer), child, stopping, first_written, prelude, _speaker: speaker }),
            Err(error) => {
                if let Some(mut child) = child.lock().unwrap().take() {
                    stop(&mut child);
                }
                Err(error)
            }
        }
    }

    fn send(&self, feed: Feed) {
        if let Some(samples) = &self.samples {
            let _ = samples.send(feed);
        }
    }

    pub fn write(&self, data: Vec<u8>) {
        self.send(Feed::Answer(data));
    }

    pub fn finish(&mut self) {
        self.samples = None;
    }

    pub fn first_written(&self) -> Arc<OnceLock<Instant>> {
        self.first_written.clone()
    }

    pub fn preluding(&self) -> bool {
        self.prelude.as_ref().is_some_and(|shared| !shared.taken())
    }

    pub fn report(&self) -> Option<Arc<Mutex<Report>>> {
        self.prelude.as_ref().map(|shared| shared.report.clone())
    }

    pub fn take_for_answer(&self) -> bool {
        self.samples.is_some() && self.prelude.as_ref().is_some_and(|shared| shared.take())
    }

    pub fn play_filler(&self, text: String, key: String, samples: Arc<[i16]>) {
        if let Some(shared) = self.prelude.as_ref().filter(|shared| !shared.taken()) {
            let mut report = shared.report.lock().unwrap();
            report.filler = Some((text, key));
            report.filler_committed = Some(Instant::now());
            drop(report);
            self.send(Feed::Filler(samples));
        }
    }

    pub fn record_answer(&self, tap: Option<File>) {
        if let Some(shared) = &self.prelude {
            *shared.answer_tap.lock().unwrap() = tap;
        }
    }

    pub fn fade_out(&self, ended: Ended) {
        if let Some(shared) = self.prelude.as_ref().filter(|shared| !shared.taken()) {
            shared.ending(ended);
            self.send(Feed::FadeOut(ended));
        }
    }

    pub fn end_with(&self, tone: Vec<u8>) -> bool {
        if !self.take_for_answer() {
            return false;
        }
        if let Some(shared) = &self.prelude {
            shared.ending(Ended::Error);
        }
        self.send(Feed::EndWith(tone));
        true
    }
}

fn reap(child: &Mutex<Option<Child>>) -> bool {
    loop {
        {
            let mut guard = child.lock().unwrap();
            let Some(running) = guard.as_mut() else {
                return false;
            };
            match running.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => {
                    *guard = None;
                    return status.success();
                }
                Err(_) => {
                    *guard = None;
                    return false;
                }
            }
        }
        thread::sleep(REAP_POLL);
    }
}

pub(super) fn record(tap: &mut Option<File>, data: &[u8]) {
    if let Some(file) = tap {
        if let Err(error) = file.write_all(data) {
            crate::log_warning!("voice: cannot write the test answer: {error}");
            *tap = None;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn write_all(mut stdin: ChildStdin, received: Receiver<Feed>, speaker: &Speaker, format: Format, mut tap: Option<File>, first_written: &FirstWritten, mut meter: OutMeter, owner: u32) -> bool {
    let mut tuning = Tuning::new(format.rate, format.channels, speaker.tuned());
    let mut status = Status::new(owner);
    for feed in received {
        let Feed::Answer(data) = feed else {
            continue;
        };
        tuning.set_enabled(speaker.tuned());
        let tuned = tuning.process(&data);
        let depth = meter.measuring().then(|| Depth { device: status.read(), piped: piped_samples(&stdin).map(|samples| samples / usize::from(format.channels) * SAMPLE_RATE as usize / format.rate as usize) });
        if let Some(period) = status.period() {
            meter.set_period(period);
        }
        let before = Instant::now();
        if stdin.write_all(&tuned).is_err() {
            return false;
        }
        if !tuned.is_empty() {
            first_written.set(Instant::now());
        }
        record(&mut tap, &tuned);
        meter.record(before, depth, tuned.len() / 2, &tuned);
    }
    let tail = tuning.tail();
    if stdin.write_all(&tail).is_err() {
        return false;
    }
    record(&mut tap, &tail);
    true
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.samples = None;
        if let Some(shared) = &self.prelude {
            shared.ending(Ended::Killed);
        }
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

pub fn tick() -> Vec<u8> {
    tones(&[(1320.0, 25)])
}

pub fn duration(sound_bytes: usize) -> Duration {
    duration_in(VOICE_FORMAT, sound_bytes)
}

pub fn duration_in(format: Format, bytes: usize) -> Duration {
    Duration::from_secs_f64(bytes as f64 / format.frame_bytes() as f64 / format.rate as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_counts_frames_still_in_the_device_recorder_and_pipe() {
        let mut clock = CaptureClock { owner: 5, received: 0, trigger: None };
        let status = "state: RUNNING\nowner_pid : 5\ntrigger_time: 2.5\nhw_ptr : 2048\nappl_ptr : 1024\n";
        let frame = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        assert_eq!(clock.backlog(frame * 512 - 1, status), Some(frame * 1537));
        assert_eq!(clock.backlog(1, status), Some(frame * 1536));
        assert_eq!(clock.backlog(frame * 1536, status), Some(0));
        assert_eq!(clock.backlog(frame, status), None);
        for bad in ["", &status.replace("RUNNING", "XRUN"), &status.replace("2.5", "3.0"), &status.replace("pid : 5", "pid : 6")] {
            assert_eq!(clock.position(bad), None);
        }
    }

    #[test]
    fn a_reader_pause_cannot_move_a_marker_past_confirmation() {
        let frames = SETTLE_SAMPLES + CHUNK_SAMPLES;
        let mut input = vec![0; frames * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES];
        for frame in input.chunks_exact_mut(CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES).skip(SETTLE_SAMPLES).step_by(4) {
            frame[8..12].copy_from_slice(&(2000i32 << 16).to_le_bytes());
        }
        let (sent, received) = mpsc::channel();
        let (sign, shown) = mpsc::channel();
        let conditioner = Conditioner::new().metered(Box::new(move |_| {
            sign.send(Instant::now()).unwrap();
            thread::sleep(Duration::from_millis(150));
        }));
        let reader = spawn_reader(
            io::Cursor::new(input), conditioner, || 0, |_| Some(0),
            move |chunk| sent.send(chunk).is_ok(), |_| {}, Arc::new(AtomicBool::new(false)),
        ).unwrap();
        reader.join().unwrap();
        let confirmed = shown.recv().unwrap();
        let marker = received.recv().unwrap();
        assert!(marker.stream.iter().any(|&byte| byte != 0));
        use crate::voice::gate::{Gate, Observation};
        let mut gate = Gate::default();
        gate.step(confirmed, Some(Observation {
            run: 1, follow_up: false, confirmed: Some(confirmed), left: 0, display_awake: true, streaming: true,
        }));
        assert!(!gate.admits(marker.captured, false));
        assert!(gate.admits(confirmed + Duration::from_millis(32), false));
    }

    fn mono(chunk: &[u8]) -> Vec<i16> {
        chunk.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect()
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
        assert_eq!(summary.limited, 0);
        assert_eq!(summary.gain_db, (18, 18));
        assert_eq!(summary.streamed, Duration::from_secs(1));
        assert_eq!(summary.counted, Duration::from_secs(1));
    }

    #[test]
    fn counts_samples_at_the_limiter_ceiling_as_limited() {
        let mut levels = Levels::new();
        levels.add(&block([29_204, -29_205, 29_203, i16::MAX, i16::MIN, 100]), 0);
        let summary = levels.finish().unwrap();
        assert_eq!(summary.limited, 4);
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

    const BLOCK: Duration = Duration::from_millis(32);

    fn at(dbfs: f64) -> Vec<u8> {
        sine(FULL_SCALE * std::f64::consts::SQRT_2 * 10f64.powf(dbfs / 20.0), CHUNK_SAMPLES)
    }

    fn detect(start: Instant, blocks: &[&[u8]]) -> SpeechCheck {
        let mut detector = SpeechDetector::new();
        for (index, block) in blocks.iter().enumerate() {
            detector.add(start + BLOCK * index as u32, block);
        }
        detector.check()
    }

    #[test]
    fn a_word_in_the_first_unmuted_blocks_is_heard_against_the_quiet_after_it() {
        let start = Instant::now();
        let (word, room) = (at(-45.0), at(-70.0));
        let mut blocks: Vec<&[u8]> = vec![&word; 4];
        blocks.extend(std::iter::repeat_n(room.as_slice(), 100));
        let check = detect(start, &blocks);
        assert_eq!(check.last_speech, Some(start + BLOCK * 3));
        assert!((check.threshold_dbfs + 62.0).abs() < 0.2, "{}", check.threshold_dbfs);
        assert!((check.loudest_block_dbfs + 45.0).abs() < 0.2, "{}", check.loudest_block_dbfs);
    }

    #[test]
    fn speech_counts_from_eight_db_above_the_quietest_block() {
        let start = Instant::now();
        let room = at(-62.0);
        let (above, below) = (at(-52.0), at(-56.0));
        assert!(detect(start, &[&room, &above, &above, &above, &room]).last_speech.is_some());
        assert!(detect(start, &[&room, &below, &below, &below, &room]).last_speech.is_none());
    }

    #[test]
    fn quiet_speech_counts_from_minus_sixty_five_dbfs_in_a_quiet_room() {
        let start = Instant::now();
        let room = at(-76.0);
        assert!(detect(start, &[&room, &at(-63.0), &at(-63.0), &at(-63.0)]).last_speech.is_some());
        assert!(detect(start, &[&room, &at(-67.0), &at(-67.0), &at(-67.0)]).last_speech.is_none());
    }

    #[test]
    fn knocks_and_clicks_are_not_speech() {
        let start = Instant::now();
        let (room, knock) = (at(-70.0), at(-30.0));
        assert!(detect(start, &[&room, &knock, &room, &knock, &room, &knock, &knock, &room]).last_speech.is_none());
        assert!(detect(start, &[&room, &knock, &knock, &knock, &room]).last_speech.is_some());
    }

    #[test]
    fn an_injected_file_with_zero_padding_uses_the_absolute_threshold() {
        let start = Instant::now();
        let zeros = block(vec![0; CHUNK_SAMPLES]);
        let word = at(-60.0);
        let check = detect(start, &[&zeros, &word, &word, &word, &zeros]);
        assert_eq!(check.last_speech, Some(start + BLOCK * 3));
        assert_eq!(check.threshold_dbfs, -65.0);
        assert!(detect(start, &[&zeros, &at(-70.0), &at(-70.0), &at(-70.0), &zeros]).last_speech.is_none());
        let silence = detect(start, &[&zeros, &zeros]);
        assert!(silence.last_speech.is_none());
        assert_eq!(silence.peak_dbfs, f64::NEG_INFINITY);
    }

    #[test]
    fn a_steady_sound_is_not_speech() {
        let hum = at(-40.0);
        assert!(detect(Instant::now(), &vec![hum.as_slice(); 100]).last_speech.is_none());
    }

    #[test]
    fn each_new_block_is_judged_against_the_floor_so_far() {
        let start = Instant::now();
        let mut detector = SpeechDetector::new();
        assert!(!detector.add(start, &at(-70.0)));
        assert!(detector.add(start + BLOCK, &at(-50.0)));
        assert!(!detector.add(start + BLOCK * 2, &at(-66.0)));
        assert!(!detector.add(start + BLOCK * 3, &block(vec![0; CHUNK_SAMPLES])));
        detector.clear();
        assert!(detector.check().last_speech.is_none());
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
        assert_eq!(summary.limited, 0);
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
            limited: 2,
            gain_db: (24, 24),
        };
        assert_eq!(summary.to_string(), "4.2 s, counted 3.1 s, rms -32.1 dBFS, peak -8.4 dBFS, floor -58 dBFS, limited 2, gain 24 dB");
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

    #[test]
    fn only_a_prelude_stream_has_a_short_period_and_start() {
        let plain = "-q -D plughw:CARD=Pro,DEV=0 -t raw -f S16_LE -r 16000 -c 1 -R 100000";
        assert_eq!(aplay_arguments(VOICE_FORMAT, false).join(" "), plain);
        assert_eq!(aplay_arguments(VOICE_FORMAT, true).join(" "), "-q -D plughw:CARD=Pro,DEV=0 -t raw -f S16_LE -r 16000 -c 1 -F 10000 -R 30000");
        assert_eq!(aplay_arguments(Format { rate: 48_000, channels: 2 }, false).join(" "), "-q -D plughw:CARD=Pro,DEV=0 -t raw -f S16_LE -r 48000 -c 2 -R 100000");
    }
}
