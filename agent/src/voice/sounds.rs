use std::f64::consts::PI;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, OnceLock};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use super::audio;
use super::custom::{self, Custom};

const RECIPES: &str = include_str!("sounds.json");
const RATE: f64 = 16000.0;
const SHORT_WINDOW: usize = 800;
const SHORT_STEP: usize = 80;
const PREVIEW_WAKE_GAP: f64 = 0.4;
const PREVIEW_THINKING: f64 = 2.0;
const PREVIEW_THINKING_FADE: f64 = 0.025;
const PREVIEW_GAP: f64 = 0.3;
const PREVIEW_FOLLOW_UP_GAP: f64 = 0.5;
const PREVIEW_CHIME: f64 = 1.0;
const PREVIEW_CHIME_FADE: f64 = 0.004;
const THINKING_START_FLOOR_DBFS: f64 = -60.0;
const THINKING_START_LEAD: f64 = 0.002;
const WATCH_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundSet {
    Wood,
    Glass,
    Air,
    Classic,
    Custom,
}

impl SoundSet {
    pub const ALL: [SoundSet; 5] = [SoundSet::Wood, SoundSet::Glass, SoundSet::Air, SoundSet::Classic, SoundSet::Custom];
    pub(super) const BUILT_IN: [SoundSet; 4] = [SoundSet::Wood, SoundSet::Glass, SoundSet::Air, SoundSet::Classic];
    pub const DEFAULT: SoundSet = SoundSet::Classic;

    pub fn listed(custom_valid: bool) -> Vec<SoundSet> {
        SoundSet::ALL.into_iter().filter(|set| *set != SoundSet::Custom || custom_valid).collect()
    }

    pub fn resolved(self, custom_valid: bool) -> SoundSet {
        if self == SoundSet::Custom && !custom_valid {
            SoundSet::Classic
        } else {
            self
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SoundSet::Wood => "Wood",
            SoundSet::Glass => "Glass",
            SoundSet::Air => "Air",
            SoundSet::Classic => "Classic",
            SoundSet::Custom => "Custom",
        }
    }

