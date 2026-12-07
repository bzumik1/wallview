#[path = "../../voice/wake/mod.rs"]
#[allow(dead_code)]
mod wake;

use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::{json, Value};

use wake::detector::{Detector, WakeWord};
use wake::frontend::SAMPLE_RATE;

const USAGE: &str = "usage: wake-replay --model NAME.json [--model NAME2.json ...] INPUT.raw
INPUT.raw: 16 kHz mono S16_LE (- for standard input); NAME.tflite lies next to NAME.json.
Prints the wake words and every detection as JSON.";

const CHUNK_SAMPLES: usize = 1600;

struct Options {
    manifests: Vec<PathBuf>,
    input: String,
}

fn parse(arguments: &[String]) -> Result<Options, String> {
    let mut manifests = Vec::new();
    let mut input = None;
    let mut iterator = arguments.iter();
    while let Some(argument) = iterator.next() {
        match argument.as_str() {
            "--model" => manifests.push(PathBuf::from(iterator.next().ok_or("--model needs a manifest")?)),
            value if input.is_none() && (value == "-" || !value.starts_with('-')) => input = Some(value.to_string()),
            other => return Err(format!("unexpected argument {other}")),
        }
    }
    if manifests.is_empty() {
        return Err("at least one --model is needed".into());
    }
    Ok(Options { manifests, input: input.ok_or("no input file")? })
}

fn replay(options: &Options) -> Result<Value, String> {
    let words = options
        .manifests
        .iter()
        .map(|path| WakeWord::open(path).map_err(|problem| format!("{}: {problem}", path.display())))
        .collect::<Result<Vec<_>, _>>()?;
    let mut detector = Detector::new(words);
    let summary: Vec<Value> = detector.words().iter().map(|word| json!({"id": word.id, "phrase": word.phrase, "cutoff": word.cutoff()})).collect();
    let mut reader: Box<dyn Read> = if options.input == "-" {
        Box::new(io::stdin().lock())
    } else {
        Box::new(File::open(&options.input).map_err(|problem| format!("{}: {problem}", options.input))?)
    };
    let mut bytes = vec![0u8; CHUNK_SAMPLES * 2];
    let mut carry = None;
    let mut samples = Vec::with_capacity(CHUNK_SAMPLES);
    let mut total = 0u64;
    let mut detections = Vec::new();
    loop {
        let read = reader.read(&mut bytes).map_err(|problem| format!("{}: {problem}", options.input))?;
        if read == 0 {
            break;
        }
        samples.clear();
        let mut data = &bytes[..read];
        if let Some(low) = carry.take() {
            samples.push(i16::from_le_bytes([low, data[0]]));
            data = &data[1..];
        }
        let pairs = data.chunks_exact(2);
        carry = pairs.remainder().first().copied();
        samples.extend(pairs.map(|pair| i16::from_le_bytes([pair[0], pair[1]])));
        total += samples.len() as u64;
        detector.push(&samples, |detection| detections.push(detection));
    }
    let rate = SAMPLE_RATE as f64;
    let found: Vec<Value> = detections
        .iter()
        .map(|detection| {
            json!({
                "id": detection.id,
                "phrase": detection.phrase,
                "seconds": (detection.end_sample as f64 / rate * 1000.0).round() / 1000.0,
                "probability": detection.probability,
                "peak": detection.peak,
                "cutoff": detection.cutoff,
            })
        })
        .collect();
    Ok(json!({"seconds": total as f64 / rate, "wake_words": summary, "detections": found}))
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse(&arguments) {
        Ok(options) => options,
        Err(problem) => {
            eprintln!("{problem}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match replay(&options).and_then(|value| serde_json::to_string_pretty(&value).map_err(|problem| problem.to_string())) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(problem) => {
            eprintln!("wake-replay: {problem}");
            ExitCode::FAILURE
        }
    }
}
