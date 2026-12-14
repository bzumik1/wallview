use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::audio::{LevelSummary, CHUNK_SAMPLES, SAMPLE_RATE};
use super::fillers::Skip;
use super::microphone::{CAPTURE_CHANNELS, CAPTURE_SAMPLE_BYTES};
use super::prelude::Report;

pub const TEST_DIRECTORY: &str = "/run/wallview/voice-test";
const INPUT: &str = "input.raw";
const FILLER_HOLD_FILE: &str = "filler-hold-ms";
const FILLER_HOLD_LIMIT_MS: usize = 1000;
static HOOK_LOGGED: AtomicBool = AtomicBool::new(false);
const INPUT_USED: &str = "input.used";
const WAKE_INPUT: &str = "wake-input.raw";
const WAKE_INPUT_USED: &str = "wake-input.used";
const WAKE_COUNT: &str = "wake-count";
const WAKE_COUNTS: &str = "wake-counts.json";
const ANSWER_FORMAT: &str = "S16_LE";
const ANSWER_CHANNELS: u32 = 1;
const PACING_STEP: Duration = Duration::from_millis(20);
const LONGEST_CODE: usize = 64;

static LAST_RUN: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    RunStart,
    Cue,
    SpeechEnd,
    Thinking,
    Filler,
    SttEnd,
    IntentEnd,
    TtsStart,
    TtsStream,
    FirstAudio,
    PlaybackEnd,
    RunEnd,
}

