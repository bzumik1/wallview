use std::path::Path;

use tiny_skia::{Color, Pixmap, PixmapPaint, Transform};

use crate::clock::ClockStyle;
use crate::motion::Source;
use crate::paint::{rgb, Canvas, SIZE};
use crate::screens::{Kind, LocalTime, View};
use crate::stage::{Stage, BUFFERS};
use crate::strings::Language;
use crate::text::Fonts;
use crate::voice::{Chip, Look, Overlay, Pose};
use crate::voice_render::{self, BUFFER_BYTES};
use crate::voice_screen;

const START: u64 = 1_000_000;
const SEED: u64 = 7;
const FRAME: u64 = 16;
const BLOCK: u64 = 32;
const SPEECH_AHEAD: u64 = 200;
const SHEET_INTERVAL: u64 = 100;
const SHEET_COLUMNS: u64 = 8;
const TILE: u32 = SIZE / 2;
const FILLER_AFTER: u64 = 80;
const FILLER_LENGTH: u64 = 820;
const SYLLABLES: [u8; 16] = [40, 150, 210, 180, 90, 60, 170, 230, 200, 120, 30, 30, 140, 220, 160, 70];
const WORDS: &str = "Turn on the living room light";

#[derive(Clone, Copy)]
enum Event {
    Show(Pose, Option<Chip>, Option<&'static str>),
    Filler,
    Leave,
}

struct Scenario {
    name: &'static str,
    length: u64,
    over_clock: bool,
    events: Vec<(u64, Event)>,
    sound: Vec<(Source, u64, u64)>,
}

fn held(name: &'static str, pose: Pose, chip: Option<Chip>, length: u64) -> Scenario {
    Scenario {
        name,
        length: length + 800,
        over_clock: false,
        events: vec![(0, Event::Show(pose, chip, None)), (length, Event::Leave)],
        sound: Vec::new(),
    }
}

fn scenarios() -> Vec<Scenario> {
    use Event::{Filler, Leave, Show};
    let listening = Some(Chip::Listening);
    let conversation = |name, over_clock| Scenario {
        name,
        length: 11_400,
        over_clock,
        events: vec![
            (0, Show(Pose::Wake, listening, None)),
            (500, Show(Pose::Listening, listening, None)),
            (3_000, Show(Pose::Thinking, None, None)),
            (3_300, Show(Pose::Thinking, None, Some(WORDS))),
            (4_400, Filler),
            (6_300, Show(Pose::Thinking, None, None)),
            (7_000, Show(Pose::Speaking, None, None)),
            (10_600, Leave),
        ],
        sound: vec![(Source::Microphone, 900, 2_800), (Source::Speech, 7_000, 10_000)],
    };
    vec![
        conversation("conversation", false),
        conversation("conversation-over-clock", true),
        Scenario {
            name: "follow-up",
            length: 6_000,
            over_clock: false,
            events: vec![
                (0, Show(Pose::Speaking, None, None)),
                (2_000, Show(Pose::Wake, Some(Chip::ListeningAgain), None)),
                (2_500, Show(Pose::Listening, Some(Chip::ListeningAgain), None)),
                (5_200, Leave),
            ],
            sound: vec![(Source::Speech, 100, 1_800), (Source::Microphone, 3_200, 4_800)],
        },
        Scenario {
            name: "long-thinking",
            length: 17_000,
            over_clock: false,
            events: vec![
                (0, Show(Pose::Listening, listening, None)),
                (1_000, Show(Pose::Thinking, None, None)),
                (5_000, Show(Pose::Thinking, Some(Chip::Thinking), None)),
                (16_000, Show(Pose::Thinking, Some(Chip::ThinkingLong), None)),
                (16_200, Leave),
            ],
            sound: Vec::new(),
        },
        Scenario { sound: vec![(Source::Speech, 600, 4_000)], ..held("announcement", Pose::Announcement, Some(Chip::Announcement), 5_000) },
        Scenario {
            sound: vec![(Source::Speech, 600, 1_200), (Source::Speech, 1_700, 2_300), (Source::Speech, 2_800, 3_400)],
            ..held("timer", Pose::Timer, Some(Chip::Timer), 5_400)
        },
        Scenario {
            name: "no-speech",
            length: 6_300,
            over_clock: false,
            events: vec![
                (0, Show(Pose::Wake, listening, None)),
                (500, Show(Pose::Listening, listening, None)),
                (2_500, Show(Pose::Error, Some(Chip::NoSpeech), None)),
                (5_000, Leave),
            ],
            sound: Vec::new(),
        },
        Scenario {
            name: "not-understood",
            length: 5_800,
            over_clock: false,
            events: vec![
                (0, Show(Pose::Listening, listening, None)),
                (1_500, Show(Pose::Thinking, None, None)),
                (2_500, Show(Pose::Error, Some(Chip::NotUnderstood), None)),
                (5_000, Leave),
            ],
            sound: vec![(Source::Microphone, 300, 1_300)],
        },
        held("failed", Pose::Error, Some(Chip::Failed), 4_000),
        held("unreachable", Pose::Unreachable, Some(Chip::Unreachable), 4_000),
        held("microphone-off", Pose::MicrophoneOff, Some(Chip::MicrophoneOff), 4_000),
        held("voice-off", Pose::VoiceOff, Some(Chip::VoiceOff), 4_000),
        held("busy", Pose::Busy, Some(Chip::Busy), 4_000),
        Scenario {
            name: "reopened-while-leaving",
            length: 3_600,
            over_clock: false,
            events: vec![(0, Show(Pose::Speaking, None, None)), (1_200, Leave), (1_320, Show(Pose::Wake, listening, None)), (2_800, Leave)],
            sound: vec![(Source::Speech, 200, 1_100)],
        },
    ]
}

fn overlay(pose: Pose, chip: Option<Chip>, words: Option<&str>) -> Overlay {
    let look = Look { pose, chip, words: words.map(str::to_string) };
    Overlay { look: Some(look), badge: None, listening_run: chip.filter(|chip| chip.listens()).map(|_| 1) }
}

fn syllable(at: u64) -> u8 {
    SYLLABLES[(at / 96) as usize % SYLLABLES.len()]
}

struct Player<'a> {
    fonts: &'a Fonts,
    scenario: &'a Scenario,
    stage: Option<Stage>,
    under: Option<Vec<u8>>,
    buffers: [Vec<u8>; BUFFERS],
    next_event: usize,
    fed: u64,
    frames: usize,
}