    pub fn from_label(label: &str) -> Option<SoundSet> {
        SoundSet::ALL.into_iter().find(|set| set.label() == label)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SoundSet::Wood => "wood",
            SoundSet::Glass => "glass",
            SoundSet::Air => "air",
            SoundSet::Classic => "classic",
            SoundSet::Custom => "custom",
        }
    }

    pub fn parse(key: &str) -> Option<SoundSet> {
        SoundSet::ALL.into_iter().find(|set| set.as_str() == key)
    }

    fn cell(self) -> Option<usize> {
        SoundSet::BUILT_IN.iter().position(|set| *set == self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Wake,
    FollowUp,
    Error,
    Chime,
    Tick,
}

#[derive(Clone)]
pub struct Thinking {
    pub start: Arc<[i16]>,
    pub looped: Arc<[i16]>,
    pub skip: usize,
}

pub struct Sounds {
    pub wake: Arc<[i16]>,
    pub follow_up: Arc<[i16]>,
    pub error: Arc<[i16]>,
    pub chime: Arc<[i16]>,
    pub tick: Arc<[i16]>,
    pub thinking: Option<Thinking>,
}

impl Sounds {
    pub fn samples(&self, sound: Sound) -> &Arc<[i16]> {
        match sound {
            Sound::Wake => &self.wake,
            Sound::FollowUp => &self.follow_up,
            Sound::Error => &self.error,
            Sound::Chime => &self.chime,
            Sound::Tick => &self.tick,
        }
    }
}

pub(super) struct Cache {
    cells: [OnceLock<Sounds>; 4],
}

impl Cache {
    pub(super) const fn new() -> Cache {
        Cache { cells: [OnceLock::new(), OnceLock::new(), OnceLock::new(), OnceLock::new()] }
    }

    pub(super) fn get(&self, set: SoundSet) -> Option<&Sounds> {
        self.cells[set.cell()?].get()
    }

    fn render(&self, set: SoundSet) -> &Sounds {
        match set.cell() {
            Some(cell) => self.cells[cell].get_or_init(|| render(set)),
            None => self.render(SoundSet::Classic),
        }
    }

    fn prepare(&self, set: SoundSet) {
        self.render(set);
        if set == SoundSet::Classic || set == SoundSet::Custom {
            self.render(SoundSet::Wood);
        }
    }

    pub(super) fn fallbacks(&self) -> (&Sounds, &Thinking) {
        let classic = self.render(SoundSet::Classic);
        let wood = self.render(SoundSet::Wood);
        (classic, wood.thinking.as_ref().expect("the embedded Wood set has a thinking loop"))
    }

    fn available(&self, set: SoundSet) -> &Sounds {
        self.get(set).unwrap_or_else(|| self.render(SoundSet::Classic))
    }

    fn thinking(&self, set: SoundSet) -> Option<&Thinking> {
        let source = if set == SoundSet::Classic || set == SoundSet::Custom { SoundSet::Wood } else { set };
        self.get(source)?.thinking.as_ref()
    }

    fn preview(&self, set: SoundSet) -> Option<Vec<i16>> {
        Some(preview_from(self.get(set)?, self.thinking(set)?))
    }
}

fn preview_from(sounds: &Sounds, thinking: &Thinking) -> Vec<i16> {
    let mut out: Vec<i16> = Vec::new();
    out.extend_from_slice(&sounds.wake);
    out.resize(out.len() + seconds(PREVIEW_WAKE_GAP), 0);
    let thinking_length = seconds(PREVIEW_THINKING);
    let mut played: Vec<i16> = thinking.start[thinking.skip..].to_vec();
    while played.len() < thinking_length {
        played.extend_from_slice(&thinking.looped);
    }
    played.truncate(thinking_length);
    fade_out(&mut played, seconds(PREVIEW_THINKING_FADE));
    out.extend_from_slice(&played);
    out.resize(out.len() + seconds(PREVIEW_GAP) * 2, 0);
    out.extend_from_slice(&sounds.follow_up);
    out.resize(out.len() + seconds(PREVIEW_FOLLOW_UP_GAP), 0);
    out.extend_from_slice(&sounds.error);
    out.resize(out.len() + seconds(PREVIEW_FOLLOW_UP_GAP), 0);
    let mut chime = sounds.chime[..seconds(PREVIEW_CHIME).min(sounds.chime.len())].to_vec();
    fade_out(&mut chime, seconds(PREVIEW_CHIME_FADE));
    out.extend_from_slice(&chime);
    out
}

static CACHE: Cache = Cache::new();
static CUSTOM: LazyLock<Custom> = LazyLock::new(|| Custom::new(PathBuf::from(custom::DIRECTORY)));

pub fn prepare(set: SoundSet) {
    prepare_in(&CACHE, &CUSTOM, set);
}

fn prepare_in(cache: &Cache, custom: &Custom, set: SoundSet) {
    if set == SoundSet::Custom {
        custom.reload(cache, true);
    } else {
        cache.prepare(set);
    }
}

pub fn custom_valid() -> bool {
    CUSTOM.valid()
}

pub fn follow_custom_directory(restored: SoundSet, wanted: impl Fn() -> bool, on_change: impl Fn()) {
    start_in(&CACHE, &CUSTOM, restored, &wanted, &on_change);
    CACHE.prepare(restored);
    loop {
        thread::sleep(WATCH_INTERVAL);
        if CUSTOM.changed() {
            CUSTOM.refresh(&CACHE, wanted(), &on_change);
        }
    }
}

pub(super) fn start_in(cache: &Cache, custom: &Custom, restored: SoundSet, wanted: &impl Fn() -> bool, on_change: &impl Fn()) {
    if restored == SoundSet::Custom {
        custom.refresh(cache, true, on_change);
    } else {
        if restored != SoundSet::Classic {
            cache.prepare(restored);
        }
        custom.refresh(cache, wanted(), on_change);
    }
}

pub fn pcm(set: SoundSet, sound: Sound) -> Vec<u8> {
    pcm_in(&CACHE, &CUSTOM, set, sound)
}

pub fn preview(set: SoundSet) -> Option<Vec<u8>> {
    preview_in(&CACHE, &CUSTOM, set)
}

pub fn thinking(set: SoundSet) -> Option<Thinking> {
    thinking_in(&CACHE, &CUSTOM, set)
}

pub(super) fn thinking_in(cache: &Cache, custom: &Custom, set: SoundSet) -> Option<Thinking> {
    if set == SoundSet::Custom {
        if let Some(sounds) = custom.current() {
            return sounds.thinking.clone();
        }
    }
    cache.thinking(set).cloned()
}

pub(super) fn pcm_in(cache: &Cache, custom: &Custom, set: SoundSet, sound: Sound) -> Vec<u8> {
    if set == SoundSet::Custom {
        if let Some(sounds) = custom.current() {
            return to_bytes(sounds.samples(sound));
        }
    }
    to_bytes(cache.available(set).samples(sound))
}

pub(super) fn preview_in(cache: &Cache, custom: &Custom, set: SoundSet) -> Option<Vec<u8>> {
    if set == SoundSet::Custom {
        let sounds = custom.current()?;
        let thinking = sounds.thinking.as_ref()?;
        return Some(to_bytes(&preview_from(&sounds, thinking)));
    }
    cache.preview(set).map(|samples| to_bytes(&samples))
}

static LEVEL_TARGETS: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(RECIPES).expect("the embedded sound recipes are valid JSON"));

