use std::path::Path;

use super::flatbuffer::{error, Error};
use super::frontend::{quantize, Frontend, CHANNELS, STEP, WINDOW};
use super::model::Model;

pub const COOL_OFF_SLICES: i32 = 100;
const MAX_WINDOW: usize = 100;
const MAX_MODEL_BYTES: u64 = 1 << 20;
const MAX_MANIFEST_BYTES: u64 = 64 << 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub phrase: String,
    pub model: String,
    pub cutoff: f32,
    pub window: usize,
    pub languages: Vec<String>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, Error> {
        let value: serde_json::Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(problem) => return error(format!("manifest is not JSON: {problem}")),
        };
        if value["type"] != "micro" || value["version"] != 2 {
            return error("manifest is not a microWakeWord version 2 manifest");
        }
        let phrase = match value["wake_word"].as_str() {
            Some(phrase) if !phrase.trim().is_empty() => phrase.trim().to_string(),
            _ => return error("manifest has no wake word"),
        };
        let model = match value["model"].as_str() {
            Some(name) if name.ends_with(".tflite") && !name.contains('/') && !name.contains('\\') && !name.starts_with('.') => name.to_string(),
            _ => return error("manifest model must be a plain .tflite file name"),
        };
        let micro = &value["micro"];
        let cutoff = match micro["probability_cutoff"].as_f64() {
            Some(cutoff) if cutoff > 0.0 && cutoff <= 1.0 => cutoff as f32,
            _ => return error("probability cutoff must be in (0, 1]"),
        };
        let window = match micro["sliding_window_size"].as_u64() {
            Some(size) if (1..=MAX_WINDOW as u64).contains(&size) => size as usize,
            _ => return error("sliding window size out of range"),
        };
        if micro["feature_step_size"].as_u64() != Some(10) {
            return error("only a feature step of 10 ms is supported");
        }
        let languages = value["trained_languages"].as_array().map(|list| list.iter().filter_map(|item| item.as_str().map(str::to_string)).collect()).unwrap_or_default();
        Ok(Manifest { phrase, model, cutoff, window, languages })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    pub id: String,
    pub phrase: String,
    pub probability: f32,
    pub peak: f32,
    pub cutoff: f32,
    pub end_sample: u64,
}

#[derive(Debug, Clone)]
struct Smoother {
    cutoff: u8,
    values: Vec<u8>,
    last: usize,
    ignore: i32,
    fresh: bool,
    highest: u8,
}

impl Smoother {
    fn new(cutoff: f32, window: usize) -> Self {
        Smoother { cutoff: (cutoff * 255.0) as u8, values: vec![0; window], last: 0, ignore: -COOL_OFF_SLICES, fresh: false, highest: 0 }
    }

    fn set_window(&mut self, window: usize) {
        self.values = vec![0; window.clamp(1, MAX_WINDOW)];
        self.last = 0;
    }

    fn clear(&mut self) {
        self.values.fill(0);
        self.ignore = -COOL_OFF_SLICES;
    }

    fn restart(&mut self) {
        self.clear();
        self.last = 0;
        self.fresh = false;
    }

    fn mean(&self) -> u8 {
        let sum: u32 = self.values.iter().map(|&value| u32::from(value)).sum();
        (sum / self.values.len() as u32) as u8
    }

    fn slice(&mut self, probability: Option<u8>) -> Option<(u8, u8)> {
        if let Some(probability) = probability {
            self.last = (self.last + 1) % self.values.len();
            self.values[self.last] = probability;
            self.fresh = true;
            self.highest = self.highest.max(self.mean());
        }
        if self.values[self.last] < self.cutoff {
            self.ignore = (self.ignore + 1).min(0);
        }
        if !self.fresh || self.ignore < 0 {
            return None;
        }
        self.fresh = false;
        let sum: u32 = self.values.iter().map(|&value| u32::from(value)).sum();
        let count = self.values.len() as u32;
        if sum > u32::from(self.cutoff) * count {
            let peak = self.values.iter().copied().max().unwrap_or(0);
            self.clear();
            return Some(((sum / count) as u8, peak));
        }
        None
    }
}

pub struct WakeWord {
    pub id: String,
    pub phrase: String,
    model: Model,
    smoother: Smoother,
    step: usize,
}

impl WakeWord {
    pub fn new(id: &str, manifest: &Manifest, model: &[u8]) -> Result<WakeWord, Error> {
        let model = Model::parse(model)?;
        if model.features != CHANNELS || model.stride == 0 {
            return error(format!("model expects {} features per slice, the frontend gives {CHANNELS}", model.features));
        }
        Ok(WakeWord { id: id.to_string(), phrase: manifest.phrase.clone(), model, smoother: Smoother::new(manifest.cutoff, manifest.window), step: 0 })
    }

