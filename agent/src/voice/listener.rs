use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::wake::detector::{Detection, Detector, Manifest, WakeWord};

pub const MODEL_DIRECTORY: &str = "/usr/share/wallview/wake-words";
pub const MAX_ACTIVE_WAKE_WORDS: usize = 2;
const MAX_INSTALLED: usize = 16;
const MAX_MANIFEST_BYTES: u64 = 64 << 10;
const HISTOGRAM_BINS: usize = 20;
const MINUTE_SAMPLES: u64 = 16_000 * 60;
const MINUTES_PER_HOUR: u64 = 60;
const MAX_INJECTED_DETECTIONS: usize = 10_000;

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

pub fn load(directory: &Path, ids: &[String]) -> (Vec<WakeWord>, Vec<String>) {
    let mut words = Vec::new();
    let mut problems = Vec::new();
    for id in ids {
        match WakeWord::open(&directory.join(format!("{id}.json"))) {
            Ok(word) => words.push(word),
            Err(problem) => problems.push(format!("{id}: {problem}")),
        }
    }
    (words, problems)
}

struct Counts {
    id: String,
    cutoff: f32,
    detections: u64,
    per_hour: Vec<u64>,
    highest_per_minute: [u64; HISTOGRAM_BINS],
}

pub struct Counter {
    path: PathBuf,
    flag: PathBuf,
    injected: bool,
    words: Vec<Counts>,
    minute_ends: u64,
    minutes: u64,
    detections: Vec<Value>,
}

impl Counter {
    pub fn new(path: PathBuf, flag: PathBuf) -> Counter {
        Counter { path, flag, injected: false, words: Vec::new(), minute_ends: MINUTE_SAMPLES, minutes: 0, detections: Vec::new() }
    }

    fn start(&mut self, detector: &Detector, origin: u64, injected: bool) {
        self.injected = injected;
        self.minute_ends = origin + MINUTE_SAMPLES;
        if self.words.is_empty() {
            self.words = detector
                .words()
                .iter()
                .map(|word| Counts { id: word.id.clone(), cutoff: word.cutoff(), detections: 0, per_hour: vec![0], highest_per_minute: [0; HISTOGRAM_BINS] })
                .collect();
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

    fn advance(&mut self, position: u64, detector: &mut Detector) -> bool {
        if position < self.minute_ends {
            return true;
        }
        for (counts, highest) in self.words.iter_mut().zip(detector.take_highest()) {
            let bin = ((highest * HISTOGRAM_BINS as f32) as usize).min(HISTOGRAM_BINS - 1);
            counts.highest_per_minute[bin] += 1;
        }
        self.minutes += 1;
        self.minute_ends += MINUTE_SAMPLES;
        if !self.flag.is_file() {
            return false;
        }
        if self.minutes % MINUTES_PER_HOUR == 0 {
            for counts in &mut self.words {
                counts.per_hour.push(0);
            }
        }
        self.write();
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
                        "detections": counts.detections,
                        "detections_per_hour": counts.per_hour,
                        "highest_per_minute": counts.highest_per_minute,
                    }),
                )
            })
            .collect();
        let mut report = json!({"input": if self.injected { "file" } else { "microphone" }, "minutes": self.minutes, "models": models});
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
    position: u64,
    armed: bool,
    counter: Option<Counter>,
}

impl Listener {
    pub fn new(words: Vec<WakeWord>, counter: Option<Counter>) -> Listener {
        let ids = words.iter().map(|word| word.id.clone()).collect();
        Listener { detector: Detector::new(words), ids, position: 0, armed: false, counter }
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    pub fn counting(&self) -> bool {
        self.counter.is_some()
    }

    pub fn restart(&mut self, origin: u64, injected: bool) {
        self.position = origin;
        self.armed = false;
        self.detector.take_highest();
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
        let Some(counter) = &mut self.counter else {
            return detections.into_iter().max_by(|first, second| first.probability.total_cmp(&second.probability)).map_or(Heard::Nothing, Heard::WakeWord);
        };
        for detection in &detections {
            counter.record(detection);
        }
        if counter.advance(self.position, &mut self.detector) {
            Heard::Nothing
        } else {
            self.counter = None;
            Heard::CountingEnded
        }
    }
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
        let (words, problems) = load(&directory, &["okay_nabu".to_string(), "absent".to_string()]);
        assert!(words.is_empty());
        assert_eq!(problems.len(), 2);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn converts_little_endian_chunks() {
        assert_eq!(samples(&[0x01, 0x00, 0xff, 0xff, 0x00, 0x80, 0x07]), vec![1, -1, i16::MIN]);
    }

    fn okay_nabu() -> Option<Vec<WakeWord>> {
        let directory = models()?;
        let (words, problems) = load(&directory, &["okay_nabu".to_string()]);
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
        let mut listener = Listener::new(words, Some(Counter::new(path.clone(), flag.clone())));
        listener.restart(4000, true);
        let mut seed = 7;
        let chunk = 512;
        let minute_chunks = (MINUTE_SAMPLES as usize).div_ceil(chunk);
        for index in 0..minute_chunks + 1 {
            assert!(matches!(listener.hear(&noise(chunk, &mut seed), index % 50 != 0), Heard::Nothing));
        }
        let report: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(report["input"], "file");
        assert_eq!(report["minutes"], 1);
        assert_eq!(report["models"]["okay_nabu"]["cutoff"], 0.847);
        assert_eq!(report["models"]["okay_nabu"]["detections"], 0);
        assert_eq!(report["models"]["okay_nabu"]["detections_per_hour"], json!([0]));
        let histogram: Vec<u64> = serde_json::from_value(report["models"]["okay_nabu"]["highest_per_minute"].clone()).unwrap();
        assert_eq!(histogram.len(), HISTOGRAM_BINS);
        assert_eq!(histogram.iter().sum::<u64>(), 1);
        assert_eq!(report["detections"], json!([]));
        listener.restart(4000, true);
        let report: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(report["minutes"], 1);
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
        let mut listener = Listener::new(words, None);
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
