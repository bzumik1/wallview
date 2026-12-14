use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::wake::detector::{Detection, Detector, Manifest, WakeWord};
use super::Sensitivity;

pub const MODEL_DIRECTORY: &str = "/usr/share/wallview/wake-words";
pub const MAX_ACTIVE_WAKE_WORDS: usize = 2;
const MAX_INSTALLED: usize = 16;
const MAX_MANIFEST_BYTES: u64 = 64 << 10;
const HISTOGRAM_BINS: usize = 20;
const MINUTE_SAMPLES: u64 = 16_000 * 60;
const MINUTES_PER_HOUR: u64 = 60;
const MAX_INJECTED_DETECTIONS: usize = 10_000;
const SENSITIVITY_CUTOFFS: [(&str, Cutoffs); 3] = [
    ("okay_nabu", Cutoffs { slightly: 217, moderately: 176, very: 143 }),
    ("hey_jarvis", Cutoffs { slightly: 247, moderately: 235, very: 212 }),
    ("hey_mycroft", Cutoffs { slightly: 253, moderately: 242, very: 237 }),
];
const SLIDING_WINDOWS: [(&str, usize); 1] = [("okay_nabu", 3)];

struct Cutoffs {
    slightly: u8,
    moderately: u8,
    very: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstalledWakeWord {
    pub id: String,
    pub phrase: String,
    pub languages: Vec<String>,
}

pub fn installed_wake_words(directory: &Path) -> Vec<InstalledWakeWord> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut manifests: Vec<PathBuf> = entries.filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|extension| extension == "json")).collect();
    manifests.sort();
    manifests
        .into_iter()
        .filter_map(|path| {
            let id = path.file_stem()?.to_str()?.to_string();
            if fs::metadata(&path).ok()?.len() > MAX_MANIFEST_BYTES {
                return None;
            }
            let manifest = Manifest::parse(&fs::read_to_string(&path).ok()?).ok()?;
            directory.join(&manifest.model).is_file().then_some(InstalledWakeWord { id, phrase: manifest.phrase, languages: manifest.languages })
        })
        .take(MAX_INSTALLED)
        .collect()
}

fn sensitivity_cutoff(id: &str, sensitivity: Sensitivity) -> Option<u8> {
    let (_, cutoffs) = SENSITIVITY_CUTOFFS.iter().find(|(model, _)| *model == id)?;
    Some(match sensitivity {
        Sensitivity::Slightly => cutoffs.slightly,
        Sensitivity::Moderately => cutoffs.moderately,
        Sensitivity::Very => cutoffs.very,
    })
}

fn sliding_window(id: &str) -> Option<usize> {
    SLIDING_WINDOWS.iter().find(|(model, _)| *model == id).map(|&(_, window)| window)
}

pub fn load(directory: &Path, ids: &[String], sensitivity: Sensitivity) -> (Vec<WakeWord>, Vec<String>) {
    let mut words = Vec::new();
    let mut problems = Vec::new();
    for id in ids {
        match WakeWord::open(&directory.join(format!("{id}.json"))) {
            Ok(mut word) => {
                if let Some(cutoff) = sensitivity_cutoff(id, sensitivity) {
                    word.set_cutoff(cutoff);
                }
                if let Some(window) = sliding_window(id) {
                    word.set_window(window);
                }
                words.push(word);
            }
            Err(problem) => problems.push(format!("{id}: {problem}")),
        }
    }
    (words, problems)
}

struct Counts {
    id: String,
    cutoff: f32,
    sliding_window: usize,
    detections: u64,
    per_hour: Vec<u64>,
    highest_per_minute: [u64; HISTOGRAM_BINS],
    peak: f32,
    runs: u64,
    runs_with_speech: u64,
}

impl Counts {
    fn new(id: String, cutoff: f32, sliding_window: usize) -> Counts {
        Counts { id, cutoff, sliding_window, detections: 0, per_hour: vec![0], highest_per_minute: [0; HISTOGRAM_BINS], peak: 0.0, runs: 0, runs_with_speech: 0 }
    }
}