pub(super) fn level_target(name: &str) -> f64 {
    LEVEL_TARGETS["sets"]["wood"][name]["level"][1].as_f64().expect("the recipes give the level of every sound")
}

fn seconds(value: f64) -> usize {
    (value * RATE).round() as usize
}

fn fade_out(samples: &mut [i16], length: usize) {
    let length = length.min(samples.len());
    let start = samples.len() - length;
    for (index, sample) in samples[start..].iter_mut().enumerate() {
        let gain = 0.5 + 0.5 * (PI * index as f64 / length as f64).cos();
        *sample = (*sample as f64 * gain).round() as i16;
    }
}

fn to_bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|sample| sample.to_le_bytes()).collect()
}

fn from_bytes(bytes: &[u8]) -> Arc<[i16]> {
    bytes.as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect()
}

fn render(set: SoundSet) -> Sounds {
    match set {
        SoundSet::Classic => {
            let cue = from_bytes(&audio::cue());
            Sounds {
                wake: cue.clone(),
                follow_up: cue,
                error: from_bytes(&audio::error_tone()),
                chime: from_bytes(&audio::chime()),
                tick: from_bytes(&audio::tick()),
                thinking: None,
            }
        }
        _ => recipe_sounds(set.as_str()),
    }
}

fn recipe_sounds(name: &str) -> Sounds {
    let recipes: Value = serde_json::from_str(RECIPES).expect("the embedded sound recipes are valid JSON");
    let fade = recipes["fade_s"].as_f64().expect("the recipes give the fade");
    let set = &recipes["sets"][name];
    let one_shot = |sound: &str| Arc::<[i16]>::from(Spec::read(&set[sound]).expect("the embedded recipe is valid").render_one_shot(fade));
    let (start, looped) = Spec::read(&set["thinking"]).expect("the embedded recipe is valid").render_loop();
    let skip = thinking_skip(&start);
    Sounds {
        wake: one_shot("wake"),
        follow_up: one_shot("follow_up"),
        error: one_shot("error"),
        chime: one_shot("chime"),
        tick: one_shot("tick"),
        thinking: Some(Thinking { start: start.into(), looped: looped.into(), skip }),
    }
}

pub(super) fn thinking_skip(start: &[i16]) -> usize {
    let floor = 10f64.powf(THINKING_START_FLOOR_DBFS / 20.0) * 32768.0;
    let first = start.iter().position(|sample| (*sample as f64).abs() > floor).unwrap_or(0);
    first.saturating_sub(seconds(THINKING_START_LEAD))
}

struct Tone {
    start: f64,
    frequency: f64,
    partials: Vec<[f64; 3]>,
    attack: f64,
    tau: f64,
    gain: f64,
}

struct Noise {
    start: f64,
    duration: f64,
    from_hz: f64,
    to_hz: f64,
    q: f64,
    sections: usize,
    attack: f64,
    release: f64,
    seed: u32,
    gain: f64,
}

enum Event {
    Tone(Tone),
    Noise(Noise),
}

struct Spec {
    length: f64,
    target: f64,
    events: Vec<Event>,
    start_events: Vec<Event>,
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64()
}

impl Event {
    fn read(value: &Value) -> Option<Event> {
        match value.get("kind")?.as_str()? {
            "tone" => Some(Event::Tone(Tone {
                start: number(value, "start")?,
                frequency: number(value, "frequency")?,
                partials: value
                    .get("partials")?
                    .as_array()?
                    .iter()
                    .map(|partial| Some([partial.get(0)?.as_f64()?, partial.get(1)?.as_f64()?, partial.get(2)?.as_f64()?]))
                    .collect::<Option<_>>()?,
                attack: number(value, "attack")?,
                tau: number(value, "tau")?,
                gain: number(value, "gain")?,
            })),
            "noise" => Some(Event::Noise(Noise {
                start: number(value, "start")?,
                duration: number(value, "duration")?,
                from_hz: number(value, "from_hz")?,
                to_hz: number(value, "to_hz")?,
                q: number(value, "q")?,
                sections: value.get("sections")?.as_u64()? as usize,
                attack: number(value, "attack")?,
                release: number(value, "release")?,
                seed: value.get("seed")?.as_u64()? as u32,
                gain: number(value, "gain")?,
            })),
            _ => None,
        }
    }
}