    pub fn open(manifest_path: &Path) -> Result<WakeWord, Error> {
        let id = match manifest_path.file_stem().and_then(|stem| stem.to_str()) {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => return error("manifest file has no usable name"),
        };
        let manifest = Manifest::parse(&String::from_utf8_lossy(&read_limited(manifest_path, MAX_MANIFEST_BYTES)?))?;
        let directory = manifest_path.parent().unwrap_or(Path::new("."));
        let model = read_limited(&directory.join(&manifest.model), MAX_MODEL_BYTES)?;
        WakeWord::new(&id, &manifest, &model)
    }

    pub fn cutoff(&self) -> f32 {
        f32::from(self.smoother.cutoff) / 255.0
    }

    pub fn set_cutoff(&mut self, cutoff: u8) {
        self.smoother.cutoff = cutoff;
    }

    pub fn window(&self) -> usize {
        self.smoother.values.len()
    }

    pub fn set_window(&mut self, window: usize) {
        self.smoother.set_window(window);
    }

    fn reset(&mut self) {
        self.model.reset();
        self.model.input_mut().fill(0);
        self.smoother.restart();
        self.step = 0;
    }

    fn slice(&mut self, features: &[i8; CHANNELS]) -> Option<(u8, u8)> {
        let stride = self.model.stride;
        self.model.input_mut()[self.step * CHANNELS..(self.step + 1) * CHANNELS].copy_from_slice(features);
        self.step += 1;
        let probability = if self.step == stride {
            self.step = 0;
            Some(self.model.invoke())
        } else {
            None
        };
        self.smoother.slice(probability)
    }
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(problem) => return error(format!("cannot open {}: {problem}", path.display())),
    };
    let mut data = Vec::new();
    if let Err(problem) = file.take(limit + 1).read_to_end(&mut data) {
        return error(format!("cannot read {}: {problem}", path.display()));
    }
    if data.len() as u64 > limit {
        return error(format!("{} is larger than {limit} bytes", path.display()));
    }
    Ok(data)
}

pub struct Detector {
    frontend: Frontend,
    words: Vec<WakeWord>,
    origin: u64,
    frames: u64,
}

impl Detector {
    pub fn new(words: Vec<WakeWord>) -> Detector {
        Detector { frontend: Frontend::new(), words, origin: 0, frames: 0 }
    }

    pub fn words(&self) -> &[WakeWord] {
        &self.words
    }

    pub fn set_cutoffs(&mut self, cutoff: impl Fn(&str) -> Option<u8>) {
        for word in &mut self.words {
            if let Some(cutoff) = cutoff(&word.id) {
                word.set_cutoff(cutoff);
            }
        }
    }

    pub fn take_highest(&mut self) -> Vec<f32> {
        self.words.iter_mut().map(|word| f32::from(std::mem::take(&mut word.smoother.highest)) / 255.0).collect()
    }

    pub fn reset(&mut self, position: u64) {
        self.frontend.reset();
        for word in &mut self.words {
            word.reset();
        }
        self.origin = position;
        self.frames = 0;
    }