const STAGES: [(Stage, &str); 12] = [
    (Stage::RunStart, "run_start"),
    (Stage::Cue, "cue"),
    (Stage::SpeechEnd, "speech_end"),
    (Stage::Thinking, "thinking"),
    (Stage::Filler, "filler"),
    (Stage::SttEnd, "stt_end"),
    (Stage::IntentEnd, "intent_end"),
    (Stage::TtsStart, "tts_start"),
    (Stage::TtsStream, "tts_stream"),
    (Stage::FirstAudio, "first_audio"),
    (Stage::PlaybackEnd, "playback_end"),
    (Stage::RunEnd, "run_end"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Button,
    WakeWord,
    PanelWakeWord,
    Continue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Injection {
    Command,
    WakeWord,
}

impl Injection {
    fn files(self) -> (&'static str, &'static str) {
        match self {
            Injection::Command => (INPUT, INPUT_USED),
            Injection::WakeWord => (WAKE_INPUT, WAKE_INPUT_USED),
        }
    }
}

impl Trigger {
    fn label(self) -> &'static str {
        match self {
            Trigger::Button => "button",
            Trigger::WakeWord => "wake",
            Trigger::PanelWakeWord => "panel",
            Trigger::Continue => "continue",
        }
    }
}

struct Record {
    directory: PathBuf,
    stt_text: Option<String>,
    response_text: Option<String>,
    levels: Option<LevelSummary>,
    injected: Option<bool>,
}

pub struct Run {
    id: u64,
    trigger: Trigger,
    origin: Instant,
    marks: [Option<Duration>; STAGES.len()],
    error: Option<String>,
    first_audio: Option<Arc<OnceLock<Instant>>>,
    prelude: Option<Arc<Mutex<Report>>>,
    record: Option<Record>,
}

pub fn test_directory() -> Option<PathBuf> {
    let directory = PathBuf::from(TEST_DIRECTORY);
    directory.is_dir().then_some(directory)
}

pub fn filler_hold_samples() -> Option<usize> {
    let text = fs::read_to_string(test_directory()?.join(FILLER_HOLD_FILE)).ok()?;
    let milliseconds = text.trim().parse::<usize>().ok()?.min(FILLER_HOLD_LIMIT_MS);
    if !HOOK_LOGGED.swap(true, Ordering::SeqCst) {
        crate::log_notice!("voice: the test hook {FILLER_HOLD_FILE} holds the filler word for {milliseconds} ms");
    }
    Some(milliseconds * SAMPLE_RATE as usize / 1000)
}

fn next_id() -> u64 {
    let boot_milliseconds = (crate::clock::uptime() * 1000.0) as u64;
    let mut last = LAST_RUN.load(Ordering::SeqCst);
    loop {
        let id = boot_milliseconds.max(last + 1);
        match LAST_RUN.compare_exchange(last, id, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return id,
            Err(current) => last = current,
        }
    }
}

fn index(stage: Stage) -> usize {
    STAGES.iter().position(|(known, _)| *known == stage).unwrap_or_default()
}

fn clean_code(code: &str) -> String {
    let allowed = |character: char| character.is_ascii_alphanumeric() || "-_.".contains(character);
    let cleaned: String = code.chars().take(LONGEST_CODE).map(|character| if allowed(character) { character } else { '_' }).collect();
    if cleaned.is_empty() {
        "unknown".into()
    } else {
        cleaned
    }
}

impl Run {
    pub fn start(trigger: Trigger, origin: Instant, directory: Option<PathBuf>) -> Self {
        Run {
            id: next_id(),
            trigger,
            origin,
            marks: [None; STAGES.len()],
            error: None,
            first_audio: None,
            prelude: None,
            record: directory.map(|directory| Record { directory, stt_text: None, response_text: None, levels: None, injected: None }),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn mark(&mut self, stage: Stage, now: Instant) {
        let mark = &mut self.marks[index(stage)];
        if mark.is_none() {
            *mark = Some(now.saturating_duration_since(self.origin));
        }
    }

    pub fn fail(&mut self, code: &str) {
        if self.error.is_none() {
            self.error = Some(clean_code(code));
        }
    }

    pub fn set_stt_text(&mut self, text: String) {
        if let Some(record) = &mut self.record {
            record.stt_text = Some(text);
        }
    }

    pub fn set_response_text(&mut self, text: String) {
        if let Some(record) = &mut self.record {
            record.response_text = Some(text);
        }
    }

    pub fn set_levels(&mut self, levels: LevelSummary) {
        if let Some(record) = &mut self.record {
            record.levels = Some(levels);
        }
    }

    pub fn set_injected(&mut self, injected: bool) {
        if let Some(record) = &mut self.record {
            record.injected.get_or_insert(injected);
        }
    }

    pub fn watch_first_audio(&mut self, first_audio: Arc<OnceLock<Instant>>) {
        self.first_audio.get_or_insert(first_audio);
    }

    pub fn watch_prelude(&mut self, report: Arc<Mutex<Report>>) {
        self.prelude.get_or_insert(report);
    }

    pub fn answer_file(&self) -> Option<PathBuf> {
        self.record.as_ref().map(|record| record.directory.join(format!("{}.answer.raw", self.id)))
    }

    pub fn stream_file(&self) -> Option<PathBuf> {
        self.record.as_ref().map(|record| record.directory.join(format!("{}.stream.raw", self.id)))
    }

    pub fn set_filler_skip(&mut self, reason: Skip) {
        if let Some(report) = &self.prelude {
            report.lock().unwrap().filler_skip = Some(reason);
        }
    }

    pub fn filler_written(&self) -> bool {
        self.prelude.as_ref().is_some_and(|report| report.lock().unwrap().filler_written.is_some())
    }

    fn settle(&mut self) {
        if let Some(written) = self.first_audio.as_ref().and_then(|first| first.get().copied()) {
            self.mark(Stage::FirstAudio, written);
        }
        if let Some(written) = self.prelude.as_ref().and_then(|report| report.lock().unwrap().first_write) {
            self.mark(Stage::Thinking, written);
        }
        if let Some(written) = self.prelude.as_ref().and_then(|report| report.lock().unwrap().filler_written) {
            self.mark(Stage::Filler, written);
        }
    }

    fn result(&self) -> String {
        match &self.error {
            Some(code) => format!("error:{code}"),
            None if self.marks[index(Stage::RunEnd)].is_none() => "error:incomplete".into(),
            None => "ok".into(),
        }
    }

    fn milliseconds(&self, stage: Stage) -> Option<u128> {
        self.marks[index(stage)].map(|offset| offset.as_millis())
    }

    fn stages(&self) -> impl Iterator<Item = &(Stage, &'static str)> + '_ {
        STAGES.iter().filter(|(stage, _)| !matches!(stage, Stage::Thinking | Stage::Filler) || self.marks[index(*stage)].is_some())
    }

    pub fn timing_line(&self) -> String {
        let mut line = format!("run timing id={} mode={}", self.id, self.trigger.label());
        for &(stage, name) in self.stages() {
            match self.milliseconds(stage) {
                Some(value) => line.push_str(&format!(" {name}={value}")),
                None => line.push_str(&format!(" {name}=-")),
            }
        }
        line.push_str(&format!(" result={}", self.result()));
        line
    }

    fn record_json(&self, answer_bytes: Option<u64>) -> Option<Value> {
        let record = self.record.as_ref()?;
        let timing: serde_json::Map<String, Value> = self.stages().map(|(stage, name)| ((*name).to_string(), json!(self.milliseconds(*stage)))).collect();
        let levels = record.levels.as_ref().map(|levels| {
            json!({
                "streamed_s": levels.streamed.as_secs_f64(),
                "counted_s": levels.counted.as_secs_f64(),
                "rms_dbfs": levels.rms_dbfs,
                "peak_dbfs": levels.peak_dbfs,
                "floor_dbfs": levels.floor_dbfs,
                "limited": levels.limited,
                "gain_db": [levels.gain_db.0, levels.gain_db.1],
            })
        });
        let answer = answer_bytes.map(|bytes| {
            json!({
                "file": format!("{}.answer.raw", self.id),
                "format": ANSWER_FORMAT,
                "rate": SAMPLE_RATE,
                "channels": ANSWER_CHANNELS,
                "bytes": bytes,
            })
        });
        let input = record.injected.map(|injected| if injected { "file" } else { "microphone" });
        let mut value = json!({
            "id": self.id,
            "mode": self.trigger.label(),
            "result": self.result(),
            "input": input,
            "stt_text": record.stt_text,
            "response_text": record.response_text,
            "timing_ms": timing,
            "levels": levels,
            "answer": answer,
        });
        if let (Some(report), Some(fields)) = (&self.prelude, value.as_object_mut()) {
            fields.insert("prelude".into(), report.lock().unwrap().json());
        }
        Some(value)
    }

    pub fn finish(mut self) -> String {
        self.settle();
        if let Some(record) = &self.record {
            let answer_bytes = self.answer_file().and_then(|path| fs::metadata(path).ok()).map(|metadata| metadata.len());
            if let Some(value) = self.record_json(answer_bytes) {
                let target = record.directory.join(format!("{}.json", self.id));
                let temporary = record.directory.join(format!("{}.json.tmp", self.id));
                let written = fs::write(&temporary, format!("{value}\n")).and_then(|()| fs::rename(&temporary, &target));
                if let Err(error) = written {
                    crate::log_warning!("voice: cannot write the test record of run {}: {error}", self.id);
                }
            }
        }
        self.timing_line()
    }
}

pub fn wake_count_files() -> Option<(PathBuf, PathBuf)> {
    let directory = test_directory()?;
    let flag = directory.join(WAKE_COUNT);
    flag.is_file().then(|| (directory.join(WAKE_COUNTS), flag))
}

pub fn take_input(directory: &Path, injection: Injection) -> Option<File> {
    if !directory.is_dir() {
        return None;
    }
    let (input, used) = injection.files();
    let path = directory.join(input);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            crate::log_warning!("voice: cannot open the test input: {error}");
            return None;
        }
    };
    if let Err(error) = fs::rename(&path, directory.join(used)) {
        crate::log_warning!("voice: cannot rename the test input, not using it: {error}");
        return None;
    }
    Some(file)
}

pub struct InjectedInput<R> {
    source: Option<R>,
    feeding: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    started: Option<Instant>,
    frames: u64,
}

impl<R: Read> InjectedInput<R> {
    pub fn new(source: R, feeding: Arc<AtomicBool>, stopping: Arc<AtomicBool>) -> Self {
        InjectedInput { source: Some(source), feeding, stopping, started: None, frames: 0 }
    }

    fn fill(&mut self, buffer: &mut [u8]) -> usize {
        let mut length = 0;
        while let Some(source) = &mut self.source {
            if length == buffer.len() {
                break;
            }
            match source.read(&mut buffer[length..]) {
                Ok(0) => self.source = None,
                Ok(read) => length += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    crate::log_warning!("voice: cannot read the test input: {error}");
                    self.source = None;
                }
            }
        }
        length
    }
}

impl<R: Read> Read for InjectedInput<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let frame_bytes = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let wanted = (CHUNK_SAMPLES * frame_bytes).min(buffer.len() / frame_bytes * frame_bytes);
        if wanted == 0 {
            return Ok(0);
        }
        let started = *self.started.get_or_insert_with(Instant::now);
        let due = started + Duration::from_secs_f64(self.frames as f64 / SAMPLE_RATE as f64);
        loop {
            if self.stopping.load(Ordering::SeqCst) {
                return Ok(0);
            }
            let now = Instant::now();
            if now >= due {
                break;
            }
            thread::sleep((due - now).min(PACING_STEP));
        }
        let length = if self.feeding.load(Ordering::SeqCst) { self.fill(&mut buffer[..wanted]) } else { 0 };
        buffer[length..wanted].fill(0);
        self.frames += (wanted / frame_bytes) as u64;
        Ok(wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels() -> LevelSummary {
        LevelSummary {
            streamed: Duration::from_millis(2048),
            counted: Duration::from_millis(1024),
            rms_dbfs: -30.0,
            peak_dbfs: -6.0,
            floor_dbfs: f64::NEG_INFINITY,
            limited: 0,
            gain_db: (12, 12),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-voice-measure-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn timing_line_has_offsets_from_the_press_and_dashes() {
        let origin = Instant::now();
        let mut run = Run::start(Trigger::Button, origin, None);
        run.mark(Stage::RunStart, origin + Duration::from_millis(410));
        run.mark(Stage::Cue, origin + Duration::from_millis(455));
        run.mark(Stage::Cue, origin + Duration::from_millis(900));
        run.mark(Stage::SpeechEnd, origin + Duration::from_millis(2300));
        run.mark(Stage::RunEnd, origin + Duration::from_millis(4100));
        let id = run.id();
        assert_eq!(
            run.finish(),
            format!(
                "run timing id={id} mode=button run_start=410 cue=455 speech_end=2300 stt_end=- intent_end=- tts_start=- tts_stream=- first_audio=- playback_end=- run_end=4100 result=ok"
            )
        );
    }

    #[test]
    fn result_reports_the_first_error_and_incomplete_runs() {
        let origin = Instant::now();
        let mut run = Run::start(Trigger::WakeWord, origin, None);
        assert!(run.timing_line().ends_with("result=error:incomplete"));
        run.mark(Stage::RunEnd, origin);
        assert!(run.timing_line().ends_with("result=ok"));
        run.fail("stt-no-text-recognized");
        run.fail("timeout");
        assert!(run.timing_line().ends_with("result=error:stt-no-text-recognized"));
        let mut odd = Run::start(Trigger::Continue, origin, None);
        odd.fail("bad code with spaces=1");
        assert!(odd.timing_line().contains("mode=continue"));
        assert!(odd.timing_line().ends_with("result=error:bad_code_with_spaces_1"));
    }

    #[test]
    fn run_ids_increase() {
        let origin = Instant::now();
        let first = Run::start(Trigger::Button, origin, None);
        let second = Run::start(Trigger::Button, origin, None);
        assert!(second.id() > first.id());
    }

    #[test]
    fn stages_before_the_origin_count_as_zero() {
        let origin = Instant::now() + Duration::from_secs(1);
        let mut run = Run::start(Trigger::Button, origin, None);
        run.mark(Stage::RunStart, Instant::now());
        assert!(run.timing_line().contains(" run_start=0 "));
    }

    #[test]
    fn first_audio_comes_from_the_playback_writer() {
        let origin = Instant::now();
        let mut run = Run::start(Trigger::Button, origin, None);
        let written = Arc::new(OnceLock::new());
        run.watch_first_audio(written.clone());
        written.set(origin + Duration::from_millis(3210)).unwrap();
        assert!(run.finish().contains(" first_audio=3210 "));
    }

    #[test]
    fn a_run_with_a_thinking_sound_reports_it_after_the_speech_end() {
        let directory = scratch("prelude");
        let origin = Instant::now();
        let mut run = Run::start(Trigger::Button, origin, Some(directory.clone()));
        let id = run.id();
        assert_eq!(run.stream_file(), Some(directory.join(format!("{id}.stream.raw"))));
        run.mark(Stage::SpeechEnd, origin + Duration::from_millis(2300));
        let report = Report { set: "wood", first_write: Some(origin + Duration::from_millis(2350)), queued_at_handover: Some(608), trimmed: 336, ..Report::default() };
        run.watch_prelude(Arc::new(Mutex::new(report)));
        assert!(run.finish().contains(" speech_end=2300 thinking=2350 stt_end=- "));
        let record: Value = serde_json::from_str(&fs::read_to_string(directory.join(format!("{id}.json"))).unwrap()).unwrap();
        assert_eq!(record["timing_ms"]["thinking"], 2350);
        assert_eq!(record["prelude"]["set"], "wood");
        assert_eq!(record["prelude"]["queued_ms_at_handover"], 38);
        assert_eq!(record["prelude"]["trimmed_ms"], 21);
        assert_eq!(record["prelude"]["answer_delay_ms"], 17);
        assert_eq!(record["prelude"]["underruns"], 0);
        assert!(record["prelude"]["ended"].is_null());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_filler_is_timed_and_a_missing_one_gives_its_reason() {
        let directory = scratch("filler");
        let origin = Instant::now();
        let run = |report: Report| {
            let mut run = Run::start(Trigger::Button, origin, Some(directory.clone()));
            run.watch_prelude(Arc::new(Mutex::new(report)));
            run.set_filler_skip(Skip::NoSet);
            let written = run.filler_written();
            let id = run.id();
            let line = run.finish();
            let record: Value = serde_json::from_str(&fs::read_to_string(directory.join(format!("{id}.json"))).unwrap()).unwrap();
            (line, record, written)
        };
        let (line, record, written) = run(Report {
            first_write: Some(origin + Duration::from_millis(2350)),
            filler: Some(("Moment.".into(), "0123456789abcdef".into())),
            filler_written: Some(origin + Duration::from_millis(3100)),
            ..Report::default()
        });
        assert!(written);
        assert!(line.contains(" thinking=2350 filler=3100 stt_end=- "), "{line}");
        assert_eq!((&record["timing_ms"]["filler"], &record["prelude"]["filler"]), (&json!(3100), &json!("Moment.")));
        let (line, record, written) = run(Report::default());
        assert!(!written && !line.contains("filler"), "{line}");
        assert_eq!(record["prelude"]["filler_skip"], "no_set");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn without_the_test_directory_no_text_is_kept() {
        let mut run = Run::start(Trigger::Button, Instant::now(), None);
        run.set_stt_text("turn on the light".into());
        run.set_response_text("Turned on".into());
        run.set_levels(levels());
        assert!(run.record_json(None).is_none());
        assert!(run.answer_file().is_none());
        assert!(!run.timing_line().contains("light"));
    }

    #[test]
    fn writes_the_record_with_text_levels_and_answer() {
        let directory = scratch("record");
        let origin = Instant::now();
        let mut run = Run::start(Trigger::Button, origin, Some(directory.clone()));
        let id = run.id();
        run.set_injected(true);
        run.set_stt_text("turn on the light".into());
        run.set_response_text("Turned on the light".into());
        run.set_levels(levels());
        run.mark(Stage::SttEnd, origin + Duration::from_millis(2500));
        run.mark(Stage::RunEnd, origin + Duration::from_millis(5000));
        let answer = run.answer_file().unwrap();
        assert_eq!(answer, directory.join(format!("{id}.answer.raw")));
        fs::write(&answer, [0u8; 640]).unwrap();
        let line = run.finish();
        assert!(!line.contains("light"));
        let record: Value = serde_json::from_str(&fs::read_to_string(directory.join(format!("{id}.json"))).unwrap()).unwrap();
        assert_eq!(record["id"], id);
        assert_eq!(record["mode"], "button");
        assert_eq!(record["result"], "ok");
        assert_eq!(record["input"], "file");
        assert_eq!(record["stt_text"], "turn on the light");
        assert_eq!(record["response_text"], "Turned on the light");
        assert_eq!(record["timing_ms"]["stt_end"], 2500);
        assert_eq!(record["timing_ms"]["run_end"], 5000);
        assert!(record["timing_ms"]["first_audio"].is_null());
        assert!(record["timing_ms"].get("thinking").is_none() && record.get("prelude").is_none());
        assert_eq!(record["levels"]["rms_dbfs"], -30.0);
        assert!(record["levels"]["floor_dbfs"].is_null());
        assert_eq!(record["levels"]["gain_db"], json!([12, 12]));
        assert_eq!(record["answer"], json!({"file": format!("{id}.answer.raw"), "format": "S16_LE", "rate": 16000, "channels": 1, "bytes": 640}));
        assert!(!directory.join(format!("{id}.json.tmp")).exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn takes_the_input_once_and_renames_it() {
        let directory = scratch("input");
        assert!(take_input(&directory, Injection::Command).is_none());
        fs::write(directory.join(WAKE_INPUT), [9u8]).unwrap();
        assert!(take_input(&directory, Injection::Command).is_none());
        fs::write(directory.join(INPUT), [1u8, 2, 3]).unwrap();
        let mut file = take_input(&directory, Injection::Command).unwrap();
        assert!(!directory.join(INPUT).exists());
        assert!(directory.join(INPUT_USED).exists());
        let mut content = Vec::new();
        file.read_to_end(&mut content).unwrap();
        assert_eq!(content, [1, 2, 3]);
        assert!(take_input(&directory, Injection::Command).is_none());
        assert!(take_input(&directory.join("missing"), Injection::Command).is_none());
        assert!(take_input(&directory, Injection::WakeWord).is_some());
        assert!(!directory.join(WAKE_INPUT).exists());
        assert!(directory.join(WAKE_INPUT_USED).exists());
        assert!(take_input(&directory, Injection::WakeWord).is_none());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn injected_input_plays_the_file_at_real_time_then_zeros() {
        let frame_bytes = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let chunk = CHUNK_SAMPLES * frame_bytes;
        let mut file = vec![7u8; chunk * 2];
        file.extend_from_slice(&[9u8; 6]);
        let mut input = InjectedInput::new(io::Cursor::new(file), Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let mut buffer = vec![0xffu8; chunk + 100];
        let started = Instant::now();
        assert_eq!(input.read(&mut buffer).unwrap(), chunk);
        assert!(buffer[..chunk].iter().all(|&byte| byte == 7));
        assert_eq!(input.read(&mut buffer).unwrap(), chunk);
        assert_eq!(input.read(&mut buffer).unwrap(), chunk);
        assert!(buffer[..6].iter().all(|&byte| byte == 9));
        assert!(buffer[6..chunk].iter().all(|&byte| byte == 0));
        assert_eq!(input.read(&mut buffer).unwrap(), chunk);
        assert!(buffer[..chunk].iter().all(|&byte| byte == 0));
        let chunk_time = Duration::from_secs_f64(CHUNK_SAMPLES as f64 / SAMPLE_RATE as f64);
        assert!(started.elapsed() >= chunk_time * 3);
    }

    #[test]
    fn injected_input_sends_zeros_until_the_session_starts_feeding() {
        let chunk = CHUNK_SAMPLES * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let feeding = Arc::new(AtomicBool::new(false));
        let mut input = InjectedInput::new(io::Cursor::new(vec![5u8; chunk]), feeding.clone(), Arc::new(AtomicBool::new(false)));
        let mut buffer = vec![0xffu8; chunk];
        assert_eq!(input.read(&mut buffer).unwrap(), chunk);
        assert!(buffer.iter().all(|&byte| byte == 0));
        assert_eq!(input.read(&mut buffer).unwrap(), chunk);
        assert!(buffer.iter().all(|&byte| byte == 0));
        feeding.store(true, Ordering::SeqCst);
        assert_eq!(input.read(&mut buffer).unwrap(), chunk);
        assert!(buffer.iter().all(|&byte| byte == 5));
        assert_eq!(input.read(&mut buffer).unwrap(), chunk);
        assert!(buffer.iter().all(|&byte| byte == 0));
    }

    #[test]
    fn run_ids_are_boot_milliseconds() {
        let id = Run::start(Trigger::Button, Instant::now(), None).id();
        let now = (crate::clock::uptime() * 1000.0) as u64;
        assert!(id <= now + 1000);
        assert!(id + 60_000 > now);
    }

    #[test]
    fn injected_input_reads_whole_frames_only() {
        let frame_bytes = CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES;
        let mut input = InjectedInput::new(io::Cursor::new(vec![1u8; 100]), Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let mut buffer = vec![0u8; frame_bytes * 3 + 5];
        assert_eq!(input.read(&mut buffer).unwrap(), frame_bytes * 3);
        let mut small = vec![0u8; frame_bytes - 1];
        assert_eq!(input.read(&mut small).unwrap(), 0);
    }

    #[test]
    fn injected_input_stops_when_the_capture_closes() {
        let stopping = Arc::new(AtomicBool::new(false));
        let mut input = InjectedInput::new(io::empty(), Arc::new(AtomicBool::new(true)), stopping.clone());
        let mut buffer = vec![0u8; CHUNK_SAMPLES * CAPTURE_CHANNELS * CAPTURE_SAMPLE_BYTES];
        assert!(input.read(&mut buffer).unwrap() > 0);
        stopping.store(true, Ordering::SeqCst);
        assert_eq!(input.read(&mut buffer).unwrap(), 0);
    }
}