impl Spec {
    fn read(value: &Value) -> Option<Spec> {
        let level = value.get("level")?.as_array()?;
        if level.first()?.as_str()? != "short" {
            return None;
        }
        let events = |key: &str| -> Option<Vec<Event>> { value.get(key).map_or(Some(Vec::new()), |list| list.as_array()?.iter().map(Event::read).collect()) };
        Some(Spec {
            length: number(value, "length")?,
            target: level.get(1)?.as_f64()?,
            events: events("events")?,
            start_events: events("start_events")?,
        })
    }

    fn length(&self) -> usize {
        index(self.length)
    }

    fn render_one_shot(&self, fade_seconds: f64) -> Vec<i16> {
        let length = self.length();
        let mut dry = render_events(&self.events, length);
        let fade = ((fade_seconds * RATE) as usize).min(length);
        for (offset, sample) in dry[length - fade..].iter_mut().enumerate() {
            *sample *= 0.5 + 0.5 * (PI * offset as f64 / fade as f64).cos();
        }
        let gain = level_gain(&dry, self.target, false);
        dry.iter().map(|sample| quantize(sample * gain)).collect()
    }

    fn render_loop(&self) -> (Vec<i16>, Vec<i16>) {
        let length = self.length();
        let tails = render_events(&self.events, 2 * length);
        let looped: Vec<f64> = (0..length).map(|position| tails[position] + tails[length + position]).collect();
        let starting = render_events(&self.start_events, length);
        let first: Vec<f64> = (0..length).map(|position| tails[position] + starting[position]).collect();
        let gain = level_gain(&looped, self.target, true);
        (first.iter().map(|sample| quantize(sample * gain)).collect(), looped.iter().map(|sample| quantize(sample * gain)).collect())
    }
}

fn index(time: f64) -> usize {
    (time * RATE + 0.5).floor() as usize
}

pub(super) fn quantize(value: f64) -> i16 {
    (value + 0.5).floor().clamp(-32768.0, 32767.0) as i16
}

fn render_events(events: &[Event], total: usize) -> Vec<f64> {
    let mut mix = vec![0.0; total];
    for event in events {
        match event {
            Event::Tone(tone) => render_tone(tone, &mut mix),
            Event::Noise(noise) => render_noise(noise, &mut mix),
        }
    }
    mix
}

fn render_tone(tone: &Tone, mix: &mut [f64]) {
    let total = mix.len();
    let start = index(tone.start);
    let longest = tone.partials.iter().map(|partial| tone.tau * partial[2]).fold(f64::MIN, f64::max);
    let wanted = ((tone.attack + longest * 1e4f64.ln()) * RATE).ceil() as usize;
    let length = total.saturating_sub(start).min(wanted);
    for position in 0..length {
        let n = position as f64;
        let time = n / RATE;
        let ramp = if tone.attack > 0.0 && time < tone.attack { 0.5 - 0.5 * (PI * time / tone.attack).cos() } else { 1.0 };
        let mut signal = 0.0;
        for partial in &tone.partials {
            let frequency = tone.frequency * partial[0];
            signal += partial[1] * (2.0 * PI * frequency * n / RATE).sin() * (-time / (tone.tau * partial[2])).exp();
        }
        mix[start + position] += tone.gain * ramp * signal;
    }
}

fn render_noise(noise: &Noise, mix: &mut [f64]) {
    let total = mix.len();
    let start = index(noise.start);
    let length = total.saturating_sub(start).min((noise.duration * RATE + 0.5).floor() as usize);
    let mut state: u32 = 0x9E3779B9 ^ noise.seed.wrapping_mul(0x85EBCA6B);
    let mut history = vec![[0.0f64; 4]; noise.sections];
    let attack = index(noise.attack);
    let release = index(noise.release);
    for position in 0..length {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let white = state as f64 / 4294967296.0 * 2.0 - 1.0;
        let fraction = position as f64 / (length.saturating_sub(1)).max(1) as f64;
        let center = noise.from_hz * (noise.to_hz / noise.from_hz).powf(fraction);
        let w0 = 2.0 * PI * center / RATE;
        let alpha = w0.sin() / (2.0 * noise.q);
        let a0 = 1.0 + alpha;
        let cosine = w0.cos();
        let mut value = white;
        for section in history.iter_mut() {
            let [x1, x2, y1, y2] = *section;
            let output = (alpha * value - alpha * x2 + 2.0 * cosine * y1 - (1.0 - alpha) * y2) / a0;
            *section = [value, x1, output, y1];
            value = output;
        }
        let mut envelope = 1.0;
        if position < attack {
            envelope = 0.5 - 0.5 * (PI * position as f64 / attack as f64).cos();
        }
        let remaining = length - 1 - position;
        if remaining < release {
            envelope = f64::min(envelope, 0.5 - 0.5 * (PI * remaining as f64 / release as f64).cos());
        }
        mix[start + position] += noise.gain * envelope * value;
    }
}