impl<'a> Player<'a> {
    fn new(fonts: &'a Fonts, scenario: &'a Scenario, under: Option<Vec<u8>>) -> Player<'a> {
        Player {
            fonts,
            scenario,
            stage: None,
            under,
            buffers: std::array::from_fn(|_| vec![0; BUFFER_BYTES]),
            next_event: 0,
            fed: 0,
            frames: 0,
        }
    }

    fn feed(&mut self, elapsed: u64) {
        while self.fed <= elapsed + SPEECH_AHEAD {
            for (source, from, to) in &self.scenario.sound {
                let lead = if *source == Source::Speech { SPEECH_AHEAD } else { 0 };
                if self.fed >= *from && self.fed < *to && self.fed <= elapsed + lead {
                    if let Some(stage) = &mut self.stage {
                        stage.level(*source, syllable(self.fed), START + self.fed);
                    }
                }
            }
            self.fed += BLOCK;
        }
    }

    fn act(&mut self, elapsed: u64) {
        let now = START + elapsed;
        while let Some((_, event)) = self.scenario.events.get(self.next_event).filter(|(at, _)| *at <= elapsed) {
            self.next_event += 1;
            match *event {
                Event::Show(pose, chip, words) => {
                    let overlay = overlay(pose, chip, words);
                    let label = voice_screen::layer(self.fonts, &overlay, Language::ENGLISH.strings());
                    match &mut self.stage {
                        Some(stage) => stage.show(overlay, label, now),
                        None => self.stage = Stage::enter(overlay, label, self.under.clone(), SEED, now),
                    }
                }
                Event::Filler => {
                    let levels = (0..FILLER_LENGTH / BLOCK).map(|block| syllable(block * BLOCK)).collect();
                    if let Some(stage) = &mut self.stage {
                        stage.filler(now + FILLER_AFTER, now + FILLER_AFTER + FILLER_LENGTH, levels, now);
                    }
                }
                Event::Leave => {
                    if let Some(stage) = &mut self.stage {
                        stage.leave(self.under.clone(), now);
                    }
                }
            }
        }
    }

    fn step(&mut self, elapsed: u64) -> Option<usize> {
        self.act(elapsed);
        self.feed(elapsed);
        let stage = self.stage.as_mut()?;
        let index = self.frames % BUFFERS;
        self.frames += 1;
        stage.paint(index, &mut self.buffers[index], START + elapsed);
        Some(index)
    }
}

