use std::path::PathBuf;

use sha2::{Digest, Sha256};

use super::detector::{Detector, WakeWord};
use super::frontend::{quantize, Frontend, CHANNELS};
use super::model::Model;

const GAINS: [i32; 12] = [0, 1, 8, 2, 16, 0, 4, 12, 1, 64, 3, 10];
const PERIODS: [i32; 12] = [37, 37, 23, 61, 17, 90, 29, 41, 53, 13, 71, 31];
const SIGNAL_SAMPLES: usize = 48_000;
const FEATURE_FRAMES: usize = 298;
const FEATURES_HASH: u64 = 0xdae6_4243_1d8e_1fbb;
const INPUTS_HASH: u64 = 0xd57c_e2a1_c449_29ce;
const RANDOM_BYTES: usize = 120 * 3 * 40;

const MODELS: [(&str, &str, u64); 4] = [
    ("okay_nabu", "d89128c4d16a72de429119fb2254ce46649553c2a24f5dd840175c80d7b9d094", 0x543b_3b51_f9fb_91f5),
    ("hey_jarvis", "21a7976add39ee24ec96c63d96b7aaa18e24d1d9824b963e451da8feb4b78b77", 0x9e6a_5dda_1a21_1f57),
    ("hey_mycroft", "c2a9b6ed51182db72e014781d5a4ece1929dc232a40b5b4be384f0295f0e1571", 0x7118_93ed_3a76_bd83),
    ("alexa", "9011a8155b04de858c48038529235cbc0e42e9fca05a55bf588cb80a653a723b", 0x33c8_f9a5_5bfa_976e),
];

fn xorshift(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

fn signal(count: usize) -> Vec<i16> {
    let mut state = 0x1234_5678u32;
    (0..count)
        .map(|index| {
            let noise = (xorshift(&mut state) >> 20) as i32 - 2048;
            let segment = (index / 4000) % GAINS.len();
            let period = PERIODS[segment];
            let tone = (index as i32 % period) * 16000 / period - 8000;
            ((tone + noise) * GAINS[segment] / 16).clamp(-32768, 32767) as i16
        })
        .collect()
}

fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

fn features(chunk: usize) -> Vec<u16> {
    let mut frontend = Frontend::new();
    let mut output = Vec::new();
    for part in signal(SIGNAL_SAMPLES).chunks(chunk) {
        frontend.push(part, |frame| output.extend_from_slice(frame));
    }
    output
}

fn model_inputs() -> Vec<i8> {
    let mut inputs: Vec<i8> = features(160).into_iter().map(quantize).collect();
    let mut state = 0x9e37_79b9u32;
    inputs.extend((0..RANDOM_BYTES).map(|_| (xorshift(&mut state) >> 24) as u8 as i8));
    inputs.truncate(inputs.len() / 120 * 120);
    inputs
}

fn models_directory() -> PathBuf {
    PathBuf::from(std::env::var("WALLVIEW_WAKE_MODELS").expect("WALLVIEW_WAKE_MODELS must name the directory from tools/voice/fetch-wake-words.sh"))
}

#[test]
fn the_frontend_matches_the_reference_microfrontend() {
    let output = features(160);
    assert_eq!(output.len(), FEATURE_FRAMES * CHANNELS);
    assert_eq!(fnv(output.iter().flat_map(|value| value.to_le_bytes())), FEATURES_HASH);
    assert_eq!(features(37), output);
    assert_eq!(features(SIGNAL_SAMPLES), output);
}

#[test]
fn the_model_inputs_match_the_reference_script() {
    assert_eq!(fnv(model_inputs().into_iter().map(|value| value as u8)), INPUTS_HASH);
}

#[test]
#[ignore = "needs the wake word models, see docs/voice-assistant.md"]
fn the_models_match_the_tflite_reference_kernels() {
    let directory = models_directory();
    let inputs = model_inputs();
    for (name, sha256, expected) in MODELS {
        let data = std::fs::read(directory.join(format!("{name}.tflite"))).unwrap();
        let digest: String = Sha256::digest(&data).iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(digest, sha256, "{name}.tflite is not the pinned model");
        let mut model = Model::parse(&data).unwrap();
        let size = model.stride * model.features;
        assert_eq!(size, 120);
        let mut outputs = Vec::new();
        for chunk in inputs.chunks_exact(size) {
            model.input_mut().copy_from_slice(chunk);
            outputs.push(model.invoke());
        }
        assert_eq!(fnv(outputs.iter().copied()), expected, "{name}");
        model.reset();
        model.input_mut().copy_from_slice(&inputs[..size]);
        assert_eq!(model.invoke(), outputs[0], "{name} after a reset");
    }
}

#[test]
#[ignore = "needs the wake word models, see docs/voice-assistant.md"]
fn the_synthetic_signal_wakes_nothing() {
    let directory = models_directory();
    let words: Vec<WakeWord> = MODELS.iter().map(|(name, _, _)| WakeWord::open(&directory.join(format!("{name}.json"))).unwrap()).collect();
    let mut detector = Detector::new(words);
    let mut detections = Vec::new();
    for _ in 0..4 {
        detector.push(&signal(SIGNAL_SAMPLES), |detection| detections.push(detection));
    }
    assert!(detections.is_empty(), "{detections:?}");
}
