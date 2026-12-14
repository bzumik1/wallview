use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

use super::sounds::{self, Cache, Sounds, Thinking};

pub const DIRECTORY: &str = "/data/wallview/voice-sounds";

const RATE: u32 = 16000;
const PEAK_CEILING_DBFS: f64 = -1.0;
const WRAP_LIMIT: i32 = 64;
const HEADER_ALLOWANCE: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Wake,
    FollowUp,
    Error,
    Chime,
    ThinkingStart,
    Thinking,
}

impl Slot {
    pub const ALL: [Slot; 6] = [Slot::Wake, Slot::FollowUp, Slot::Error, Slot::Chime, Slot::ThinkingStart, Slot::Thinking];

    pub fn file(self) -> &'static str {
        match self {
            Slot::Wake => "wake.wav",
            Slot::FollowUp => "follow_up.wav",
            Slot::Error => "error.wav",
            Slot::Chime => "chime.wav",
            Slot::ThinkingStart => "thinking_start.wav",
            Slot::Thinking => "thinking.wav",
        }
    }

    fn required(self) -> bool {
        self == Slot::Wake
    }

    fn looped(self) -> bool {
        self == Slot::Thinking
    }

    fn shortest_seconds(self) -> f64 {
        match self {
            Slot::Thinking => 1.5,
            _ => 0.0,
        }
    }

    fn longest_seconds(self) -> f64 {
        match self {
            Slot::Wake | Slot::FollowUp => 0.2,
            Slot::Error => 0.5,
            Slot::Chime | Slot::ThinkingStart => 1.5,
            Slot::Thinking => 4.0,
        }
    }

    fn level_name(self) -> &'static str {
        match self {
            Slot::Wake => "wake",
            Slot::FollowUp => "follow_up",
            Slot::Error => "error",
            Slot::Chime => "chime",
            Slot::ThinkingStart | Slot::Thinking => "thinking",
        }
    }

    fn shortest(self) -> usize {
        (self.shortest_seconds() * RATE as f64).round() as usize
    }

    fn longest(self) -> usize {
        (self.longest_seconds() * RATE as f64).round() as usize
    }

    fn largest_file(self) -> u64 {
        2 * self.longest() as u64 + HEADER_ALLOWANCE
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
    NoDirectory,
    Invalid(String),
}

impl fmt::Display for Rejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rejection::NoDirectory => formatter.write_str("no files are installed"),
            Rejection::Invalid(reason) => formatter.write_str(reason),
        }
    }
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn check_format(body: &[u8]) -> Result<(), &'static str> {
    if body.len() < 16 {
        return Err("the fmt chunk is too short");
    }
    if le16(body, 0) != 1 {
        return Err("not PCM");
    }
    if le16(body, 2) != 1 {
        return Err("not mono");
    }
    if le32(body, 4) != RATE {
        return Err("not 16000 Hz");
    }
    if le16(body, 14) != 16 {
        return Err("not 16-bit");
    }
    Ok(())
}

pub fn parse_wav(bytes: &[u8]) -> Result<Vec<i16>, &'static str> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF WAVE file");
    }
    let mut offset = 12;
    let mut formatted = false;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = le32(bytes, offset + 4) as usize;
        let body = offset + 8;
        let end = body.checked_add(size).filter(|end| *end <= bytes.len()).ok_or("truncated")?;
        if id == b"fmt " {
            check_format(&bytes[body..end])?;
            formatted = true;
        } else if id == b"data" {
            if !formatted {
                return Err("the data comes before the fmt chunk");
            }
            if !size.is_multiple_of(2) {
                return Err("the data is not whole 16-bit samples");
            }
            return Ok(bytes[body..end].as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect());
        }
        offset = end + (size & 1);
    }
    Err(if formatted { "no data chunk" } else { "no fmt chunk" })
}

fn step(left: i16, right: i16) -> i32 {
    (left as i32 - right as i32).abs()
}

