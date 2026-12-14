use std::env;
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;

const PIN_FILE: &str = "../buildroot/package/wallview-radio-firmware/wallview-radio-firmware.hash";
const EXTRA_PINS_ENV: &str = "WALLVIEW_RADIO_EXTRA_PINS";

type Pin = (String, Option<String>);

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn pinned_line(line: &str) -> Option<Pin> {
    let rest = line.strip_prefix("sha256 ")?.trim_start_matches(' ');
    let (sum, name) = rest.split_once(' ')?;
    let name = name.trim_start_matches(' ');
    let valid_name = name.ends_with(".gbl") && !name.contains(' ');
    (is_sha256(sum) && valid_name).then(|| (sum.to_string(), Some(name.to_string())))
}

fn package_pins() -> Result<Vec<Pin>, String> {
    let text = fs::read_to_string(PIN_FILE).map_err(|error| format!("cannot read {PIN_FILE}: {error}"))?;
    let pins: Vec<Pin> = text.split('\n').filter_map(pinned_line).collect();
    if pins.is_empty() {
        return Err(format!("{PIN_FILE} pins no .gbl image"));
    }
    Ok(pins)
}

fn extra_pin(entry: &str) -> Result<Pin, String> {
    let (sum, name) = match entry.split_once(':') {
        Some((sum, name)) => (sum, Some(name.to_string())),
        None => (entry, None),
    };
    let sum = sum.to_ascii_lowercase();
    let valid_name = name.as_deref().is_none_or(|name| name.ends_with(".gbl") && !name.contains('/'));
    if is_sha256(&sum) && valid_name {
        Ok((sum, name))
    } else {
        Err(format!("{EXTRA_PINS_ENV}: {entry:?} is not a sha256 or sha256:name.gbl"))
    }
}

fn extra_pins() -> Result<Vec<Pin>, String> {
    if env::var_os("CARGO_FEATURE_RADIO_TEST_PINS").is_none() {
        return Ok(Vec::new());
    }
    let text = env::var(EXTRA_PINS_ENV).unwrap_or_default();
    text.split(|character: char| character.is_whitespace() || character == ',')
        .filter(|entry| !entry.is_empty())
        .map(extra_pin)
        .collect()
}

fn constant(name: &str, pins: &[Pin]) -> String {
    let mut text = format!("pub const {name}: &[(&str, Option<&str>)] = &[\n");
    for (sum, file) in pins {
        let file = file.as_ref().map_or("None".to_string(), |file| format!("Some({file:?})"));
        writeln!(text, "    ({sum:?}, {file}),").unwrap();
    }
    text.push_str("];\n");
    text
}

fn generate_pins() -> Result<(), String> {
    println!("cargo:rerun-if-changed={PIN_FILE}");
    println!("cargo:rerun-if-env-changed={EXTRA_PINS_ENV}");
    let source = format!("{}{}", constant("PACKAGE_PINS", &package_pins()?), constant("EXTRA_PINS", &extra_pins()?));
    let target = PathBuf::from(env::var("OUT_DIR").map_err(|error| error.to_string())?).join("radio_pins.rs");
    fs::write(&target, source).map_err(|error| format!("cannot write {}: {error}", target.display()))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");
    generate_pins()?;
    let descriptors = protox::compile(["api.proto"], ["proto"])?;
    prost_build::Config::new().compile_fds(descriptors)?;
    Ok(())
}
