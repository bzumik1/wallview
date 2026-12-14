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
use super::echo::{self, Reference, ReferenceConditioner, SharedLoopback};
use super::levels::{OutMeter, Tap};
use super::measure::{self, InjectedInput};
use super::microphone::{high_pass, reference_wanted, wiring, Chunk, Conditioner, Meter, Suppression, Wiring, CAPTURE_CHANNELS, CAPTURE_SAMPLE_BYTES, SETTLE_SAMPLES};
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
const REFERENCE_RETRY: Duration = Duration::from_secs(5);
const REFERENCE_RETRY_LIMIT: Duration = Duration::from_secs(60);
const REFERENCE_STABLE: Duration = Duration::from_secs(60);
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
    reference: ReferenceSlot,
    watcher: Option<JoinHandle<()>>,
    test_input: Option<Arc<AtomicBool>>,
    listening: bool,
}

type ReferenceSlot = Arc<Mutex<Option<Reference>>>;

#[derive(Default)]
struct Step {
    lost: bool,
    regained: bool,
    attempt: bool,
    verbose: bool,
    wait: Duration,
}

struct Policy {
    next: Instant,
    attempts: u32,
    watching: Option<SharedLoopback>,
    printing: Option<Arc<AtomicBool>>,
    since: Option<Instant>,
    settled: bool,
    warned: bool,
    noisy: bool,
}

impl Policy {
    fn new(now: Instant, opened: Option<SharedLoopback>) -> Self {
        Policy { next: now + REFERENCE_RETRY, attempts: 0, warned: opened.is_none(), noisy: opened.is_some(), watching: opened, printing: None, since: None, settled: false }
    }

    fn step(&mut self, now: Instant, wants: bool) -> Step {
        let mut step = Step::default();
        if self.watching.as_ref().is_some_and(|loopback| loopback.lock().unwrap().received()) {
            self.watching = None;
            self.since = Some(now);
        }
        if !wants {
            if !self.settled && self.since.is_some_and(|at| now.duration_since(at) >= REFERENCE_STABLE) {
                self.settled = true;
                self.noisy = false;
                step.regained = std::mem::take(&mut self.warned);
                if let Some(print) = &self.printing {
                    print.store(true, Ordering::SeqCst);
                }
            }
            return step;
        }
        if self.since.take().is_some_and(|at| now.duration_since(at) >= REFERENCE_STABLE) {
            self.attempts = 0;
        }
        self.watching = None;
        step.lost = !std::mem::replace(&mut self.warned, true);
        step.wait = self.next.saturating_duration_since(now);
        if now >= self.next {
            step.attempt = true;
            step.verbose = !std::mem::replace(&mut self.noisy, true);
            self.next = now + reference_wait(self.attempts);
            self.attempts += 1;
        }
        step
    }

    fn opened(&mut self, loopback: SharedLoopback, printing: Arc<AtomicBool>) {
        self.watching = Some(loopback);
        self.printing = Some(printing);
        self.settled = false;
    }
}

struct Reattach {
    microphone_overrun: Arc<AtomicBool>,
    slot: ReferenceSlot,
    stopping: Arc<AtomicBool>,
    trouble: Notify,
    policy: Policy,
}

impl Reattach {
    fn new(microphone_overrun: Arc<AtomicBool>, slot: ReferenceSlot, stopping: Arc<AtomicBool>, trouble: Notify, opened: Option<SharedLoopback>) -> Self {
        Reattach { microphone_overrun, slot, stopping, trouble, policy: Policy::new(Instant::now(), opened) }
    }

    fn poll(&mut self, conditioner: &mut Conditioner) {
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        let step = self.policy.step(Instant::now(), conditioner.wants_reference());
        if step.regained {
            crate::log_info!("voice: the speaker loopback delivers again, the wake word hears the echo canceller while the panel plays");
        }
        if step.lost {
            crate::log_warning!("voice: the speaker loopback ended or cannot be opened, the wake word hears the plain microphone; trying again in {} s, then at most every {} s", step.wait.as_secs_f64().ceil(), REFERENCE_RETRY_LIMIT.as_secs());
        }
        if !step.attempt {
            return;
        }
        match open_reference(step.verbose, self.trouble.clone()) {
            Ok((reference, loopback, overrun, printing)) => {
                if !self.install(reference) {
                    return;
                }
                self.policy.opened(loopback.clone(), printing);
                conditioner.attach(loopback, vec![self.microphone_overrun.clone(), overrun]);
            }
            Err(error) => {
                if step.verbose {
                    crate::log_warning!("voice: cannot start arecord for the speaker loopback: {error}");
                }
            }
        }
    }