fn adjust(slot: Slot, raw: &[i16]) -> Result<Vec<i16>, String> {
    let name = slot.file();
    if raw.is_empty() {
        return Err(format!("{name}: no samples"));
    }
    if raw.len() > slot.longest() {
        return Err(format!("{name}: {:.2} s, longer than {} s", raw.len() as f64 / RATE as f64, slot.longest_seconds()));
    }
    if raw.len() < slot.shortest() {
        return Err(format!("{name}: {:.2} s, shorter than {} s", raw.len() as f64 / RATE as f64, slot.shortest_seconds()));
    }
    if slot.looped() && step(raw[0], raw[raw.len() - 1]) >= WRAP_LIMIT {
        return Err(format!("{name}: the loop does not wrap smoothly, last to first sample steps by {} LSB", step(raw[0], raw[raw.len() - 1])));
    }
    let signal: Vec<f64> = raw.iter().map(|sample| *sample as f64).collect();
    let peak = signal.iter().fold(0.0f64, |peak, sample| peak.max(sample.abs()));
    if peak == 0.0 || sounds::short_term(&signal, slot.looped()) == 0.0 {
        return Err(format!("{name}: silent"));
    }
    let ceiling = (10f64.powf(PEAK_CEILING_DBFS / 20.0) * 32768.0).floor();
    let gain = sounds::level_gain(&signal, sounds::level_target(slot.level_name()), slot.looped()).min(ceiling / peak);
    let leveled: Vec<i16> = signal.iter().map(|sample| sounds::quantize(sample * gain)).collect();
    if slot.looped() && step(leveled[0], leveled[leveled.len() - 1]) >= WRAP_LIMIT {
        return Err(format!("{name}: the loop does not wrap smoothly after the level is set"));
    }
    Ok(leveled)
}

fn read_slot(directory: &Path, slot: Slot) -> Result<Option<Vec<i16>>, String> {
    let name = slot.file();
    let path = directory.join(name);
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return if slot.required() { Err(format!("{name} is missing")) } else { Ok(None) };
        }
        Err(error) => return Err(format!("{name}: {error}")),
    };
    if !metadata.is_file() {
        return Err(format!("{name} is not a file"));
    }
    if metadata.len() > slot.largest_file() {
        return Err(format!("{name}: {} bytes, too large", metadata.len()));
    }
    let bytes = fs::read(&path).map_err(|error| format!("{name}: {error}"))?;
    let raw = parse_wav(&bytes).map_err(|reason| format!("{name}: {reason}"))?;
    adjust(slot, &raw).map(Some)
}

fn arc(samples: Vec<i16>) -> Arc<[i16]> {
    samples.into()
}

pub struct Files {
    wake: Vec<i16>,
    follow_up: Option<Vec<i16>>,
    error: Option<Vec<i16>>,
    chime: Option<Vec<i16>>,
    start: Option<Vec<i16>>,
    looped: Option<Vec<i16>>,
}

impl Files {
    pub fn assemble(self, classic: &Sounds, classic_thinking: &Thinking) -> Sounds {
        Sounds {
            wake: arc(self.wake),
            follow_up: self.follow_up.map_or_else(|| classic.follow_up.clone(), arc),
            error: self.error.map_or_else(|| classic.error.clone(), arc),
            chime: self.chime.map_or_else(|| classic.chime.clone(), arc),
            tick: classic.tick.clone(),
            thinking: Some(thinking(self.start, self.looped, classic_thinking)),
        }
    }
}

pub fn read_files(directory: &Path) -> Result<Files, Rejection> {
    let wake = read_slot(directory, Slot::Wake).map_err(Rejection::Invalid)?.ok_or_else(|| Rejection::Invalid("wake.wav is missing".into()))?;
    Ok(Files {
        wake,
        follow_up: read_slot(directory, Slot::FollowUp).map_err(Rejection::Invalid)?,
        error: read_slot(directory, Slot::Error).map_err(Rejection::Invalid)?,
        chime: read_slot(directory, Slot::Chime).map_err(Rejection::Invalid)?,
        start: read_slot(directory, Slot::ThinkingStart).map_err(Rejection::Invalid)?,
        looped: read_slot(directory, Slot::Thinking).map_err(Rejection::Invalid)?,
    })
}

#[cfg(test)]
pub fn read_set(directory: &Path, classic: &Sounds, classic_thinking: &Thinking) -> Result<Sounds, Rejection> {
    read_files(directory).map(|files| files.assemble(classic, classic_thinking))
}

fn thinking(start: Option<Vec<i16>>, looped: Option<Vec<i16>>, fallback: &Thinking) -> Thinking {
    match (start, looped) {
        (Some(start), Some(looped)) => with_skip(arc(start), arc(looped)),
        (None, Some(looped)) => {
            let looped = arc(looped);
            with_skip(looped.clone(), looped)
        }
        (Some(start), None) => with_skip(arc(start), fallback.looped.clone()),
        (None, None) => fallback.clone(),
    }
}

fn with_skip(start: Arc<[i16]>, looped: Arc<[i16]>) -> Thinking {
    let skip = sounds::thinking_skip(&start);
    Thinking { start, looped, skip }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature(Vec<Option<(u64, u64, i64, i64)>>);

fn stamp(path: &Path) -> Option<(u64, u64, i64, i64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.ino(), metadata.len(), metadata.mtime(), metadata.mtime_nsec()))
}