    pub fn push(&mut self, samples: &[i16], mut detected: impl FnMut(Detection)) {
        let Detector { frontend, words, origin, frames } = self;
        frontend.push(samples, |features| {
            let mut quantized = [0i8; CHANNELS];
            for (target, &feature) in quantized.iter_mut().zip(features) {
                *target = quantize(feature);
            }
            let end_sample = *origin + (WINDOW + STEP * *frames as usize) as u64;
            *frames += 1;
            for word in words.iter_mut() {
                if let Some((average, peak)) = word.slice(&quantized) {
                    detected(Detection {
                        id: word.id.clone(),
                        phrase: word.phrase.clone(),
                        probability: f32::from(average) / 255.0,
                        peak: f32::from(peak) / 255.0,
                        cutoff: word.cutoff(),
                        end_sample,
                    });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{"type":"micro","wake_word":"Okay Nabu","author":"x","website":"x","model":"okay_nabu.tflite","trained_languages":["en","de"],"version":2,"micro":{"probability_cutoff":0.85,"feature_step_size":10,"sliding_window_size":5,"tensor_arena_size":37000,"minimum_esphome_version":"2024.7.0"}}"#;

    #[test]
    fn parses_a_microwakeword_manifest() {
        let manifest = Manifest::parse(MANIFEST).unwrap();
        assert_eq!(manifest.phrase, "Okay Nabu");
        assert_eq!(manifest.model, "okay_nabu.tflite");
        assert_eq!(manifest.window, 5);
        assert_eq!(manifest.languages, vec!["en", "de"]);
        assert_eq!(Smoother::new(manifest.cutoff, manifest.window).cutoff, 216);
        assert_eq!(Smoother::new(0.97, 5).cutoff, 247);
    }

    #[test]
    fn rejects_unsafe_or_foreign_manifests() {
        for (from, to) in [
            ("okay_nabu.tflite", "../okay_nabu.tflite"),
            ("okay_nabu.tflite", "sub/okay_nabu.tflite"),
            ("okay_nabu.tflite", "okay_nabu.bin"),
            ("\"micro\",\"wake", "\"openwakeword\",\"wake"),
            ("\"version\":2", "\"version\":1"),
            ("\"feature_step_size\":10", "\"feature_step_size\":20"),
            ("0.85", "1.5"),
            ("\"sliding_window_size\":5", "\"sliding_window_size\":0"),
        ] {
            assert!(Manifest::parse(&MANIFEST.replace(from, to)).is_err(), "{to}");
        }
        assert!(Manifest::parse("not json").is_err());
    }

    fn run(smoother: &mut Smoother, slices: &[Option<u8>]) -> Vec<(usize, (u8, u8))> {
        slices.iter().enumerate().filter_map(|(index, &probability)| smoother.slice(probability).map(|result| (index, result))).collect()
    }

    #[test]
    fn needs_one_second_before_the_first_detection() {
        let mut smoother = Smoother::new(0.5, 3);
        let slices: Vec<Option<u8>> = (0..120).map(|index| if index % 3 == 2 { Some(255) } else { None }).collect();
        let detections = run(&mut smoother, &slices);
        assert!(detections.is_empty());
        let mut smoother = Smoother::new(0.5, 3);
        let mut slices: Vec<Option<u8>> = (0..100).map(|index| if index % 3 == 2 { Some(0) } else { None }).collect();
        slices.extend([Some(255), Some(255)]);
        assert_eq!(run(&mut smoother, &slices), vec![(101, (170, 255))]);
    }

    #[test]
    fn detects_when_the_window_average_passes_the_cutoff() {
        let mut smoother = Smoother::new(0.5, 3);
        smoother.ignore = 0;
        let detections = run(&mut smoother, &[Some(100), Some(130), Some(150), Some(140)]);
        assert_eq!(detections, vec![(3, (140, 150))]);
        let mut smoother = Smoother::new(0.5, 3);
        smoother.ignore = 0;
        assert!(run(&mut smoother, &[Some(127), Some(127), Some(127)]).is_empty());
    }

    #[test]
    fn a_shorter_window_detects_two_outputs_sooner() {
        let mut slices: Vec<Option<u8>> = vec![Some(0); 100];
        slices.extend([Some(200); 4]);
        let mut manifest_window = Smoother::new(0.5, 5);
        assert_eq!(run(&mut manifest_window, &slices), vec![(103, (160, 200))]);
        let mut shorter = Smoother::new(0.5, 5);
        shorter.set_window(3);
        assert_eq!(shorter.values.len(), 3);
        assert_eq!(run(&mut shorter, &slices), vec![(101, (133, 200))]);
    }

    #[test]
    fn cools_off_after_a_detection() {
        let mut smoother = Smoother::new(0.5, 2);
        smoother.ignore = 0;
        let mut slices = vec![Some(200), Some(200)];
        slices.extend(std::iter::repeat_n(Some(200), 50));
        let detections = run(&mut smoother, &slices);
        assert_eq!(detections.len(), 1);
        assert_eq!(smoother.ignore, -COOL_OFF_SLICES);
        let mut quiet = vec![Some(0); 100];
        quiet.push(Some(200));
        quiet.push(Some(200));
        let detections = run(&mut smoother, &quiet);
        assert_eq!(detections.len(), 1);
    }

    #[test]
    fn a_held_back_window_is_checked_again_once_the_cool_off_ends() {
        let mut smoother = Smoother::new(0.5, 2);
        smoother.ignore = -1;
        assert_eq!(smoother.slice(Some(255)), None);
        assert_eq!(smoother.slice(Some(100)), Some((177, 255)));
    }

    #[test]
    fn keeps_the_highest_window_average_also_in_the_cool_off() {
        let mut smoother = Smoother::new(0.9, 2);
        run(&mut smoother, &[Some(100), Some(200), None, Some(0)]);
        assert_eq!(smoother.ignore, -COOL_OFF_SLICES + 4);
        assert_eq!(smoother.highest, 150);
        smoother.restart();
        assert_eq!(smoother.highest, 150);
    }
}