fn thread_time() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    let read = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    if read != 0 {
        return 0;
    }
    time.tv_sec as u64 * 1_000_000 + time.tv_nsec as u64 / 1_000
}

fn dashboard(fonts: &Fonts) -> Vec<u8> {
    let mut canvas = Canvas::new(fonts, Color::from_rgba8(58, 66, 82, 255));
    for row in 0..3 {
        for column in 0..2 {
            let (left, top) = (8.0 + column as f32 * 156.0, 8.0 + row as f32 * 104.0);
            canvas.rounded_rect(left, top, 148.0, 96.0, 12.0, rgb(0x94A3B8), None);
        }
    }
    let mut bytes = vec![0; BUFFER_BYTES];
    for (target, source) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(canvas.pixmap.data().as_chunks::<4>().0) {
        *target = [source[2], source[1], source[0], source[3]];
    }
    bytes
}

fn clock_picture(fonts: &Fonts) -> Vec<u8> {
    let time = Some(LocalTime { hour: 14, minute: 27, second: None, weekday: 0, day: 1, month: 11 });
    let facts = crate::sample();
    let view = View {
        kind: Kind::Clock { night: false, style: crate::clock::ClockStyle::Digits },
        facts: &facts,
        strings: Language::ENGLISH.strings(),
        time,
        overlay: &Overlay::NONE,
    };
    let pixmap = crate::draw(fonts, &view).0;
    let mut bytes = vec![0; BUFFER_BYTES];
    for (target, source) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(pixmap.data().as_chunks::<4>().0) {
        *target = [source[2], source[1], source[0], 255];
    }
    bytes
}

fn composed(buffer: &[u8], below: &[u8]) -> Pixmap {
    let mut bytes = buffer.to_vec();
    for (pixel, below) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(below.as_chunks::<4>().0) {
        let clear = 255 - u32::from(pixel[3]);
        for (channel, below) in pixel.iter_mut().zip(below) {
            *channel = (u32::from(*channel) + (u32::from(*below) * clear + 127) / 255).min(255) as u8;
        }
    }
    voice_render::pixmap(&bytes)
}

fn record(
    fonts: &Fonts,
    scenario: &Scenario,
    interval: u64,
    mut keep: impl FnMut(u64, &Pixmap) -> Result<(), String>,
) -> Result<(), String> {
    let below = if scenario.over_clock { clock_picture(fonts) } else { dashboard(fonts) };
    let mut player = Player::new(fonts, scenario, scenario.over_clock.then(|| below.clone()));
    let mut next = 0;
    for elapsed in (0..scenario.length).step_by(FRAME as usize) {
        let Some(index) = player.step(elapsed) else {
            continue;
        };
        if elapsed >= next {
            keep(next / interval, &composed(&player.buffers[index], &below))?;
            next += interval;
        }
    }
    Ok(())
}

fn sheet(fonts: &Fonts, scenario: &Scenario, path: &Path) -> Result<(), String> {
    let rows = scenario.length.div_ceil(SHEET_INTERVAL).div_ceil(SHEET_COLUMNS);
    let mut sheet = Pixmap::new(TILE * SHEET_COLUMNS as u32, TILE * rows as u32).ok_or("an empty sheet")?;
    sheet.fill(Color::WHITE);
    record(fonts, scenario, SHEET_INTERVAL, |number, frame| {
        let (left, top) = ((number % SHEET_COLUMNS) as f32 * TILE as f32, (number / SHEET_COLUMNS) as f32 * TILE as f32);
        let place = Transform::from_scale(0.5, 0.5).post_translate(left, top);
        sheet.draw_pixmap(
            0,
            0,
            frame.as_ref(),
            &PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..PixmapPaint::default() },
            place,
            None,
        );
        Ok(())
    })?;
    crate::save(&sheet, path)
}

pub fn frames(fonts: &Path, output: &Path, interval: Option<u64>) -> Result<(), String> {
    let fonts = Fonts::load(fonts).map_err(|error| format!("fonts: {error}"))?;
    let make = |directory: &Path| std::fs::create_dir_all(directory).map_err(|error| format!("{}: {error}", directory.display()));
    make(output)?;
    for scenario in scenarios() {
        match interval {
            None => sheet(&fonts, &scenario, &output.join(format!("{}.png", scenario.name)))?,
            Some(interval) => {
                let directory = output.join(scenario.name);
                make(&directory)?;
                record(&fonts, &scenario, interval.max(FRAME), |number, frame| {
                    crate::save(frame, &directory.join(format!("{number:05}.png")))
                })?;
            }
        }
    }
    Ok(())
}