pub fn signature(directory: &Path) -> Signature {
    let mut stamps = vec![stamp(directory)];
    stamps.extend(Slot::ALL.iter().map(|slot| stamp(&directory.join(slot.file()))));
    Signature(stamps)
}

struct State {
    valid: bool,
    sounds: Option<Arc<Sounds>>,
    signature: Option<Signature>,
    reported: Option<String>,
}

pub struct Custom {
    directory: PathBuf,
    state: Mutex<State>,
    gate: Mutex<()>,
    #[cfg(test)]
    loads: AtomicUsize,
}

impl Custom {
    pub fn new(directory: PathBuf) -> Custom {
        Custom {
            directory,
            state: Mutex::new(State { valid: false, sounds: None, signature: None, reported: None }),
            gate: Mutex::new(()),
            #[cfg(test)]
            loads: AtomicUsize::new(0),
        }
    }

    pub fn current(&self) -> Option<Arc<Sounds>> {
        self.state.lock().unwrap().sounds.clone()
    }

    pub fn valid(&self) -> bool {
        self.state.lock().unwrap().valid
    }

    pub fn changed(&self) -> bool {
        let now = signature(&self.directory);
        self.state.lock().unwrap().signature.as_ref() != Some(&now)
    }

    pub fn reload(&self, cache: &Cache, wanted: bool) -> bool {
        let _gate = self.gate.lock().unwrap();
        let signature = signature(&self.directory);
        let files = if self.directory.is_dir() { read_files(&self.directory) } else { Err(Rejection::NoDirectory) };
        #[cfg(test)]
        self.loads.fetch_add(1, Ordering::SeqCst);
        let message = match &files {
            Ok(_) => None,
            Err(Rejection::NoDirectory) => wanted.then(|| Rejection::NoDirectory.to_string()),
            Err(rejection) => Some(rejection.to_string()),
        };
        let valid = files.is_ok();
        let report = {
            let mut state = self.state.lock().unwrap();
            state.valid = valid;
            if !valid {
                state.sounds = None;
            }
            state.signature = Some(signature);
            if message != state.reported {
                state.reported = message.clone();
                message
            } else {
                None
            }
        };
        if let Some(reason) = report {
            crate::log_notice!("voice: the Custom sound set is not used, Classic plays: {reason}");
        }
        if let Ok(files) = files {
            let (classic, classic_thinking) = cache.fallbacks();
            let assembled = Arc::new(files.assemble(classic, classic_thinking));
            let mut state = self.state.lock().unwrap();
            if state.valid {
                state.sounds = Some(assembled);
            }
        }
        valid
    }

    pub fn refresh(&self, cache: &Cache, wanted: bool, on_change: impl FnOnce()) -> bool {
        let was = self.valid();
        let valid = self.reload(cache, wanted);
        if valid != was {
            on_change();
        }
        valid
    }