    fn install(&self, reference: Reference) -> bool {
        let mut slot = self.slot.lock().unwrap();
        if self.stopping.load(Ordering::SeqCst) {
            drop(slot);
            retire(reference);
            return false;
        }
        let previous = slot.replace(reference);
        drop(slot);
        if let Some(previous) = previous {
            retire(previous);
        }
        true
    }
}

fn reference_wait(attempts: u32) -> Duration {
    (REFERENCE_RETRY * 2u32.pow(attempts.min(4) + 1)).min(REFERENCE_RETRY_LIMIT)
}

fn retire(mut reference: Reference) {
    stop(&mut reference.child);
    for thread in reference.threads {
        let _ = thread.join();
    }
}

fn spawn_reader(
    mut source: impl Read + Send + 'static,
    mut conditioner: Conditioner,
    mut reattach: Option<Reattach>,
    gain: impl Fn() -> i32 + Send + 'static,
    backlog: impl Fn() -> usize + Send + 'static,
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
                    for chunk in conditioner.begin(&buffer[..length], gain(), backlog()) {
                        if !deliver(chunk) {
                            return;
                        }
                    }
                    for chunk in conditioner.complete() {
                        if !deliver(chunk) {
                            return;
                        }
                    }
                    if let Some(reattach) = &mut reattach {
                        reattach.poll(&mut conditioner);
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

    pub fn listening(&self) -> bool {
        self.listening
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
        listening: Option<Suppression>,
        injection: Option<measure::Injection>,
        meter: Meter,
        trouble: Notify,
        deliver: impl Fn(Chunk) -> bool + Send + 'static,
        ended: impl FnOnce(&AtomicBool) + Send + 'static,
    ) -> io::Result<Self> {
        let wake = listening.is_some();
        if let Some((injection, file)) = injection.and_then(|injection| Some((injection, measure::take_input(Path::new(measure::TEST_DIRECTORY), injection)?))) {
            crate::log_info!("voice: capture from the test input");
            let stopping = Arc::new(AtomicBool::new(false));
            let feeding = Arc::new(AtomicBool::new(injection == measure::Injection::WakeWord));
            let input = InjectedInput::new(file, feeding.clone(), stopping.clone());
            let conditioner = Conditioner::wired(wiring(true, echo_cancellation, wake, false), None).suppressing(listening.clone());
            let reader = spawn_reader(input, conditioner.metered(meter), None, gain, || 0, deliver, ended, stopping.clone())?;
            return Ok(Capture { child: None, reader: Some(reader), stopping, reference: ReferenceSlot::default(), watcher: None, test_input: Some(feeding), listening: wake });
        }
        let (rate, channels) = (SAMPLE_RATE.to_string(), CAPTURE_CHANNELS.to_string());
        let arguments = ["-q", "-D", CAPTURE_DEVICE, "-t", "raw", "-f", "S32_LE", "-r", &rate, "-c", &channels, "-F", echo::PERIOD_MICROSECONDS, "-B", echo::BUFFER_MICROSECONDS];
        let echo_wanted = reference_wanted(false, echo_cancellation, wake);
        let mut child = Command::new("arecord")
            .args(&arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let Some(stdout) = child.stdout.take() else {
            stop(&mut child);
            return Err(io::Error::other("arecord has no output"));
        };
        let slot = ReferenceSlot::default();
        let stopping = Arc::new(AtomicBool::new(false));
        let mut parts = None;
        let overrun = Arc::new(AtomicBool::new(false));
        let watcher = match child.stderr.take().map(|stderr| watch_overruns(stderr, "voice-capture-log", overrun.clone(), Arc::new(AtomicBool::new(true)), trouble.clone())).transpose() {
            Ok(watcher) => watcher,
            Err(error) => {
                stop(&mut child);
                return Err(error);
            }
        };
        if echo_wanted {
            match open_reference(true, trouble.clone()) {
                Ok((opened, loopback, reference_overrun, _)) => {
                    parts = Some((loopback, vec![overrun.clone(), reference_overrun]));
                    *slot.lock().unwrap() = Some(opened);
                }
                Err(error) => {
                    crate::log_warning!("voice: cannot open the speaker loopback, echo cancellation off and the wake word hears the plain microphone: {error}");
                }
            }
        }
        let wiring = wiring(false, echo_cancellation, wake, parts.is_some());
        let reattach = Some(overrun).filter(|_| echo_wanted && matches!(wiring, Wiring::Wake { stream: None })).map(|overrun| Reattach::new(overrun, slot.clone(), stopping.clone(), trouble, parts.as_ref().map(|(loopback, _)| loopback.clone())));
        let conditioner = Conditioner::wired(wiring, parts).suppressing(listening.clone());
        let descriptor = stdout.as_raw_fd();
        match spawn_reader(stdout, conditioner.metered(meter), reattach, gain, move || piped_bytes(descriptor), deliver, ended, stopping.clone()) {
            Ok(reader) => Ok(Capture { child: Some(child), reader: Some(reader), stopping, reference: slot, watcher, test_input: None, listening: wake }),
            Err(error) => {
                stop(&mut child);
                if let Some(watcher) = watcher {
                    let _ = watcher.join();
                }
                if let Some(reference) = slot.lock().unwrap().take() {
                    retire(reference);
                }
                Err(error)
            }
        }
    }
}

fn open_reference(verbose: bool, trouble: Notify) -> io::Result<(Reference, SharedLoopback, Arc<AtomicBool>, Arc<AtomicBool>)> {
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
    let printing = Arc::new(AtomicBool::new(verbose));
    let shared = loopback.clone();
    let conditioner = ReferenceConditioner::new(high_pass(), SETTLE_SAMPLES);
    let mut threads = Vec::new();
    let spawned = thread::Builder::new()
        .name("voice-reference".into())
        .spawn(move || echo::read_reference(stdout, conditioner, &shared))
        .map(|reader| threads.push(reader))
        .and_then(|()| watch_overruns(stderr, "voice-reference-log", overrun.clone(), printing.clone(), trouble))
        .map(|watcher| threads.push(watcher));
    if let Err(error) = spawned {
        stop(&mut child);
        for thread in threads {
            let _ = thread.join();
        }
        return Err(error);
    }
    Ok((Reference { child, threads }, loopback, overrun, printing))
}

fn watch_overruns(stderr: ChildStderr, name: &'static str, overrun: Arc<AtomicBool>, print: Arc<AtomicBool>, notify: Notify) -> io::Result<JoinHandle<()>> {
    trouble::watch_printing(stderr, name, print, notify, move |line| {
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
        let mut reference = self.reference.lock().unwrap().take();
        if let Some(reference) = &mut reference {
            stop(&mut reference.child);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
        if let Some(reference) = reference {
            for thread in reference.threads {
                let _ = thread.join();
            }
        }
        if let Some(late) = self.reference.lock().unwrap().take() {
            retire(late);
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

const PIPE_CAPACITY: usize = 65536;

fn piped_bytes(descriptor: std::os::fd::RawFd) -> usize {
    piped_bytes_of(descriptor).unwrap_or(PIPE_CAPACITY)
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
    fn the_loopback_is_retried_after_5_s_then_10_20_40_and_every_60_s() {
        let waits: Vec<u64> = (0..8).map(|attempts| reference_wait(attempts).as_secs()).collect();
        assert_eq!(waits, [10, 20, 40, 60, 60, 60, 60, 60]);
        assert_eq!(REFERENCE_RETRY.as_secs(), 5);
    }

    fn ended_without_data() -> SharedLoopback {
        let loopback = SharedLoopback::default();
        echo::read_reference(std::io::Cursor::new(Vec::new()), ReferenceConditioner::new(high_pass(), 0), &loopback);
        loopback
    }

    fn delivering() -> SharedLoopback {
        let loopback = SharedLoopback::default();
        echo::deliver(&mut ReferenceConditioner::new(high_pass(), 0), &[0u8; 48], &loopback);
        loopback
    }

    struct Clock {
        policy: Policy,
        now: Instant,
        attempts: Vec<Duration>,
        verbose: usize,
        lost: usize,
        regained: usize,
        start: Instant,
    }

    impl Clock {
        fn new(opened: Option<SharedLoopback>) -> Self {
            let start = Instant::now();
            Clock { policy: Policy::new(start, opened), now: start, attempts: Vec::new(), verbose: 0, lost: 0, regained: 0, start }
        }

        fn tick(&mut self, wants: bool) -> Step {
            self.now += Duration::from_millis(32);
            let step = self.policy.step(self.now, wants);
            self.lost += usize::from(step.lost);
            self.regained += usize::from(step.regained);
            if step.attempt {
                self.attempts.push(self.now - self.start);
                self.verbose += usize::from(step.verbose);
            }
            step
        }

        fn advance(&mut self, seconds: u64) {
            self.now += Duration::from_secs(seconds);
        }
    }

    fn quiet() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    fn attempt(clock: &mut Clock, loopback: SharedLoopback) {
        loop {
            if clock.tick(true).attempt {
                clock.policy.opened(loopback, quiet());
                clock.tick(false);
                return;
            }
        }
    }

    fn gap(clock: &Clock, from: usize) -> f64 {
        (clock.attempts[from + 1] - clock.attempts[from]).as_secs_f64()
    }

    #[test]
    fn a_loopback_that_ends_at_once_on_every_attach_is_retried_every_60_s_and_logged_once() {
        let mut clock = Clock::new(Some(ended_without_data()));
        let mut wants = true;
        for _ in 0..(3600 * 1000 / 32) {
            let step = clock.tick(wants);
            wants = !step.attempt;
            if step.attempt {
                clock.policy.opened(ended_without_data(), quiet());
            }
        }
        assert!((clock.attempts[0].as_secs_f64() - 5.0).abs() < 0.1, "{:?}", clock.attempts[0]);
        for (index, wait) in [10.0, 20.0, 40.0, 60.0, 60.0, 60.0].into_iter().enumerate() {
            assert!((gap(&clock, index) - wait).abs() < 0.2, "{:?}", clock.attempts);
        }
        assert!(clock.attempts.len() > 55);
        assert_eq!((clock.lost, clock.regained, clock.verbose), (1, 0, 0));
    }

    #[test]
    fn a_loopback_that_delivered_for_a_minute_is_retried_at_once_and_the_back_off_starts_again() {
        let mut clock = Clock::new(None);
        attempt(&mut clock, ended_without_data());
        let printing = quiet();
        loop {
            if clock.tick(true).attempt {
                clock.policy.opened(delivering(), printing.clone());
                break;
            }
        }
        clock.tick(false);
        assert_eq!((clock.lost, clock.regained, clock.verbose), (0, 0, 1));
        assert!(!printing.load(Ordering::SeqCst));
        clock.advance(61);
        clock.tick(false);
        assert_eq!((clock.lost, clock.regained), (0, 1));
        assert!(printing.load(Ordering::SeqCst));
        let before = clock.now;
        let step = clock.tick(true);
        assert!(step.lost && step.attempt);
        assert_eq!(step.wait, Duration::ZERO);
        clock.policy.opened(ended_without_data(), quiet());
        clock.tick(false);
        assert!(clock.now - before < Duration::from_secs(1));
        attempt(&mut clock, ended_without_data());
        assert!((gap(&clock, 2) - 10.0).abs() < 0.2, "{:?}", clock.attempts);
        assert_eq!(clock.lost, 1);
    }

    #[test]
    fn a_loopback_that_delivered_for_less_than_a_minute_keeps_the_back_off_going() {
        let mut clock = Clock::new(None);
        attempt(&mut clock, ended_without_data());
        attempt(&mut clock, delivering());
        clock.tick(false);
        clock.advance(30);
        attempt(&mut clock, ended_without_data());
        attempt(&mut clock, ended_without_data());
        assert!((gap(&clock, 2) - 40.0).abs() < 0.2, "{:?}", clock.attempts);
        assert_eq!((clock.lost, clock.regained), (0, 0));
    }

    #[test]
    fn a_loopback_that_delivers_one_block_and_dies_adds_no_log_line_however_often_it_repeats() {
        let mut clock = Clock::new(None);
        for _ in 0..20 {
            attempt(&mut clock, delivering());
            clock.advance(3);
        }
        assert_eq!((clock.lost, clock.regained, clock.verbose), (0, 0, 1));
        assert!(gap(&clock, 8) > 59.0, "{:?}", clock.attempts);
    }

    #[test]
    fn the_warning_names_the_wait_that_is_left() {
        let mut clock = Clock::new(Some(ended_without_data()));
        let step = clock.tick(true);
        assert!(step.lost);
        assert!((4.9..5.0).contains(&step.wait.as_secs_f64()), "{:?}", step.wait);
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