pub struct Counter {
    path: PathBuf,
    flag: PathBuf,
    injected: bool,
    words: Vec<Counts>,
    next_check: u64,
    armed_samples: u64,
    minutes: u64,
    cutoff_changes: u64,
    detections: Vec<Value>,
}

impl Counter {
    pub fn new(path: PathBuf, flag: PathBuf) -> Counter {
        Counter { path, flag, injected: false, words: Vec::new(), next_check: MINUTE_SAMPLES, armed_samples: 0, minutes: 0, cutoff_changes: 0, detections: Vec::new() }
    }

    fn start(&mut self, detector: &Detector, origin: u64, injected: bool) {
        self.injected = injected;
        self.next_check = origin + MINUTE_SAMPLES;
        if self.words.is_empty() {
            self.armed_samples = 0;
            self.words = detector.words().iter().map(|word| Counts::new(word.id.clone(), word.cutoff(), word.window())).collect();
        }
        self.write();
    }

    fn cutoffs_changed<'a>(&mut self, cutoffs: impl IntoIterator<Item = (&'a str, f32)>) {
        let mut changed = false;
        for (id, cutoff) in cutoffs {
            if let Some(counts) = self.words.iter_mut().find(|counts| counts.id == id && counts.cutoff != cutoff) {
                counts.cutoff = cutoff;
                changed = true;
            }
        }
        if changed {
            self.cutoff_changes += 1;
            self.write();
        }
    }

    fn run_started(&mut self, id: &str) {
        if let Some(counts) = self.words.iter_mut().find(|counts| counts.id == id) {
            counts.runs += 1;
        }
        self.write();
    }

    fn run_heard_speech(&mut self, id: &str) {
        if let Some(counts) = self.words.iter_mut().find(|counts| counts.id == id) {
            counts.runs_with_speech += 1;
        }
        self.write();
    }

    fn record(&mut self, detection: &Detection) {
        let hour = (self.minutes / MINUTES_PER_HOUR) as usize;
        if let Some(counts) = self.words.iter_mut().find(|counts| counts.id == detection.id) {
            counts.detections += 1;
            if counts.per_hour.len() <= hour {
                counts.per_hour.resize(hour + 1, 0);
            }
            counts.per_hour[hour] += 1;
        }
        if self.injected && self.detections.len() < MAX_INJECTED_DETECTIONS {
            self.detections.push(json!({"model": detection.id, "end_sample": detection.end_sample, "probability": rounded(detection.probability)}));
        }
        self.write();
    }

    fn advance(&mut self, position: u64, armed_samples: u64, highest: Vec<f32>) -> bool {
        self.armed_samples += armed_samples;
        for (counts, highest) in self.words.iter_mut().zip(highest) {
            counts.peak = counts.peak.max(highest);
        }
        let mut changed = false;
        if self.armed_samples >= MINUTE_SAMPLES {
            self.armed_samples -= MINUTE_SAMPLES;
            for counts in &mut self.words {
                let bin = ((counts.peak * HISTOGRAM_BINS as f32) as usize).min(HISTOGRAM_BINS - 1);
                counts.highest_per_minute[bin] += 1;
                counts.peak = 0.0;
            }
            self.minutes += 1;
            if self.minutes.is_multiple_of(MINUTES_PER_HOUR) {
                for counts in &mut self.words {
                    counts.per_hour.push(0);
                }
            }
            changed = true;
        }
        if position >= self.next_check {
            self.next_check += MINUTE_SAMPLES;
            changed = true;
            if !self.flag.is_file() {
                self.write();
                return false;
            }
        }
        if changed {
            self.write();
        }
        true
    }

    fn report(&self) -> Value {
        let models: Map<String, Value> = self
            .words
            .iter()
            .map(|counts| {
                (
                    counts.id.clone(),
                    json!({
                        "cutoff": rounded(counts.cutoff),
                        "sliding_window": counts.sliding_window,
                        "detections": counts.detections,
                        "detections_per_hour": counts.per_hour,
                        "highest_per_minute": counts.highest_per_minute,
                        "runs": counts.runs,
                        "runs_with_speech": counts.runs_with_speech,
                    }),
                )
            })
            .collect();
        let runs: u64 = self.words.iter().map(|counts| counts.runs).sum();
        let with_speech: u64 = self.words.iter().map(|counts| counts.runs_with_speech).sum();
        let mut report = json!({
            "input": if self.injected { "file" } else { "microphone" },
            "minutes": self.minutes,
            "cutoff_changes": self.cutoff_changes,
            "runs": {"started": runs, "with_speech": with_speech},
            "models": models,
        });
        if self.injected {
            report["detections"] = Value::Array(self.detections.clone());
        }
        report
    }

    fn write(&self) {
        let Some(directory) = self.path.parent().filter(|directory| directory.is_dir()) else {
            return;
        };
        let partial = directory.join(".wake-counts.json.tmp");
        let written = fs::write(&partial, format!("{}\n", self.report())).and_then(|()| fs::rename(&partial, &self.path));
        if written.is_err() {
            let _ = fs::remove_file(&partial);
        }
    }
}