pub(super) fn short_term(signal: &[f64], circular: bool) -> f64 {
    let mut padded = signal.to_vec();
    if circular {
        padded.extend_from_slice(&signal[..SHORT_WINDOW.min(signal.len())]);
    }
    if padded.len() < SHORT_WINDOW {
        padded.resize(SHORT_WINDOW, 0.0);
    }
    let mut squares = Vec::with_capacity(padded.len() + 1);
    let mut sum = 0.0;
    squares.push(sum);
    for sample in &padded {
        sum += sample * sample;
        squares.push(sum);
    }
    let last = padded.len() - SHORT_WINDOW;
    (0..=last).step_by(SHORT_STEP).map(|start| (squares[start + SHORT_WINDOW] - squares[start]) / SHORT_WINDOW as f64).fold(f64::MIN, f64::max).sqrt()
}

pub(super) fn level_gain(signal: &[f64], target: f64, circular: bool) -> f64 {
    10f64.powf(target / 20.0) * 32768.0 / short_term(signal, circular)
}

#[cfg(test)]
mod tests {
    use super::super::aec::fft::Fft;
    use super::*;

    const GENERATED: [SoundSet; 3] = [SoundSet::Wood, SoundSet::Glass, SoundSet::Air];
    const NAMES: [&str; 6] = ["wake", "follow_up", "thinking", "error", "chime", "tick"];
    const CLEAN_BAND_HZ: f64 = 1250.0;
    const CLEAN_BAND_LIMIT_DB: f64 = -33.0;
    const LEVEL_TOLERANCE_DB: f64 = 0.5;
    const LOOP_WRAP_LIMIT: i32 = 64;
    const CUE_LIMIT: f64 = 0.2;
    const NULL_TEST_LIMIT: i32 = 2;
    const FFT_SIZE: usize = 1 << 17;