fn percentile(sorted: &[u64], hundredths: usize) -> f64 {
    let index = (sorted.len() * hundredths).div_ceil(100).saturating_sub(1);
    sorted.get(index).map_or(0.0, |microseconds| *microseconds as f64 / 1000.0)
}

pub fn bench(fonts: &Path) -> Result<(), String> {
    let fonts = Fonts::load(fonts).map_err(|error| format!("fonts: {error}"))?;
    let clock = clock_picture(&fonts);
    voice_screen::background();
    println!("{:<26} {:>7} {:>8} {:>8} {:>8}", "scenario", "frames", "p50 ms", "p99 ms", "max ms");
    let mut all = Vec::new();
    for scenario in scenarios() {
        let mut player = Player::new(&fonts, &scenario, scenario.over_clock.then(|| clock.clone()));
        let mut times = Vec::new();
        for elapsed in (0..scenario.length).step_by(FRAME as usize) {
            let started = thread_time();
            if player.step(elapsed).is_some() {
                times.push(thread_time().saturating_sub(started));
            }
        }
        times.sort_unstable();
        report(scenario.name, &times);
        all.append(&mut times);
    }
    all.sort_unstable();
    report("every frame", &all);
    clock_bench(&fonts, ClockStyle::Analog, 1200);
    clock_bench(&fonts, ClockStyle::Beam, 750);
    clock_bench(&fonts, ClockStyle::Split, 0);
    clock_bench(&fonts, ClockStyle::Trace, 60);
    clock_bench(&fonts, ClockStyle::Ripple, 60);
    Ok(())
}

const MINUTE_FRAMES: usize = 20;

fn clock_bench(fonts: &Fonts, style: ClockStyle, frames: usize) {
    let name = style.key();
    let time = LocalTime { hour: 10, minute: 9, second: None, weekday: 1, day: 15, month: 11 };
    let facts = crate::sample();
    let view = View {
        kind: Kind::Clock { night: false, style },
        facts: &facts,
        strings: Language::ENGLISH.strings(),
        time: Some(time),
        overlay: &Overlay::NONE,
    };
    let mut minute_times = Vec::new();
    let mut base = None;
    for _ in 0..MINUTE_FRAMES {
        let started = thread_time();
        let pixmap = crate::draw(fonts, &view).0;
        minute_times.push(thread_time().saturating_sub(started));
        base = Some(pixmap);
    }
    minute_times.sort_unstable();
    report(&format!("{name} minute frame"), &minute_times);
    if !style.sweeps(false) {
        return;
    }
    let started = thread_time();
    let mut sweeper = style.start(base.expect("a rendered frame"), time, 0, 0.0);
    println!("{name} first sweep setup: {:.3} ms", thread_time().saturating_sub(started) as f64 / 1000.0);
    let mut buffers: [Vec<u8>; BUFFERS] = std::array::from_fn(|_| vec![0; BUFFER_BYTES]);
    for (index, buffer) in buffers.iter_mut().enumerate() {
        sweeper.paint(index, buffer, 0.0);
    }
    let mut times = Vec::with_capacity(frames);
    let mut painted = 0usize;
    let mut largest = 0;
    for frame in 1..frames {
        let second = frame as f32 * 60.0 / frames as f32;
        let index = frame % BUFFERS;
        let started = thread_time();
        let area = sweeper.paint(index, &mut buffers[index], second);
        times.push(thread_time().saturating_sub(started));
        let pixels = area.areas().map(|rect| rect.width() * rect.height()).sum::<usize>();
        largest = largest.max(pixels);
        painted += pixels;
    }
    times.sort_unstable();
    report(&format!("{name} sweep frame"), &times);
    println!("{name} sweep damage: {} px per frame on average, {largest} px peak", painted / times.len().max(1));
}

fn report(name: &str, times: &[u64]) {
    println!(
        "{:<26} {:>7} {:>8.3} {:>8.3} {:>8.3}",
        name,
        times.len(),
        percentile(times, 50),
        percentile(times, 99),
        percentile(times, 100)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scenario_runs_its_events_in_order_and_ends_after_it_left() {
        for scenario in scenarios() {
            assert!(scenario.events.windows(2).all(|pair| pair[0].0 <= pair[1].0), "{}", scenario.name);
            let left = scenario.events.last().filter(|(_, event)| matches!(event, Event::Leave)).map(|(at, _)| *at);
            assert!(left.is_some_and(|at| scenario.length >= at + 470), "{}", scenario.name);
        }
    }
}
