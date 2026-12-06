#[path = "../../media/tuning.rs"]
#[allow(dead_code)]
mod tuning;

mod media {
    pub(crate) use super::tuning::Biquad;
}

#[allow(dead_code)]
mod voice;

mod replay;

#[macro_export]
macro_rules! log_warning {
    ($($argument:tt)*) => { eprintln!("warning: {}", format!($($argument)*)) };
}

#[macro_export]
macro_rules! log_notice {
    ($($argument:tt)*) => { eprintln!("notice: {}", format!($($argument)*)) };
}

#[macro_export]
macro_rules! log_info {
    ($($argument:tt)*) => { eprintln!("info: {}", format!($($argument)*)) };
}

use std::fs;
use std::process::ExitCode;

use serde_json::{json, Value};

use replay::{Input, Stream, BANDS_HZ, MICROPHONE_PERIOD, REFERENCE_PERIOD};
use voice::aec::Preset;
use voice::microphone::SAMPLE_RATE;

const USAGE: &str = "usage: aec-replay --microphone PDM.raw --reference PRO.raw START_S [--reference PRO_B.raw START_S] \
[--preset balanced|near|strong] [--microphone-period FRAMES] [--reference-period FRAMES] --output OUT.wav --json OUT.json
PDM.raw: arecord -t raw -f S32_LE -r 16000 -c 4; PRO.raw: arecord -t raw -f S16_LE -r 48000 -c 2;
START_S: the reference stream's start relative to the microphone stream's start, in seconds.";

struct Options {
    microphone: String,
    references: Vec<(String, f64)>,
    preset: Preset,
    microphone_period: usize,
    reference_period: usize,
    output: String,
    json: String,
}

fn parse(arguments: &[String]) -> Result<Options, String> {
    let mut microphone = None;
    let mut references = Vec::new();
    let mut preset = Preset::Balanced;
    let mut microphone_period = MICROPHONE_PERIOD;
    let mut reference_period = REFERENCE_PERIOD;
    let mut output = None;
    let mut json = None;
    let mut index = 0;
    let value = |index: usize| arguments.get(index).cloned().ok_or_else(|| format!("{} needs a value", arguments[index - 1]));
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--microphone" => microphone = Some(value(index + 1)?),
            "--reference" => {
                let start = value(index + 2)?.parse::<f64>().map_err(|error| format!("--reference start: {error}"))?;
                references.push((value(index + 1)?, start));
                index += 1;
            }
            "--preset" => {
                preset = match value(index + 1)?.as_str() {
                    "balanced" => Preset::Balanced,
                    "near" => Preset::Near,
                    "strong" => Preset::Strong,
                    other => return Err(format!("unknown preset {other}")),
                }
            }
            "--microphone-period" => microphone_period = value(index + 1)?.parse().map_err(|error| format!("--microphone-period: {error}"))?,
            "--reference-period" => reference_period = value(index + 1)?.parse().map_err(|error| format!("--reference-period: {error}"))?,
            "--output" => output = Some(value(index + 1)?),
            "--json" => json = Some(value(index + 1)?),
            other => return Err(format!("unknown argument {other}")),
        }
        index += 2;
    }
    if microphone_period == 0 || reference_period == 0 {
        return Err("periods must be positive".into());
    }
    match (microphone, output, json) {
        (Some(microphone), Some(output), Some(json)) if !references.is_empty() => {
            Ok(Options { microphone, references, preset, microphone_period, reference_period, output, json })
        }
        _ => Err("--microphone, --reference, --output and --json are required".into()),
    }
}

fn write_wav(path: &str, samples: &[i16]) -> std::io::Result<()> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    fs::write(path, bytes)
}

fn round(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn rounded(values: &[f64]) -> Value {
    json!(values.iter().map(|&value| (value * 100.0).round() / 100.0).collect::<Vec<_>>())
}

fn report(options: &Options) -> Result<Value, String> {
    let read = |path: &str| fs::read(path).map_err(|error| format!("{path}: {error}"));
    let input = Input {
        microphone: read(&options.microphone)?,
        references: options.references.iter().map(|(path, start_s)| Ok(Stream { data: read(path)?, start_s: *start_s })).collect::<Result<_, String>>()?,
        microphone_period: options.microphone_period,
        reference_period: options.reference_period,
    };
    let result = replay::run(&input, options.preset);
    write_wav(&options.output, &result.output).map_err(|error| format!("{}: {error}", options.output))?;
    let conditioned = replay::condition(&input.references);
    let segments: Vec<Value> = replay::segments(&result, &conditioned)
        .iter()
        .map(|segment| {
            json!({
                "start_s": round(segment.start_s),
                "reference_dbfs": (segment.reference_dbfs * 100.0).round() / 100.0,
                "microphone_db": rounded(&segment.microphone_db),
                "output_db": rounded(&segment.output_db),
                "linear_db": segment.linear_db.as_deref().map(rounded),
            })
        })
        .collect();
    let block_us = if result.blocks > 0 { result.processing.as_secs_f64() * 1e6 / result.blocks as f64 } else { 0.0 };
    Ok(json!({
        "preset": format!("{:?}", options.preset).to_lowercase(),
        "microphone_period": options.microphone_period,
        "reference_period": options.reference_period,
        "references": input.references.iter().map(|stream| json!({"start_s": stream.start_s, "bytes": stream.data.len()})).collect::<Vec<_>>(),
        "microphone_s": round(result.microphone.len() as f64 / SAMPLE_RATE as f64),
        "first_sample_s": replay::microphone_time(0),
        "output_offset_samples": voice::aec::BLOCK,
        "reference_onset_s": replay::reference_onset(&conditioned).map(round),
        "lag_changes": result.changes.iter().map(|change| json!({"time_s": round(change.time_s), "lag": change.lag, "delay": change.delay})).collect::<Vec<_>>(),
        "resyncs_s": result.resyncs.iter().map(|&time| round(time)).collect::<Vec<_>>(),
        "blocks": result.blocks,
        "block_us_mean": round(block_us),
        "block_us_max": round(result.slowest_block.as_secs_f64() * 1e6),
        "bands_hz": BANDS_HZ.iter().map(|&(low, high)| json!([low, high])).collect::<Vec<_>>(),
        "segment_s": replay::SEGMENT_SAMPLES as f64 / SAMPLE_RATE as f64,
        "segments": segments,
    }))
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse(&arguments) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let result = report(&options).and_then(|value| {
        let text = serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
        fs::write(&options.json, text + "\n").map_err(|error| format!("{}: {error}", options.json))
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("aec-replay: {error}");
            ExitCode::FAILURE
        }
    }
}