fn rounded(value: f32) -> f64 {
    (f64::from(value) * 1000.0).round() / 1000.0
}

pub enum Heard {
    Nothing,
    WakeWord(Detection),
    CountingEnded,
}

pub struct Listener {
    detector: Detector,
    ids: Vec<String>,
    active: Vec<String>,
    position: u64,
    armed: bool,
    counter: Option<Counter>,
}

impl Listener {
    pub fn new(words: Vec<WakeWord>, counter: Option<Counter>, active: Vec<String>) -> Listener {
        let ids = words.iter().map(|word| word.id.clone()).collect();
        Listener { detector: Detector::new(words), ids, active, position: 0, armed: false, counter }
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    pub fn counting(&self) -> bool {
        self.counter.is_some()
    }

    pub fn configure(&mut self, active: Vec<String>, sensitivity: Sensitivity) {
        self.active = active;
        self.detector.set_cutoffs(|id| sensitivity_cutoff(id, sensitivity));
        if let Some(counter) = &mut self.counter {
            counter.cutoffs_changed(self.detector.words().iter().map(|word| (word.id.as_str(), word.cutoff())));
        }
    }

    pub fn run_started(&mut self, id: &str) {
        if let Some(counter) = &mut self.counter {
            counter.run_started(id);
        }
    }

    pub fn run_heard_speech(&mut self, id: &str) {
        if let Some(counter) = &mut self.counter {
            counter.run_heard_speech(id);
        }
    }

    pub fn restart(&mut self, origin: u64, injected: bool) {
        self.position = origin;
        self.armed = false;
        if let Some(counter) = &mut self.counter {
            counter.start(&self.detector, origin, injected);
        }
    }

    pub fn hear(&mut self, samples: &[i16], armed: bool) -> Heard {
        let mut detections = Vec::new();
        if !armed {
            self.armed = false;
        } else {
            if !self.armed {
                self.detector.reset(self.position);
                self.armed = true;
            }
            self.detector.push(samples, |detection| detections.push(detection));
        }
        self.position += samples.len() as u64;
        self.judge(detections, if armed { samples.len() as u64 } else { 0 })
    }

    fn judge(&mut self, detections: Vec<Detection>, armed_samples: u64) -> Heard {
        let wake = detections.iter().filter(|detection| self.active.contains(&detection.id)).max_by(|first, second| first.probability.total_cmp(&second.probability)).cloned();
        let Some(counter) = &mut self.counter else {
            return wake.map_or(Heard::Nothing, Heard::WakeWord);
        };
        for detection in &detections {
            counter.record(detection);
        }
        if !counter.advance(self.position, armed_samples, self.detector.take_highest()) {
            self.counter = None;
            return Heard::CountingEnded;
        }
        match wake {
            Some(detection) if !counter.injected => Heard::WakeWord(detection),
            _ => Heard::Nothing,
        }
    }
}

#[cfg(test)]
pub fn counting_for_test(path: PathBuf, flag: PathBuf, models: &[&str], active: &[&str]) -> Listener {
    let mut counter = Counter::new(path, flag);
    counter.words = models.iter().map(|id| Counts::new(id.to_string(), 0.69, 3)).collect();
    let mut listener = Listener::new(Vec::new(), Some(counter), active.iter().map(|id| id.to_string()).collect());
    listener.restart(0, false);
    listener
}

pub fn samples(chunk: &[u8]) -> Vec<i16> {
    chunk.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models() -> Option<PathBuf> {
        std::env::var_os("WALLVIEW_WAKE_MODELS").map(PathBuf::from)
    }

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-listener-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    const MANIFEST: &str = r#"{"type":"micro","wake_word":"Okay Nabu","model":"okay_nabu.tflite","trained_languages":["en","de"],"version":2,"micro":{"probability_cutoff":0.85,"feature_step_size":10,"sliding_window_size":5}}"#;

    #[test]
    fn the_sensitivity_sets_voice_pe_cutoffs_for_known_models_only() {
        let cutoffs = |id| Sensitivity::ALL.map(|sensitivity| sensitivity_cutoff(id, sensitivity));
        assert_eq!(cutoffs("okay_nabu"), [Some(217), Some(176), Some(143)]);
        assert_eq!(cutoffs("hey_jarvis"), [Some(247), Some(235), Some(212)]);
        assert_eq!(cutoffs("hey_mycroft"), [Some(253), Some(242), Some(237)]);
        assert_eq!(cutoffs("alexa"), [None, None, None]);
    }

    #[test]
    fn okay_nabu_averages_over_three_outputs_and_other_models_keep_their_manifest() {
        assert_eq!(sliding_window("okay_nabu"), Some(3));
        for id in ["hey_jarvis", "hey_mycroft", "alexa", "custom"] {
            assert_eq!(sliding_window(id), None, "{id}");
        }
    }

    #[test]
    fn the_count_report_names_the_window_of_each_model() {
        let mut counter = Counter::new(PathBuf::new(), PathBuf::new());
        counter.words.push(Counts::new("okay_nabu".into(), 0.69, 3));
        counter.words.push(Counts::new("alexa".into(), 0.9, 5));
        let report = counter.report();
        assert_eq!(report["models"]["okay_nabu"]["sliding_window"], 3);
        assert_eq!(report["models"]["alexa"]["sliding_window"], 5);
    }

    #[test]
    #[ignore = "needs WALLVIEW_WAKE_MODELS"]
    fn loading_applies_the_window_to_okay_nabu_only() {
        let Some(directory) = models() else {
            return;
        };
        let scratch = scratch("window");
        fs::copy(directory.join("okay_nabu.tflite"), scratch.join("okay_nabu.tflite")).unwrap();
        fs::write(scratch.join("okay_nabu.json"), MANIFEST).unwrap();
        fs::write(scratch.join("custom.json"), MANIFEST.replace("\"sliding_window_size\":5", "\"sliding_window_size\":7")).unwrap();
        let (words, problems) = load(&scratch, &["okay_nabu".to_string(), "custom".to_string()], Sensitivity::Moderately);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(words.iter().map(|word| (word.id.as_str(), word.window())).collect::<Vec<_>>(), [("okay_nabu", 3), ("custom", 7)]);
        fs::remove_dir_all(&scratch).unwrap();
    }

    #[test]
    fn lists_only_complete_microwakeword_models() {
        let directory = scratch("installed");
        fs::write(directory.join("okay_nabu.json"), MANIFEST).unwrap();
        fs::write(directory.join("okay_nabu.tflite"), b"x").unwrap();
        fs::write(directory.join("no_model.json"), MANIFEST.replace("okay_nabu.tflite", "missing.tflite")).unwrap();
        fs::write(directory.join("broken.json"), "{").unwrap();
        fs::write(directory.join("LICENSE"), "Apache").unwrap();
        let installed = installed_wake_words(&directory);
        assert_eq!(installed, vec![InstalledWakeWord { id: "okay_nabu".into(), phrase: "Okay Nabu".into(), languages: vec!["en".into(), "de".into()] }]);
        assert!(installed_wake_words(&directory.join("absent")).is_empty());
        let (words, problems) = load(&directory, &["okay_nabu".to_string(), "absent".to_string()], Sensitivity::Slightly);
        assert!(words.is_empty());
        assert_eq!(problems.len(), 2);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn converts_little_endian_chunks() {
        assert_eq!(samples(&[0x01, 0x00, 0xff, 0xff, 0x00, 0x80, 0x07]), vec![1, -1, i16::MIN]);
    }

    fn detection(id: &str, probability: f32) -> Detection {
        Detection { id: id.to_string(), phrase: id.to_string(), probability, peak: probability, cutoff: 0.69, end_sample: 4000 }
    }

    fn strings(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    struct Counting {
        listener: Listener,
        directory: PathBuf,
        flag: PathBuf,
        path: PathBuf,
    }

    impl Counting {
        fn new(name: &str, active: &[&str], injected: bool) -> Counting {
            let directory = scratch(name);
            let flag = directory.join("wake-count");
            fs::write(&flag, "").unwrap();
            let path = directory.join("wake-counts.json");
            let mut listener = counting_for_test(path.clone(), flag.clone(), &["okay_nabu", "hey_jarvis"], active);
            listener.restart(0, injected);
            Counting { listener, directory, flag, path }
        }

        fn report(&self) -> Value {
            serde_json::from_str(&fs::read_to_string(&self.path).unwrap()).unwrap()
        }

        fn hear_seconds(&mut self, seconds: usize, armed: bool) -> Vec<Heard> {
            (0..seconds).map(|_| self.listener.hear(&[0; 16_000], armed)).collect()
        }
    }

    impl Drop for Counting {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn an_active_detection_while_counting_starts_a_run_and_is_counted() {
        let mut counting = Counting::new("active", &["okay_nabu"], false);
        let heard = counting.listener.judge(vec![detection("okay_nabu", 0.9)], 512);
        assert!(matches!(heard, Heard::WakeWord(detection) if detection.id == "okay_nabu"));
        let report = counting.listener.counter.as_ref().unwrap().report();
        assert_eq!(report["models"]["okay_nabu"]["detections"], 1);
        assert_eq!(report["models"]["okay_nabu"]["detections_per_hour"], json!([1]));
        assert_eq!(counting.report()["models"]["okay_nabu"]["detections"], 1);
    }

    #[test]
    fn a_detection_by_a_model_that_is_not_active_is_only_counted() {
        let mut counting = Counting::new("inactive", &["okay_nabu"], false);
        assert!(matches!(counting.listener.judge(vec![detection("hey_jarvis", 0.99)], 512), Heard::Nothing));
        let report = counting.report();
        assert_eq!(report["models"]["hey_jarvis"]["detections"], 1);
        assert_eq!(report["models"]["okay_nabu"]["detections"], 0);
    }

    #[test]
    fn the_active_detection_with_the_highest_probability_wins_over_a_louder_inactive_one() {
        let mut counting = Counting::new("best", &["okay_nabu", "hey_mycroft"], false);
        let heard = counting.listener.judge(vec![detection("hey_jarvis", 0.99), detection("okay_nabu", 0.7), detection("hey_mycroft", 0.8)], 512);
        assert!(matches!(heard, Heard::WakeWord(detection) if detection.id == "hey_mycroft"));
        let report = counting.report();
        assert_eq!(report["models"]["okay_nabu"]["detections"], 1);
        assert_eq!(report["models"]["hey_jarvis"]["detections"], 1);
    }

    #[test]
    fn without_counting_only_active_models_are_heard() {
        let mut listener = Listener::new(Vec::new(), None, strings(&["okay_nabu"]));
        assert!(matches!(listener.judge(vec![detection("okay_nabu", 0.9)], 512), Heard::WakeWord(_)));
        assert!(matches!(listener.judge(vec![detection("hey_jarvis", 0.9)], 512), Heard::Nothing));
        listener.run_started("okay_nabu");
    }

    #[test]
    fn a_change_of_the_active_models_applies_at_once_and_the_counter_keeps_running() {
        let mut counting = Counting::new("configure", &["okay_nabu"], false);
        counting.listener.configure(strings(&["hey_jarvis"]), Sensitivity::Very);
        assert!(counting.listener.counting());
        assert!(matches!(counting.listener.judge(vec![detection("okay_nabu", 0.9)], 512), Heard::Nothing));
        assert!(matches!(counting.listener.judge(vec![detection("hey_jarvis", 0.95)], 512), Heard::WakeWord(_)));
        let report = counting.report();
        assert_eq!(report["models"]["okay_nabu"]["detections"], 1);
        assert_eq!(report["models"]["hey_jarvis"]["detections"], 1);
    }

    #[test]
    fn injected_test_input_is_counted_without_starting_runs() {
        let mut counting = Counting::new("injected", &["okay_nabu"], true);
        assert!(matches!(counting.listener.judge(vec![detection("okay_nabu", 0.9)], 512), Heard::Nothing));
        let report = counting.report();
        assert_eq!(report["input"], "file");
        assert_eq!(report["detections"], json!([{"model": "okay_nabu", "end_sample": 4000, "probability": 0.9}]));
    }

    #[test]
    fn minutes_count_only_the_time_the_detector_was_armed() {
        let mut counting = Counting::new("armed", &["okay_nabu"], false);
        counting.hear_seconds(130, false);
        assert_eq!(counting.report()["minutes"], 0);
        counting.hear_seconds(59, true);
        counting.listener.counter.as_ref().unwrap().write();
        assert_eq!(counting.report()["minutes"], 0);
        counting.hear_seconds(1, true);
        counting.hear_seconds(10, false);
        counting.listener.counter.as_ref().unwrap().write();
        let report = counting.report();
        assert_eq!(report["minutes"], 1);
        assert_eq!(report["models"]["okay_nabu"]["detections_per_hour"], json!([0]));
        assert_eq!(report["models"]["okay_nabu"]["highest_per_minute"].as_array().unwrap().len(), HISTOGRAM_BINS);
    }

    #[test]
    fn runs_and_whether_home_assistant_heard_speech_are_counted_per_model() {
        let mut counting = Counting::new("runs", &["okay_nabu"], false);
        counting.listener.run_started("okay_nabu");
        counting.listener.run_heard_speech("okay_nabu");
        counting.listener.run_started("okay_nabu");
        let report = counting.report();
        assert_eq!(report["runs"], json!({"started": 2, "with_speech": 1}));
        assert_eq!(report["models"]["okay_nabu"]["runs"], 2);
        assert_eq!(report["models"]["okay_nabu"]["runs_with_speech"], 1);
        assert_eq!(report["models"]["hey_jarvis"]["runs"], 0);
    }

    fn counter(counting: &mut Counting) -> &mut Counter {
        counting.listener.counter.as_mut().unwrap()
    }

    #[test]
    fn every_armed_minute_adds_its_peak_to_the_histogram_of_each_model() {
        let mut counting = Counting::new("bins", &["okay_nabu"], false);
        counter(&mut counting).advance(100, MINUTE_SAMPLES / 2, vec![0.52, 0.04]);
        counter(&mut counting).advance(200, MINUTE_SAMPLES / 2, vec![0.3, 0.0]);
        counter(&mut counting).advance(300, MINUTE_SAMPLES, vec![1.0, 0.99]);
        let report = counting.report();
        let histogram = |id: &str| -> Vec<u64> { serde_json::from_value(report["models"][id]["highest_per_minute"].clone()).unwrap() };
        assert_eq!(report["minutes"], 2);
        assert_eq!(histogram("okay_nabu")[10], 1);
        assert_eq!(histogram("okay_nabu")[HISTOGRAM_BINS - 1], 1);
        assert_eq!(histogram("hey_jarvis")[0], 1);
        assert_eq!(histogram("hey_jarvis")[HISTOGRAM_BINS - 1], 1);
        assert_eq!(histogram("okay_nabu").iter().sum::<u64>(), 2);
    }

    #[test]
    fn the_detections_per_hour_roll_over_after_sixty_armed_minutes() {
        let mut counting = Counting::new("hours", &["okay_nabu"], false);
        counting.listener.judge(vec![detection("okay_nabu", 0.9)], 0);
        for _ in 0..MINUTES_PER_HOUR {
            counter(&mut counting).advance(0, MINUTE_SAMPLES, Vec::new());
        }
        assert_eq!(counting.report()["models"]["okay_nabu"]["detections_per_hour"], json!([1, 0]));
        assert_eq!(counting.report()["models"]["hey_jarvis"]["detections_per_hour"], json!([0, 0]));
        counting.listener.judge(vec![detection("okay_nabu", 0.9)], 0);
        assert_eq!(counting.report()["models"]["okay_nabu"]["detections_per_hour"], json!([1, 1]));
    }

    #[test]
    fn a_peak_and_a_partial_minute_survive_a_re_arm_and_a_reopened_capture() {
        let mut counting = Counting::new("rearm", &["okay_nabu"], false);
        counter(&mut counting).advance(100, MINUTE_SAMPLES / 4, vec![0.72, 0.0]);
        counting.hear_seconds(1, false);
        counting.hear_seconds(1, true);
        counting.listener.restart(4000, false);
        counting.hear_seconds(1, false);
        counter(&mut counting).advance(200, MINUTE_SAMPLES / 4, vec![0.1, 0.0]);
        counter(&mut counting).advance(300, MINUTE_SAMPLES / 2, vec![0.2, 0.0]);
        let report = counting.report();
        assert_eq!(report["minutes"], 1);
        let histogram: Vec<u64> = serde_json::from_value(report["models"]["okay_nabu"]["highest_per_minute"].clone()).unwrap();
        assert_eq!(histogram[14], 1);
        assert_eq!(histogram.iter().sum::<u64>(), 1);
    }

    #[test]
    fn a_change_of_the_cutoff_is_counted_once_per_change() {
        let mut counting = Counting::new("cutoffs", &["okay_nabu"], false);
        counter(&mut counting).cutoffs_changed([("okay_nabu", 0.69), ("hey_jarvis", 0.69)]);
        assert_eq!(counting.report()["cutoff_changes"], 0);
        counter(&mut counting).cutoffs_changed([("okay_nabu", 0.561), ("hey_jarvis", 0.831), ("alexa", 0.5)]);
        let report = counting.report();
        assert_eq!(report["cutoff_changes"], 1);
        assert_eq!(report["models"]["okay_nabu"]["cutoff"], 0.561);
        assert_eq!(report["models"]["hey_jarvis"]["cutoff"], 0.831);
        counter(&mut counting).cutoffs_changed([("okay_nabu", 0.561)]);
        assert_eq!(counting.report()["cutoff_changes"], 1);
    }

    #[test]
    fn the_last_armed_minute_is_written_when_the_flag_is_gone() {
        let mut counting = Counting::new("last", &["okay_nabu"], false);
        fs::remove_file(&counting.flag).unwrap();
        assert!(!counter(&mut counting).advance(MINUTE_SAMPLES, MINUTE_SAMPLES, vec![0.5, 0.5]));
        assert_eq!(counting.report()["minutes"], 1);
    }

    #[test]
    fn the_report_holds_numbers_only() {
        let counting = Counting::new("schema", &["okay_nabu"], false);
        let report = counting.report();
        let mut keys: Vec<&String> = report.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["cutoff_changes", "input", "minutes", "models", "runs"]);
        let mut keys: Vec<&String> = report["models"]["okay_nabu"].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["cutoff", "detections", "detections_per_hour", "highest_per_minute", "runs", "runs_with_speech", "sliding_window"]);
        assert_eq!(report["input"], "microphone");
        assert_eq!(report["runs"], json!({"started": 0, "with_speech": 0}));
    }

    #[test]
    fn removing_the_flag_ends_counting_within_a_minute() {
        let mut counting = Counting::new("flag", &["okay_nabu"], false);
        fs::remove_file(&counting.flag).unwrap();
        let heard = counting.hear_seconds(59, false);
        assert!(heard.iter().all(|heard| matches!(heard, Heard::Nothing)));
        assert!(counting.listener.counting());
        assert!(matches!(counting.hear_seconds(1, false).pop(), Some(Heard::CountingEnded)));
        assert!(!counting.listener.counting());
    }

    fn okay_nabu() -> Option<Vec<WakeWord>> {
        let directory = models()?;
        let (words, problems) = load(&directory, &["okay_nabu".to_string()], Sensitivity::Slightly);
        assert!(problems.is_empty(), "{problems:?}");
        Some(words)
    }

    fn noise(count: usize, seed: &mut u32) -> Vec<i16> {
        (0..count)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((*seed >> 16) as i16) >> 6
            })
            .collect()
    }