    fn sounds(set: SoundSet) -> &'static Sounds {
        prepare(set);
        CACHE.get(set).unwrap()
    }

    fn thinking(set: SoundSet) -> &'static Thinking {
        prepare(set);
        CACHE.thinking(set).unwrap()
    }

    fn recipes() -> Value {
        serde_json::from_str(RECIPES).unwrap()
    }

    fn short_term_dbfs(samples: &[i16], circular: bool) -> f64 {
        let signal: Vec<f64> = samples.iter().map(|sample| *sample as f64).collect();
        20.0 * (short_term(&signal, circular) / 32768.0).log10()
    }

    fn low_band_db(samples: &[i16]) -> f64 {
        let count = samples.len();
        let windowed: Vec<f64> = samples.iter().enumerate().map(|(position, sample)| *sample as f64 * (0.5 - 0.5 * (2.0 * PI * position as f64 / count as f64).cos())).collect();
        let mut fft = Fft::<f64>::new(FFT_SIZE);
        let mut spectrum = vec![num_complex::Complex::new(0.0, 0.0); FFT_SIZE / 2 + 1];
        fft.forward(&windowed, &mut spectrum);
        let mut low = 0.0;
        let mut total = 0.0;
        for (bin, value) in spectrum.iter().enumerate() {
            let power = value.norm_sqr();
            total += power;
            if (bin as f64) * RATE / (FFT_SIZE as f64) < CLEAN_BAND_HZ {
                low += power;
            }
        }
        10.0 * (low.max(1e-20) / total).log10()
    }

    fn step(left: i16, right: i16) -> i32 {
        (left as i32 - right as i32).abs()
    }

    fn mono(bytes: &[u8]) -> Vec<i16> {
        from_bytes(bytes).to_vec()
    }

    fn legacy_reference(notes: &[(f64, usize)]) -> Vec<i16> {
        let mut samples = Vec::new();
        for &(frequency, milliseconds) in notes {
            let count = 16000 * milliseconds / 1000;
            let fade = 16000.0 / 200.0;
            for position in 0..count {
                let envelope = (position.min(count - position) as f64 / fade).min(1.0);
                let value = if frequency == 0.0 { 0.0 } else { (2.0 * PI * frequency * position as f64 / 16000.0).sin() * envelope * 0.25 * 32767.0 };
                samples.push(value as i16);
            }
        }
        samples
    }

    #[test]
    fn the_sets_have_labels_and_keys_in_the_order_of_the_select() {
        let labels: Vec<&str> = SoundSet::ALL.iter().map(|set| set.label()).collect();
        assert_eq!(labels, ["Wood", "Glass", "Air", "Classic", "Custom"]);
        for set in SoundSet::ALL {
            assert_eq!(SoundSet::from_label(set.label()), Some(set));
            assert_eq!(SoundSet::parse(set.as_str()), Some(set));
        }
        for set in SoundSet::BUILT_IN {
            assert_eq!(SoundSet::BUILT_IN[set.cell().unwrap()], set);
        }
        assert_eq!(SoundSet::Custom.cell(), None);
        assert_eq!(SoundSet::Custom.as_str(), "custom");
        assert_eq!(SoundSet::parse("custom"), Some(SoundSet::Custom));
        assert_eq!(SoundSet::parse("Wood"), None);
        assert_eq!(SoundSet::parse(""), None);
        assert_eq!(SoundSet::from_label("wood"), None);
        assert_eq!(SoundSet::DEFAULT, SoundSet::Classic);
    }

    #[test]
    fn every_recipe_sound_has_the_length_of_its_recipe() {
        let recipes = recipes();
        for set in GENERATED {
            let rendered = sounds(set);
            let lengths = [
                ("wake", rendered.wake.len()),
                ("follow_up", rendered.follow_up.len()),
                ("thinking", thinking(set).start.len()),
                ("thinking", thinking(set).looped.len()),
                ("error", rendered.error.len()),
                ("chime", rendered.chime.len()),
                ("tick", rendered.tick.len()),
            ];
            for (name, length) in lengths {
                let expected = recipes["sets"][set.as_str()][name]["length"].as_f64().unwrap() * RATE;
                assert!((length as f64 - expected).abs() <= 1.0, "{} {name}: {length} samples, recipe {expected}", set.label());
            }
        }
        assert!(NAMES.iter().all(|name| GENERATED.iter().all(|set| !recipes["sets"][set.as_str()][*name].is_null())));
    }

    #[test]
    fn the_short_term_level_matches_the_recipe() {
        let recipes = recipes();
        for set in GENERATED {
            let rendered = sounds(set);
            let cases: [(&str, &[i16], bool); 6] = [
                ("wake", &rendered.wake, false),
                ("follow_up", &rendered.follow_up, false),
                ("error", &rendered.error, false),
                ("chime", &rendered.chime, false),
                ("tick", &rendered.tick, false),
                ("thinking", &thinking(set).looped, true),
            ];
            for (name, samples, circular) in cases {
                let target = recipes["sets"][set.as_str()][name]["level"][1].as_f64().unwrap();
                let measured = short_term_dbfs(samples, circular);
                assert!((measured - target).abs() <= LEVEL_TOLERANCE_DB, "{} {name}: {measured:.2} dBFS, target {target}", set.label());
            }
        }
    }

    #[test]
    fn the_levels_of_the_sets_are_matched_by_sound() {
        for sound in [Sound::Wake, Sound::FollowUp, Sound::Error, Sound::Chime, Sound::Tick] {
            let levels: Vec<f64> = GENERATED.iter().map(|set| short_term_dbfs(sounds(*set).samples(sound), false)).collect();
            let spread = levels.iter().cloned().fold(f64::MIN, f64::max) - levels.iter().cloned().fold(f64::MAX, f64::min);
            assert!(spread <= 2.0 * LEVEL_TOLERANCE_DB, "{sound:?}: {levels:?}");
        }
    }

    #[test]
    fn the_energy_below_1250_hz_stays_33_db_under_the_total() {
        for set in GENERATED {
            let rendered = sounds(set);
            let cases = [
                ("wake", &rendered.wake),
                ("follow_up", &rendered.follow_up),
                ("error", &rendered.error),
                ("chime", &rendered.chime),
                ("tick", &rendered.tick),
                ("thinking start", &thinking(set).start),
                ("thinking loop", &thinking(set).looped),
            ];
            for (name, samples) in cases {
                let low = low_band_db(samples);
                assert!(low <= CLEAN_BAND_LIMIT_DB, "{} {name}: {low:.1} dB below 1250 Hz", set.label());
            }
        }
    }

    #[test]
    fn a_thinking_loop_wraps_without_a_step() {
        for set in GENERATED {
            let wrap = step(thinking(set).looped[0], *thinking(set).looped.last().unwrap());
            assert!(wrap < LOOP_WRAP_LIMIT, "{}: wrap step {wrap}", set.label());
            let inner = thinking(set).looped.windows(2).map(|pair| step(pair[0], pair[1])).max().unwrap();
            assert!(wrap * 10 < inner, "{}: wrap {wrap}, largest inner step {inner}", set.label());
        }
    }

    #[test]
    fn the_cues_are_shorter_than_0_2_seconds() {
        for set in SoundSet::BUILT_IN {
            let rendered = sounds(set);
            for cue in [&rendered.wake, &rendered.follow_up] {
                assert!(cue.len() as f64 / RATE < CUE_LIMIT, "{}: {} samples", set.label(), cue.len());
            }
        }
    }

    #[test]
    fn rendering_is_deterministic() {
        for set in GENERATED {
            let again = recipe_sounds(set.as_str());
            let rendered = sounds(set);
            for sound in [Sound::Wake, Sound::FollowUp, Sound::Error, Sound::Chime, Sound::Tick] {
                assert_eq!(&again.samples(sound)[..], &rendered.samples(sound)[..], "{} {sound:?}", set.label());
            }
            let again = again.thinking.unwrap();
            assert_eq!(&again.start[..], &thinking(set).start[..]);
            assert_eq!(&again.looped[..], &thinking(set).looped[..]);
            assert_eq!(again.skip, thinking(set).skip);
        }
    }

    #[test]
    fn a_thinking_start_skips_its_silent_lead_and_keeps_two_milliseconds() {
        for set in GENERATED {
            let floor = 10f64.powf(THINKING_START_FLOOR_DBFS / 20.0) * 32768.0;
            let first = thinking(set).start.iter().position(|sample| (*sample as f64).abs() > floor).unwrap();
            assert_eq!(thinking(set).skip + seconds(THINKING_START_LEAD), first, "{}", set.label());
            assert!(thinking(set).start[..thinking(set).skip].iter().all(|sample| (*sample as f64).abs() <= floor));
        }
    }

    #[test]
    fn classic_is_the_sounds_of_today_and_has_no_thinking_loop_of_its_own() {
        let classic = sounds(SoundSet::Classic);
        assert_eq!(pcm(SoundSet::Classic, Sound::Wake), audio::cue());
        assert_eq!(pcm(SoundSet::Classic, Sound::FollowUp), audio::cue());
        assert_eq!(pcm(SoundSet::Classic, Sound::Error), audio::error_tone());
        assert_eq!(pcm(SoundSet::Classic, Sound::Chime), audio::chime());
        assert_eq!(pcm(SoundSet::Classic, Sound::Tick), audio::tick());
        assert!(classic.thinking.is_none());
        assert!(std::ptr::eq(thinking(SoundSet::Classic), thinking(SoundSet::Wood)));
    }

    #[test]
    fn classic_matches_an_independent_rendering_of_todays_sounds_within_2_lsb() {
        let chime: Vec<i16> = legacy_reference(&[(880.0, 140), (660.0, 140), (0.0, 80), (880.0, 220), (0.0, 450)]).repeat(3);
        let cases = [
            (Sound::Wake, legacy_reference(&[(660.0, 70), (990.0, 90)])),
            (Sound::FollowUp, legacy_reference(&[(660.0, 70), (990.0, 90)])),
            (Sound::Error, legacy_reference(&[(440.0, 120), (330.0, 200)])),
            (Sound::Chime, chime),
            (Sound::Tick, legacy_reference(&[(1320.0, 25)])),
        ];
        let mut worst = 0;
        for (sound, reference) in cases {
            let actual = mono(&pcm(SoundSet::Classic, sound));
            assert_eq!(actual.len(), reference.len(), "{sound:?}");
            let difference = actual.iter().zip(&reference).map(|(left, right)| step(*left, *right)).max().unwrap();
            worst = worst.max(difference);
        }
        assert!(worst <= NULL_TEST_LIMIT, "worst difference {worst} LSB");
    }

    #[test]
    fn the_preview_has_every_sound_and_ends_inside_the_chime() {
        for set in SoundSet::BUILT_IN {
            let preview = mono(&preview(set).unwrap());
            let rendered = sounds(set);
            let expected = rendered.wake.len() + seconds(PREVIEW_WAKE_GAP) + seconds(PREVIEW_THINKING) + 2 * seconds(PREVIEW_GAP) + rendered.follow_up.len() + seconds(PREVIEW_FOLLOW_UP_GAP)
                + rendered.error.len() + seconds(PREVIEW_FOLLOW_UP_GAP) + seconds(PREVIEW_CHIME);
            assert_eq!(preview.len(), expected, "{}", set.label());
            assert_eq!(&preview[..rendered.wake.len()], &rendered.wake[..]);
            assert!(preview.last().unwrap().unsigned_abs() < 64, "{}", set.label());
            assert!(preview.len() as f64 / RATE < 8.0);
        }
    }

    #[test]
    fn the_preview_fades_the_thinking_and_the_chime_without_a_step() {
        let rendered = sounds(SoundSet::Wood);
        let preview = mono(&preview(SoundSet::Wood).unwrap());
        let thinking_end = rendered.wake.len() + seconds(PREVIEW_WAKE_GAP) + seconds(PREVIEW_THINKING);
        let tail = &preview[thinking_end - 8..thinking_end];
        assert!(tail.iter().all(|sample| sample.unsigned_abs() < 64), "{tail:?}");
        assert!(preview[thinking_end..thinking_end + 2 * seconds(PREVIEW_GAP)].iter().all(|sample| *sample == 0));
    }

    #[test]
    fn the_thinking_loop_of_a_set_without_its_own_is_the_wood_one() {
        let directory = std::env::temp_dir().join(format!("wallview-thinking-{}", std::process::id()));
        let cache = Cache::new();
        let custom = Custom::new(directory);
        assert!(thinking_in(&cache, &custom, SoundSet::Classic).is_none());
        cache.prepare(SoundSet::Classic);
        let wood = cache.thinking(SoundSet::Wood).unwrap().looped.clone();
        for set in [SoundSet::Classic, SoundSet::Custom, SoundSet::Wood] {
            assert_eq!(thinking_in(&cache, &custom, set).unwrap().looped, wood);
        }
        assert!(thinking_in(&cache, &custom, SoundSet::Glass).is_none());
    }

    #[test]
    fn nothing_but_prepare_renders_a_set() {
        let cache = Cache::new();
        assert!(cache.get(SoundSet::Glass).is_none());
        let fallback = to_bytes(cache.available(SoundSet::Glass).samples(Sound::Wake));
        assert_eq!(fallback, audio::cue());
        assert!(cache.get(SoundSet::Glass).is_none());
        assert!(cache.get(SoundSet::Wood).is_none());
        assert!(cache.preview(SoundSet::Glass).is_none());
        assert!(cache.preview(SoundSet::Classic).is_none());
        assert!(cache.thinking(SoundSet::Glass).is_none());
        cache.prepare(SoundSet::Glass);
        assert!(cache.get(SoundSet::Glass).is_some());
        assert!(cache.get(SoundSet::Wood).is_none());
        assert!(cache.preview(SoundSet::Glass).is_some());
        assert_ne!(to_bytes(cache.available(SoundSet::Glass).samples(Sound::Wake)), audio::cue());
    }

    #[test]
    fn the_classic_preview_waits_for_the_thinking_loop_of_wood() {
        let cache = Cache::new();
        cache.render(SoundSet::Classic);
        assert!(cache.preview(SoundSet::Classic).is_none());
        cache.prepare(SoundSet::Classic);
        let preview = cache.preview(SoundSet::Classic).unwrap();
        assert!(!preview.is_empty());
        let wood = cache.thinking(SoundSet::Wood).unwrap();
        assert!(std::ptr::eq(cache.thinking(SoundSet::Classic).unwrap(), wood));
    }

    #[test]
    #[ignore]
    fn write_wavs() {
        let directory = std::path::PathBuf::from(std::env::var("WALLVIEW_SOUNDS_OUT").expect("WALLVIEW_SOUNDS_OUT names the output directory"));
        let write = |name: &str, label: &str, samples: &[i16]| {
            let path = directory.join(name).join(format!("{label}.wav"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut data = Vec::new();
            data.extend_from_slice(b"RIFF");
            data.extend_from_slice(&(36 + 2 * samples.len() as u32).to_le_bytes());
            data.extend_from_slice(b"WAVEfmt ");
            data.extend_from_slice(&16u32.to_le_bytes());
            data.extend_from_slice(&1u16.to_le_bytes());
            data.extend_from_slice(&1u16.to_le_bytes());
            data.extend_from_slice(&16000u32.to_le_bytes());
            data.extend_from_slice(&32000u32.to_le_bytes());
            data.extend_from_slice(&2u16.to_le_bytes());
            data.extend_from_slice(&16u16.to_le_bytes());
            data.extend_from_slice(b"data");
            data.extend_from_slice(&(2 * samples.len() as u32).to_le_bytes());
            data.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
            std::fs::write(path, data).unwrap();
        };
        for set in GENERATED {
            let rendered = sounds(set);
            write(set.as_str(), "wake", &rendered.wake);
            write(set.as_str(), "follow-up", &rendered.follow_up);
            write(set.as_str(), "error", &rendered.error);
            write(set.as_str(), "chime", &rendered.chime);
            write(set.as_str(), "tick", &rendered.tick);
            write(set.as_str(), "thinking-start", &thinking(set).start);
            write(set.as_str(), "thinking-loop", &thinking(set).looped);
        }
        let classic = sounds(SoundSet::Classic);
        write("legacy", "wake", &classic.wake);
        write("legacy", "error", &classic.error);
        write("legacy", "chime", &classic.chime);
        write("legacy", "tick", &classic.tick);
    }
}