    #[cfg(test)]
    pub fn loads(&self) -> usize {
        self.loads.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::super::sounds::{Sound, SoundSet};
    use super::*;

    struct Directory(PathBuf);

    impl Directory {
        fn new(name: &str) -> Directory {
            let path = std::env::temp_dir().join(format!("wallview-custom-sounds-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Directory(path)
        }

        fn write(&self, name: &str, bytes: &[u8]) {
            fs::write(self.0.join(name), bytes).unwrap();
        }

        fn put(&self, slot: Slot, samples: &[i16]) {
            self.write(slot.file(), &wav(samples));
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn header(rate: u32, channels: u16, bits: u16, tag: u16) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&tag.to_le_bytes());
        body.extend_from_slice(&channels.to_le_bytes());
        body.extend_from_slice(&rate.to_le_bytes());
        body.extend_from_slice(&(rate * channels as u32 * bits as u32 / 8).to_le_bytes());
        body.extend_from_slice(&(channels * bits / 8).to_le_bytes());
        body.extend_from_slice(&bits.to_le_bytes());
        body
    }

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
        let content: Vec<u8> = chunks.concat();
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(4 + content.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend(content);
        out
    }

    fn data(samples: &[i16]) -> Vec<u8> {
        chunk(b"data", &samples.iter().flat_map(|sample| sample.to_le_bytes()).collect::<Vec<u8>>())
    }

    fn wav(samples: &[i16]) -> Vec<u8> {
        riff(&[chunk(b"fmt ", &header(16000, 1, 16, 1)), data(samples)])
    }

    fn sine(count: usize, amplitude: f64) -> Vec<i16> {
        (0..count).map(|position| (amplitude * (2.0 * PI * 3000.0 * position as f64 / 16000.0).sin()).round() as i16).collect()
    }

    fn seconds(value: f64) -> usize {
        (value * 16000.0).round() as usize
    }

    fn smooth_loop(count: usize) -> Vec<i16> {
        let mut samples = sine(count, 8000.0);
        samples[0] = 0;
        samples[count - 1] = 0;
        samples
    }

    fn valid_for(slot: Slot) -> Vec<i16> {
        match slot {
            Slot::Thinking => smooth_loop(seconds(2.0)),
            _ => sine(seconds(slot.longest_seconds() / 2.0), 8000.0),
        }
    }

    fn short_term_dbfs(samples: &[i16], circular: bool) -> f64 {
        let signal: Vec<f64> = samples.iter().map(|sample| *sample as f64).collect();
        20.0 * (sounds::short_term(&signal, circular) / 32768.0).log10()
    }

    fn classic_in(cache: &Cache) -> (&Sounds, &Thinking) {
        cache.fallbacks()
    }

    #[test]
    fn a_good_wav_reads_back_its_samples() {
        let samples = sine(1600, 5000.0);
        assert_eq!(parse_wav(&wav(&samples)).unwrap(), samples);
    }

    #[test]
    fn a_wav_in_another_format_is_refused() {
        let samples = [0i16; 100];
        let with = |rate, channels, bits, tag| riff(&[chunk(b"fmt ", &header(rate, channels, bits, tag)), data(&samples)]);
        assert_eq!(parse_wav(&with(44100, 1, 16, 1)), Err("not 16000 Hz"));
        assert_eq!(parse_wav(&with(16000, 2, 16, 1)), Err("not mono"));
        assert_eq!(parse_wav(&with(16000, 1, 8, 1)), Err("not 16-bit"));
        assert_eq!(parse_wav(&with(16000, 1, 16, 3)), Err("not PCM"));
        assert_eq!(parse_wav(b"RIFX\0\0\0\0WAVE"), Err("not a RIFF WAVE file"));
        assert_eq!(parse_wav(b"RIFF"), Err("not a RIFF WAVE file"));
    }

    #[test]
    fn unknown_chunks_before_and_between_and_with_odd_sizes_are_skipped() {
        let samples = sine(500, 4000.0);
        let format = chunk(b"fmt ", &header(16000, 1, 16, 1));
        let list = chunk(b"LIST", b"INFOabc");
        let fact = chunk(b"fact", &[1, 2, 3, 4]);
        assert_eq!(parse_wav(&riff(&[list.clone(), format.clone(), fact.clone(), data(&samples), list.clone()])).unwrap(), samples);
        let mut long_format = header(16000, 1, 16, 1);
        long_format.extend_from_slice(&[0, 0]);
        assert_eq!(parse_wav(&riff(&[chunk(b"fmt ", &long_format), fact, data(&samples)])).unwrap(), samples);
    }

    #[test]
    fn a_truncated_or_incomplete_wav_is_refused() {
        let bytes = wav(&sine(500, 4000.0));
        assert_eq!(parse_wav(&bytes[..bytes.len() - 1]), Err("truncated"));
        assert_eq!(parse_wav(&bytes[..30]), Err("truncated"));
        assert_eq!(parse_wav(&bytes[..12]), Err("no fmt chunk"));
        assert_eq!(parse_wav(&riff(&[chunk(b"fmt ", &header(16000, 1, 16, 1))])), Err("no data chunk"));
        assert_eq!(parse_wav(&riff(&[data(&[1, 2, 3]), chunk(b"fmt ", &header(16000, 1, 16, 1))])), Err("the data comes before the fmt chunk"));
        assert_eq!(parse_wav(&riff(&[chunk(b"fmt ", &header(16000, 1, 16, 1)), chunk(b"data", &[1, 2, 3])])), Err("the data is not whole 16-bit samples"));
        assert_eq!(parse_wav(&riff(&[chunk(b"fmt ", &[1, 0, 1, 0])])), Err("the fmt chunk is too short"));
    }

    #[test]
    fn every_slot_accepts_its_longest_file_and_refuses_one_sample_more() {
        for slot in Slot::ALL {
            let longest = slot.longest();
            let make = |count: usize| if slot == Slot::Thinking { smooth_loop(count) } else { sine(count, 8000.0) };
            assert!(adjust(slot, &make(longest)).is_ok(), "{slot:?} at its limit");
            assert!(adjust(slot, &make(longest + 1)).is_err(), "{slot:?} over its limit");
        }
        assert_eq!(Slot::Wake.longest(), 3200);
        assert_eq!(Slot::FollowUp.longest(), 3200);
        assert_eq!(Slot::Error.longest(), 8000);
        assert_eq!(Slot::Chime.longest(), 24000);
        assert_eq!(Slot::ThinkingStart.longest(), 24000);
        assert_eq!(Slot::Thinking.longest(), 64000);
    }

    #[test]
    fn the_thinking_loop_needs_at_least_one_and_a_half_seconds() {
        assert!(adjust(Slot::Thinking, &smooth_loop(seconds(1.5))).is_ok());
        assert!(adjust(Slot::Thinking, &smooth_loop(seconds(1.5) - 1)).is_err());
        assert!(adjust(Slot::ThinkingStart, &sine(100, 8000.0)).is_ok());
    }

    #[test]
    fn an_empty_or_silent_file_is_refused() {
        for slot in Slot::ALL {
            assert!(adjust(slot, &[]).is_err());
            assert!(adjust(slot, &vec![0; slot.longest()]).is_err());
        }
    }

    #[test]
    fn a_loop_that_steps_at_the_wrap_is_refused() {
        let mut stepping = smooth_loop(seconds(2.0));
        *stepping.last_mut().unwrap() = 3000;
        assert!(adjust(Slot::Thinking, &stepping).unwrap_err().contains("wrap"));
        let mut edge = smooth_loop(seconds(2.0));
        *edge.last_mut().unwrap() = 64;
        assert!(adjust(Slot::Thinking, &edge).is_err());
        *edge.last_mut().unwrap() = 63;
        assert!(adjust(Slot::Thinking, &edge).is_ok());
        let mut loud = smooth_loop(seconds(2.0));
        loud.iter_mut().for_each(|sample| *sample = (*sample as f64 * 0.004) as i16);
        loud[0] = 0;
        *loud.last_mut().unwrap() = 40;
        assert!(adjust(Slot::Thinking, &loud).is_err());
    }

    #[test]
    fn each_file_gets_one_gain_that_meets_the_level_of_its_slot() {
        for slot in Slot::ALL {
            for amplitude in [300.0, 6000.0] {
                let raw = match slot {
                    Slot::Thinking => {
                        let mut samples: Vec<i16> = sine(seconds(2.0), amplitude);
                        samples[0] = 0;
                        samples[seconds(2.0) - 1] = 0;
                        samples
                    }
                    _ => sine(seconds(slot.longest_seconds() / 2.0), amplitude),
                };
                let leveled = adjust(slot, &raw).unwrap();
                let measured = short_term_dbfs(&leveled, slot.looped());
                let target = sounds::level_target(slot.level_name());
                assert!((measured - target).abs() <= 0.5, "{slot:?} at {amplitude}: {measured:.2} dBFS, target {target}");
                assert_eq!(leveled.len(), raw.len());
            }
        }
        let targets: Vec<f64> = ["wake", "follow_up", "thinking", "error", "chime"].iter().map(|name| sounds::level_target(name)).collect();
        assert_eq!(targets, [-23.0, -26.0, -34.0, -22.0, -18.0]);
    }

    #[test]
    fn the_peak_stays_at_or_below_minus_1_dbfs() {
        let ceiling = (10f64.powf(-1.0 / 20.0) * 32768.0).floor() as i32;
        let mut pulse = vec![0i16; seconds(0.5)];
        for sample in pulse.iter_mut().take(40) {
            *sample = 30000;
        }
        pulse[100] = -32768;
        let leveled = adjust(Slot::Chime, &pulse).unwrap();
        assert!(leveled.iter().all(|sample| (*sample as i32).abs() <= ceiling));
        let mut quiet_peaky = vec![10i16; seconds(1.0)];
        quiet_peaky[5000] = 3000;
        let leveled = adjust(Slot::Chime, &quiet_peaky).unwrap();
        assert_eq!(leveled.iter().map(|sample| (*sample as i32).abs()).max().unwrap(), ceiling);
        assert!(short_term_dbfs(&leveled, false) < sounds::level_target("chime") - 3.0);
    }

    #[test]
    fn a_set_needs_wake_wav_and_nothing_else() {
        let cache = Cache::new();
        let (classic, looped) = classic_in(&cache);
        let directory = Directory::new("required");
        assert_eq!(read_set(&directory.0, classic, looped).err(), Some(Rejection::Invalid("wake.wav is missing".into())));
        directory.put(Slot::Chime, &valid_for(Slot::Chime));
        assert_eq!(read_set(&directory.0, classic, looped).err(), Some(Rejection::Invalid("wake.wav is missing".into())));
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        assert!(read_set(&directory.0, classic, looped).is_ok());
        assert_eq!(read_set(&directory.0.join("absent"), classic, looped).err(), Some(Rejection::Invalid("wake.wav is missing".into())));
    }

    #[test]
    fn a_missing_optional_file_falls_back_to_the_slot_of_classic() {
        let cache = Cache::new();
        let (classic, looped) = classic_in(&cache);
        let directory = Directory::new("fallback");
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        let only_wake = read_set(&directory.0, classic, looped).unwrap();
        assert_ne!(&only_wake.wake[..], &classic.wake[..]);
        assert_eq!(&only_wake.follow_up[..], &classic.follow_up[..]);
        assert_eq!(&only_wake.error[..], &classic.error[..]);
        assert_eq!(&only_wake.chime[..], &classic.chime[..]);
        assert_eq!(&only_wake.tick[..], &classic.tick[..]);
        let thinking = only_wake.thinking.as_ref().unwrap();
        assert!(std::ptr::eq(&thinking.looped[..], &looped.looped[..]));
        assert_eq!(&thinking.start[..], &looped.start[..]);
        assert_eq!(thinking.skip, looped.skip);
        for slot in [Slot::FollowUp, Slot::Error, Slot::Chime] {
            directory.put(slot, &valid_for(slot));
            let set = read_set(&directory.0, classic, looped).unwrap();
            let own = match slot {
                Slot::FollowUp => (&set.follow_up, &classic.follow_up),
                Slot::Error => (&set.error, &classic.error),
                _ => (&set.chime, &classic.chime),
            };
            assert_ne!(&own.0[..], &own.1[..], "{slot:?}");
        }
    }

    #[test]
    fn the_volume_tick_always_comes_from_classic() {
        let cache = Cache::new();
        let (classic, looped) = classic_in(&cache);
        let directory = Directory::new("tick");
        for slot in Slot::ALL {
            directory.put(slot, &valid_for(slot));
        }
        directory.write("tick.wav", &wav(&sine(300, 9000.0)));
        let set = read_set(&directory.0, classic, looped).unwrap();
        assert_eq!(&set.tick[..], &classic.tick[..]);
    }

    #[test]
    fn the_thinking_slots_combine_start_and_loop() {
        let cache = Cache::new();
        let (classic, fallback) = classic_in(&cache);
        let directory = Directory::new("thinking");
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        let mut start_file = sine(seconds(1.0), 7000.0);
        start_file.splice(0..400, vec![0; 400]);
        let loop_file = smooth_loop(seconds(2.0));

        directory.put(Slot::ThinkingStart, &start_file);
        directory.put(Slot::Thinking, &loop_file);
        let both = read_set(&directory.0, classic, fallback).unwrap().thinking.unwrap();
        assert_eq!(both.start.len(), start_file.len());
        assert_eq!(both.looped.len(), loop_file.len());
        assert_ne!(&both.start[..], &both.looped[..]);
        assert_eq!(both.skip, sounds::thinking_skip(&both.start));
        assert!(both.skip > 0 && both.skip < 400);

        fs::remove_file(directory.0.join("thinking_start.wav")).unwrap();
        let only_loop = read_set(&directory.0, classic, fallback).unwrap().thinking.unwrap();
        assert_eq!(&only_loop.start[..], &only_loop.looped[..]);
        assert_eq!(&only_loop.looped[..], &both.looped[..]);

        fs::remove_file(directory.0.join("thinking.wav")).unwrap();
        directory.put(Slot::ThinkingStart, &start_file);
        let only_start = read_set(&directory.0, classic, fallback).unwrap().thinking.unwrap();
        assert_eq!(&only_start.start[..], &both.start[..]);
        assert_eq!(&only_start.looped[..], &fallback.looped[..]);

        fs::remove_file(directory.0.join("thinking_start.wav")).unwrap();
        let neither = read_set(&directory.0, classic, fallback).unwrap().thinking.unwrap();
        assert_eq!(&neither.start[..], &fallback.start[..]);
        assert_eq!(&neither.looped[..], &fallback.looped[..]);
        assert_eq!(neither.skip, fallback.skip);
    }

    #[test]
    fn one_invalid_file_makes_the_whole_set_invalid() {
        let cache = Cache::new();
        let (classic, looped) = classic_in(&cache);
        let directory = Directory::new("invalid");
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        directory.put(Slot::Chime, &valid_for(Slot::Chime));
        assert!(read_set(&directory.0, classic, looped).is_ok());
        directory.write("error.wav", b"not a wav");
        let rejection = read_set(&directory.0, classic, looped).err().unwrap();
        assert!(matches!(&rejection, Rejection::Invalid(reason) if reason.starts_with("error.wav")), "{rejection}");
        directory.put(Slot::Error, &sine(seconds(0.6), 8000.0));
        assert!(read_set(&directory.0, classic, looped).is_err());
        directory.put(Slot::Error, &valid_for(Slot::Error));
        assert!(read_set(&directory.0, classic, looped).is_ok());
        directory.put(Slot::Wake, &sine(seconds(0.3), 8000.0));
        assert!(read_set(&directory.0, classic, looped).is_err());
    }

    #[test]
    fn a_file_far_larger_than_its_slot_allows_is_not_read() {
        let cache = Cache::new();
        let (classic, looped) = classic_in(&cache);
        let directory = Directory::new("large");
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        directory.write("chime.wav", &vec![0u8; 1 << 20]);
        let rejection = read_set(&directory.0, classic, looped).err().unwrap();
        assert!(matches!(&rejection, Rejection::Invalid(reason) if reason.contains("too large")), "{rejection}");
    }

    fn every_sound(cache: &Cache, custom: &Custom, set: SoundSet) -> Vec<Vec<u8>> {
        [Sound::Wake, Sound::FollowUp, Sound::Error, Sound::Chime, Sound::Tick].into_iter().map(|sound| sounds::pcm_in(cache, custom, set, sound)).collect()
    }

    #[test]
    fn the_worker_path_never_loads_files() {
        let directory = Directory::new("worker");
        let (cache, custom) = state_with(&directory);
        for slot in Slot::ALL {
            directory.put(slot, &valid_for(slot));
        }
        assert!(custom.reload(&cache, false));
        assert_eq!(custom.loads(), 1);
        let custom_sounds = every_sound(&cache, &custom, SoundSet::Custom);
        let preview = sounds::preview_in(&cache, &custom, SoundSet::Custom).unwrap();
        fs::remove_dir_all(&directory.0).unwrap();
        for _ in 0..3 {
            for set in SoundSet::ALL {
                every_sound(&cache, &custom, set);
                let _ = sounds::preview_in(&cache, &custom, set);
            }
            let _ = custom.current();
            let _ = custom.valid();
            let _ = SoundSet::listed(custom.valid());
        }
        assert_eq!(custom.loads(), 1);
        assert_eq!(every_sound(&cache, &custom, SoundSet::Custom), custom_sounds);
        assert_eq!(sounds::preview_in(&cache, &custom, SoundSet::Custom).unwrap(), preview);
        assert!(custom.changed());
        assert_eq!(custom.loads(), 1);
        assert!(!custom.reload(&cache, false));
        assert_eq!(custom.loads(), 2);
        assert_eq!(every_sound(&cache, &custom, SoundSet::Custom), every_sound(&cache, &custom, SoundSet::Classic));
        assert!(sounds::preview_in(&cache, &custom, SoundSet::Custom).is_none());
    }

    #[test]
    fn the_custom_set_plays_its_own_files_and_the_preview_includes_them() {
        let directory = Directory::new("playing");
        let (cache, custom) = state_with(&directory);
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        assert!(custom.reload(&cache, false));
        let classic = every_sound(&cache, &custom, SoundSet::Classic);
        let own = every_sound(&cache, &custom, SoundSet::Custom);
        assert_ne!(own[0], classic[0]);
        assert_eq!(own[1..], classic[1..]);
        let preview = sounds::preview_in(&cache, &custom, SoundSet::Custom).unwrap();
        assert_eq!(preview[..own[0].len()], own[0][..]);
    }

    #[test]
    fn a_change_of_validity_is_announced_once_per_change() {
        let directory = Directory::new("refresh");
        let (cache, custom) = state_with(&directory);
        let notices = std::cell::Cell::new(0);
        let refresh = |custom: &Custom| custom.refresh(&cache, false, || notices.set(notices.get() + 1));
        assert!(!refresh(&custom));
        assert_eq!(notices.get(), 0);
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        assert!(refresh(&custom));
        assert_eq!(notices.get(), 1);
        directory.put(Slot::Chime, &valid_for(Slot::Chime));
        assert!(refresh(&custom));
        assert_eq!(notices.get(), 1);
        directory.write("chime.wav", b"bad");
        assert!(!refresh(&custom));
        assert_eq!(notices.get(), 2);
        assert!(!refresh(&custom));
        fs::remove_dir_all(&directory.0).unwrap();
        assert!(!refresh(&custom));
        assert_eq!(notices.get(), 2);
    }

    #[test]
    fn a_valid_set_is_known_before_any_fallback_is_rendered() {
        let directory = Directory::new("early");
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        assert!(read_files(&directory.0).is_ok());
        directory.write("error.wav", b"bad");
        assert!(read_files(&directory.0).is_err());
    }

    #[test]
    fn a_classic_start_without_a_directory_renders_nothing() {
        let directory = Directory::new("classic-start");
        fs::remove_dir_all(&directory.0).unwrap();
        let (cache, custom) = state_with(&directory);
        let notices = std::cell::Cell::new(0);
        sounds::start_in(&cache, &custom, SoundSet::Classic, &|| false, &|| notices.set(notices.get() + 1));
        for set in SoundSet::ALL {
            assert!(cache.get(set).is_none(), "{set:?} was rendered");
        }
        assert!(!custom.valid());
        assert_eq!(notices.get(), 0);
        assert_eq!(custom.loads(), 1);
    }

    #[test]
    fn a_start_with_a_set_but_without_a_directory_renders_only_that_set() {
        let directory = Directory::new("wood-start");
        fs::remove_dir_all(&directory.0).unwrap();
        let (cache, custom) = state_with(&directory);
        sounds::start_in(&cache, &custom, SoundSet::Glass, &|| false, &|| {});
        assert!(cache.get(SoundSet::Glass).is_some());
        for set in [SoundSet::Wood, SoundSet::Air, SoundSet::Classic] {
            assert!(cache.get(set).is_none(), "{set:?} was rendered");
        }
        let (cache, custom) = state_with(&directory);
        sounds::start_in(&cache, &custom, SoundSet::Custom, &|| true, &|| {});
        for set in SoundSet::BUILT_IN {
            assert!(cache.get(set).is_none(), "{set:?} was rendered");
        }
    }

    #[test]
    fn a_start_with_a_valid_directory_loads_the_set_and_announces_it() {
        let directory = Directory::new("valid-start");
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        let (cache, custom) = state_with(&directory);
        let notices = std::cell::Cell::new(0);
        sounds::start_in(&cache, &custom, SoundSet::Classic, &|| false, &|| notices.set(notices.get() + 1));
        assert!(custom.valid());
        assert!(custom.current().is_some());
        assert_eq!(notices.get(), 1);
    }

    fn state_with(directory: &Directory) -> (Cache, Custom) {
        (Cache::new(), Custom::new(directory.0.clone()))
    }

    #[test]
    fn the_set_is_listed_only_while_valid_files_are_on_disk() {
        let directory = Directory::new("listing");
        let (cache, custom) = state_with(&directory);
        assert!(!custom.reload(&cache, false));
        assert!(!custom.valid());
        assert!(!SoundSet::listed(custom.valid()).contains(&SoundSet::Custom));
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        assert!(custom.changed());
        assert!(custom.reload(&cache, false));
        assert!(!custom.changed());
        assert_eq!(SoundSet::listed(custom.valid()), [SoundSet::Wood, SoundSet::Glass, SoundSet::Air, SoundSet::Classic, SoundSet::Custom]);
        directory.write("chime.wav", b"bad");
        assert!(custom.changed());
        assert!(!custom.reload(&cache, false));
        assert!(custom.current().is_none());
        assert_eq!(SoundSet::listed(custom.valid()), [SoundSet::Wood, SoundSet::Glass, SoundSet::Air, SoundSet::Classic]);
    }

    #[test]
    fn a_new_set_replaces_the_old_one_and_keeps_what_was_handed_out() {
        let directory = Directory::new("swap");
        let (cache, custom) = state_with(&directory);
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        assert!(custom.reload(&cache, false));
        let before = custom.current().unwrap();
        directory.put(Slot::Wake, &sine(seconds(0.05), 3000.0));
        assert!(custom.reload(&cache, false));
        let after = custom.current().unwrap();
        assert_eq!(before.wake.len(), seconds(0.1));
        assert_eq!(after.wake.len(), seconds(0.05));
    }

    #[test]
    fn a_stored_custom_setting_with_a_missing_set_resolves_to_classic() {
        let directory = Directory::new("stored");
        let (cache, custom) = state_with(&directory);
        assert!(!custom.reload(&cache, true));
        assert_eq!(SoundSet::Custom.resolved(custom.valid()), SoundSet::Classic);
        assert_eq!(SoundSet::Wood.resolved(custom.valid()), SoundSet::Wood);
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        assert!(custom.reload(&cache, true));
        assert_eq!(SoundSet::Custom.resolved(custom.valid()), SoundSet::Custom);
    }

    #[test]
    fn the_signature_follows_the_files() {
        let directory = Directory::new("signature");
        let before = signature(&directory.0);
        assert_eq!(before, signature(&directory.0));
        directory.put(Slot::Wake, &valid_for(Slot::Wake));
        let with_wake = signature(&directory.0);
        assert_ne!(before, with_wake);
        directory.put(Slot::Wake, &sine(seconds(0.05), 3000.0));
        assert_ne!(with_wake, signature(&directory.0));
    }
}