    #[test]
    #[ignore = "needs WALLVIEW_WAKE_MODELS"]
    fn counts_minutes_and_writes_numbers_only() {
        let Some(words) = okay_nabu() else {
            return;
        };
        let directory = scratch("counts");
        let flag = directory.join("wake-count");
        fs::write(&flag, "").unwrap();
        let path = directory.join("wake-counts.json");
        let mut listener = Listener::new(words, Some(Counter::new(path.clone(), flag.clone())), vec!["okay_nabu".to_string()]);
        listener.restart(4000, true);
        let mut seed = 7;
        let chunk = 512;
        let minute_chunks = (MINUTE_SAMPLES as usize).div_ceil(chunk);
        for index in 0..minute_chunks * 50 / 49 + 2 {
            assert!(matches!(listener.hear(&noise(chunk, &mut seed), index % 50 != 0), Heard::Nothing));
        }
        let report: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(report["input"], "file");
        assert_eq!(report["minutes"], 1);
        assert_eq!(report["models"]["okay_nabu"]["cutoff"], 0.851);
        assert_eq!(report["models"]["okay_nabu"]["sliding_window"], 3);
        assert_eq!(report["models"]["okay_nabu"]["detections"], 0);
        assert_eq!(report["models"]["okay_nabu"]["detections_per_hour"], json!([0]));
        assert_eq!(report["models"]["okay_nabu"]["runs"], 0);
        assert_eq!(report["models"]["okay_nabu"]["runs_with_speech"], 0);
        assert_eq!(report["runs"], json!({"started": 0, "with_speech": 0}));
        assert_eq!(report["cutoff_changes"], 0);
        let histogram: Vec<u64> = serde_json::from_value(report["models"]["okay_nabu"]["highest_per_minute"].clone()).unwrap();
        assert_eq!(histogram.len(), HISTOGRAM_BINS);
        assert_eq!(histogram.iter().sum::<u64>(), 1);
        assert_eq!(report["detections"], json!([]));
        listener.restart(4000, true);
        let report: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(report["minutes"], 1);
        listener.configure(vec!["okay_nabu".to_string()], Sensitivity::Very);
        let report: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(report["models"]["okay_nabu"]["cutoff"], 0.561);
        assert_eq!(report["cutoff_changes"], 1);
        fs::remove_file(&flag).unwrap();
        let mut ended = false;
        for _ in 0..minute_chunks + 1 {
            ended |= matches!(listener.hear(&noise(chunk, &mut seed), true), Heard::CountingEnded);
        }
        assert!(ended);
        assert!(!listener.counting());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    #[ignore = "needs WALLVIEW_WAKE_MODELS"]
    fn a_disarmed_listener_hears_nothing_and_starts_clean() {
        let Some(words) = okay_nabu() else {
            return;
        };
        let mut listener = Listener::new(words, None, vec!["okay_nabu".to_string()]);
        listener.restart(0, false);
        let mut seed = 3;
        for _ in 0..100 {
            assert!(matches!(listener.hear(&noise(512, &mut seed), false), Heard::Nothing));
        }
        assert_eq!(listener.position, 51_200);
        assert!(!listener.armed);
        assert!(matches!(listener.hear(&noise(512, &mut seed), true), Heard::Nothing));
        assert!(listener.armed);
        assert_eq!(listener.ids(), ["okay_nabu"]);
    }
}
