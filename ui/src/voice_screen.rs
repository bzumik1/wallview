use std::sync::OnceLock;

use tiny_skia::{Color, Pixmap};

use crate::clock::ClockStyle;
use crate::motion::Motion;
use crate::paint::{rgb, rgba, Background, Canvas, Frame, Glow, Icon};
use crate::screens::{Kind, LocalTime};
use crate::screens::{View, ACCENT, ALERT, BACKGROUND, ELEVATED, SURFACE, TEXT, TEXT_2, WARNING, WIDTH};
use crate::strings::Strings;
use crate::text::{plain, spans, Align, Fonts, Style, Weight};
use crate::voice::{Badge, Chip, Look, Overlay, Pose};
use crate::voice_render::{self, Area, Label, BUFFER_BYTES};

const NIGHT_CONTROL: u32 = 0x0B1220;
const NIGHT_BADGE_ICON: [u8; 3] = [20, 127, 143];

const CHIP_TOP: f32 = 236.0;
const CHIP_HEIGHT: f32 = 40.0;
const CHIP_HEIGHT_TWO_LINES: f32 = 50.0;
const CHIP_RADIUS: f32 = 20.0;
const CHIP_PADDING_LEFT: f32 = 13.333;
const CHIP_PADDING_RIGHT: f32 = 17.333;
const CHIP_GAP: f32 = 8.0;
const CHIP_ICON: f32 = 20.0;
const CHIP_MAX_WIDTH: f32 = 301.0;
const CHIP_TEXT: (f32, f32) = (16.0, 18.7);
const CARD_ALPHA: f32 = 0.66;
const CARD_LINE: [u8; 4] = [148, 163, 184, 56];

const WORDS_WIDTH: f32 = 280.0;
const WORDS_TOP_ONE_LINE: f32 = 245.0;
const WORDS_TOP_TWO_LINES: f32 = 236.0;
const WORDS_STYLE: (f32, f32) = (16.0, 22.0);
const WORDS_LINES: usize = 2;
const ELLIPSIS: &str = "\u{2026}";

const BADGE_CENTRE: (f32, f32) = (300.0, 20.0);
const BADGE_RADIUS: f32 = 12.0;
const BADGE_ICON: f32 = 14.0;
const BADGE_ALPHA: f32 = 0.7;

const MICROPHONE: Icon = Icon(&["M9 5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0z", "M5 11a7 7 0 0 0 14 0M12 18v4"]);
const MICROPHONE_OFF: Icon = Icon(&[
    "M2 2l20 20",
    "M9 4.5A3 3 0 0 1 15 5v5",
    "M15 13.5V14a3 3 0 0 1-5.1 2.1",
    "M5 11a7 7 0 0 0 11.4 5.4",
    "M19 11a7 7 0 0 1-.6 2.8",
    "M12 18v4",
]);
const SPEAKER: Icon = Icon(&["M11 5L6 9H3v6h3l5 4z", "M15.5 8.5a5 5 0 0 1 0 7", "M18.5 5.5a9 9 0 0 1 0 13"]);
const BELL: Icon = Icon(&["M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3c0 0 3-2 3-9", "M10.3 21a1.94 1.94 0 0 0 3.4 0"]);
const CLOUD_OFF: Icon = Icon(&["M2 2l20 20", "M7 7.5A5 5 0 0 0 7 18h10", "M20.5 16A4 4 0 0 0 17 10h-1.3A7 7 0 0 0 10.2 5.2"]);
const DOTS: Icon = Icon(&["dot 5 12 2.6", "dot 12 12 2.6", "dot 19 12 2.6"]);
const CLOCK: Icon = Icon(&["circle 12 12 9", "M12 7v5l3 2"]);
const POWER: Icon = Icon(&["M12 2v10", "M18.4 6.6a9 9 0 1 1-12.8 0"]);

pub fn background() -> &'static Pixmap {
    static PICTURE: OnceLock<Pixmap> = OnceLock::new();
    PICTURE.get_or_init(|| {
        let quiet = |glow: &Glow| Glow { alpha: 0.0, ..*glow };
        Background { base: BACKGROUND.base, glows: BACKGROUND.glows.each_ref().map(quiet) }.render()
    })
}

pub fn draw(canvas: &mut Canvas, view: &View) {
    let overlay = view.overlay;
    let figure = overlay.look.as_ref().map(|look| Motion::still(look.pose));
    let label = layer(canvas.fonts, overlay, view.strings);
    let mut bytes = vec![0; BUFFER_BYTES];
    match &figure {
        Some(figure) => {
            voice_render::paint(figure, label.as_ref().map(|label| (label, 1.0)), None, Area::WHOLE, &mut bytes);
            if let Some(badge) = overlay.badge.and_then(|_| badge_layer(canvas.fonts)) {
                voice_render::stamp(&badge, 1.0, Area::WHOLE, &mut bytes);
            }
            canvas.cover(&voice_render::pixmap(&bytes));
        }
        None => {
            canvas.cover(background());
            if overlay.badge.is_some() {
                badge(canvas, false);
            }
        }
    }
}

pub fn layer(fonts: &Fonts, overlay: &Overlay, strings: &'static Strings) -> Option<Label> {
    let mut canvas = Canvas::new(fonts, Color::TRANSPARENT);
    if let Some(look) = &overlay.look {
        label(&mut canvas, look, strings);
    }
    Label::cut(&canvas.pixmap)
}

pub fn badge_layer(fonts: &Fonts) -> Option<Label> {
    let mut canvas = Canvas::new(fonts, Color::TRANSPARENT);
    badge(&mut canvas, false);
    Label::cut(&canvas.pixmap)
}

pub fn badge_over_clock(canvas: &mut Canvas, overlay: &Overlay, night: bool) {
    if overlay.badge.is_some() {
        badge(canvas, night);
    }
}

fn label(canvas: &mut Canvas, look: &Look, strings: &'static Strings) {
    if let Some(chip) = look.chip {
        draw_chip(canvas, chip, strings);
    } else if let Some(words) = &look.words {
        draw_words(canvas, words, strings);
    }
}

fn chip_content(chip: Chip, strings: &'static Strings) -> (&'static Icon, u32, &'static str) {
    match chip {
        Chip::Listening => (&MICROPHONE, ACCENT, strings.voice_listening),
        Chip::ListeningAgain => (&MICROPHONE, ACCENT, strings.voice_listening_again),
        Chip::Thinking => (&DOTS, TEXT_2, strings.voice_thinking),
        Chip::ThinkingLong => (&DOTS, TEXT_2, strings.voice_thinking_long),
        Chip::Announcement => (&SPEAKER, TEXT_2, strings.voice_announcement),
        Chip::Timer => (&BELL, TEXT_2, strings.voice_timer),
        Chip::NoSpeech => (&ALERT, WARNING, strings.voice_no_speech),
        Chip::NotUnderstood => (&ALERT, WARNING, strings.voice_not_understood),
        Chip::Failed => (&ALERT, WARNING, strings.voice_failed),
        Chip::Unreachable => (&CLOUD_OFF, TEXT_2, strings.voice_unreachable),
        Chip::MicrophoneOff => (&MICROPHONE_OFF, TEXT_2, strings.voice_microphone_off),
        Chip::MicrophoneFailed => (&MICROPHONE_OFF, TEXT_2, strings.voice_microphone_failed),
        Chip::VoiceOff => (&POWER, TEXT_2, strings.voice_off),
        Chip::Busy => (&CLOCK, TEXT_2, strings.voice_busy),
    }
}

fn draw_chip(canvas: &mut Canvas, chip: Chip, strings: &'static Strings) {
    let (icon, icon_color, text) = chip_content(chip, strings);
    let lines: Vec<&str> = text.split('\n').collect();
    let style = Style::new(Weight::Medium, CHIP_TEXT.0, CHIP_TEXT.1).align(Align::Centre);
    let widest = lines.iter().map(|line| canvas.measure(&plain(line), &style)).fold(0.0, f32::max);
    let room = CHIP_MAX_WIDTH - CHIP_PADDING_LEFT - CHIP_ICON - CHIP_GAP - CHIP_PADDING_RIGHT;
    let text_width = widest.ceil().min(room);
    let width = CHIP_PADDING_LEFT + CHIP_ICON + CHIP_GAP + text_width + CHIP_PADDING_RIGHT;
    let height = if lines.len() > 1 { CHIP_HEIGHT_TWO_LINES } else { CHIP_HEIGHT };
    let left = (WIDTH - width) / 2.0;
    let card = rgba(ELEVATED, CARD_ALPHA);
    let line = Color::from_rgba8(CARD_LINE[0], CARD_LINE[1], CARD_LINE[2], CARD_LINE[3]);
    canvas.rounded_rect(left, CHIP_TOP, width, height, CHIP_RADIUS, card, Some(line));
    let icon_left = left + CHIP_PADDING_LEFT;
    canvas.icon(icon, icon_left, CHIP_TOP + (height - CHIP_ICON) / 2.0, CHIP_ICON, rgb(icon_color), 2.0);
    let text_left = icon_left + CHIP_ICON + CHIP_GAP;
    let top = CHIP_TOP + (height - lines.len() as f32 * CHIP_TEXT.1) / 2.0;
    for (index, line) in lines.iter().enumerate() {
        let frame = Frame::new(text_left, top + index as f32 * CHIP_TEXT.1, text_width, 1);
        canvas.text(&plain(line), style, frame, (rgb(TEXT), rgb(TEXT)));
    }
}

fn words_style() -> Style {
    Style::new(Weight::Regular, WORDS_STYLE.0, WORDS_STYLE.1).align(Align::Centre)
}

fn fits(fonts: &Fonts, template: &str, text: &str) -> bool {
    let layout = fonts.layout(&spans(template, &[("words", text)]), &words_style(), WORDS_WIDTH, WORDS_LINES);
    !layout.clipped
}

pub fn fitted_words(fonts: &Fonts, template: &str, text: &str) -> String {
    cut_to_fit(text, |candidate| fits(fonts, template, candidate))
}

fn cut_to_fit(text: &str, fits: impl Fn(&str) -> bool) -> String {
    let text = text.trim();
    if fits(text) {
        return text.to_string();
    }
    let rest = text.strip_prefix(ELLIPSIS).unwrap_or(text).trim_start();
    let candidate = |start: usize| format!("{ELLIPSIS}{}", rest[start..].trim_start());
    let word_starts: Vec<usize> = rest
        .char_indices()
        .filter(|(_, character)| character.is_whitespace())
        .map(|(index, character)| index + character.len_utf8())
        .collect();
    let character_starts: Vec<usize> = rest.char_indices().map(|(index, _)| index).collect();
    for starts in [word_starts, character_starts] {
        let first = starts.partition_point(|start| !fits(&candidate(*start)));
        if let Some(start) = starts.get(first) {
            return candidate(*start);
        }
    }
    ELLIPSIS.to_string()
}

fn draw_words(canvas: &mut Canvas, words: &str, strings: &'static Strings) {
    let shown = fitted_words(canvas.fonts, strings.voice_words, words);
    let content = spans(strings.voice_words, &[("words", &shown)]);
    let style = words_style();
    let lines = canvas.fonts.layout(&content, &style, WORDS_WIDTH, WORDS_LINES).lines.len();
    let top = if lines > 1 { WORDS_TOP_TWO_LINES } else { WORDS_TOP_ONE_LINE };
    let frame = Frame::new((WIDTH - WORDS_WIDTH) / 2.0, top, WORDS_WIDTH, WORDS_LINES);
    canvas.text(&content, style, frame, (rgb(TEXT_2), rgb(TEXT_2)));
}

fn badge(canvas: &mut Canvas, night: bool) {
    let (fill, icon) = if night {
        (rgb(NIGHT_CONTROL), Color::from_rgba8(NIGHT_BADGE_ICON[0], NIGHT_BADGE_ICON[1], NIGHT_BADGE_ICON[2], 255))
    } else {
        (rgba(SURFACE, BADGE_ALPHA), rgb(ACCENT))
    };
    canvas.circle(BADGE_CENTRE.0, BADGE_CENTRE.1, BADGE_RADIUS, Some(fill), None);
    canvas.icon(&MICROPHONE, BADGE_CENTRE.0 - BADGE_ICON / 2.0, BADGE_CENTRE.1 - BADGE_ICON / 2.0, BADGE_ICON, icon, 2.0);
}

const WORDS_ENGLISH: (&str, &str) = (
    "Turn on the living room light",
    "Please turn on the living room light, set it to warm white at forty percent and then remind me to call my sister tomorrow morning",
);
const WORDS_CZECH: (&str, &str) = (
    "Rozsviť světlo v obýváku",
    "Prosím rozsviť světlo v obýváku, nastav ho na teplou bílou na čtyřicet procent a pak mi zítra ráno připomeň, že mám zavolat sestře",
);

fn pose_look(pose: Pose, chip: Option<Chip>, words: Option<&str>) -> Overlay {
    Overlay { look: Some(Look { pose, chip, words: words.map(str::to_string) }), badge: None, listening_run: None }
}

pub fn fixtures(code: &str) -> Vec<(&'static str, Kind, Overlay, Option<LocalTime>)> {
    let (short, long) = if code == "cs" { WORDS_CZECH } else { WORDS_ENGLISH };
    let (weekday, month) = if code == "cs" { (3, 10) } else { (2, 8) };
    let longest_date = |hour, minute| Some(LocalTime { hour, minute, second: None, weekday, day: 30, month });
    let analog_date = |hour, minute| Some(LocalTime { hour, minute, second: Some(36), weekday, day: 30, month });
    let badge = Some(Badge { id: None });
    let speaking = || pose_look(Pose::Speaking, None, None);
    let listening_run = |overlay: Overlay| Overlay { listening_run: Some(1), ..overlay };
    let rows = vec![
        ("voice-wake", listening_run(pose_look(Pose::Wake, Some(Chip::Listening), None))),
        ("voice-listening", listening_run(pose_look(Pose::Listening, Some(Chip::Listening), None))),
        ("voice-listening-again", listening_run(pose_look(Pose::Listening, Some(Chip::ListeningAgain), None))),
        ("voice-thinking", pose_look(Pose::Thinking, None, None)),
        ("voice-thinking-chip", pose_look(Pose::Thinking, Some(Chip::Thinking), None)),
        ("voice-thinking-long-chip", pose_look(Pose::Thinking, Some(Chip::ThinkingLong), None)),
        ("voice-thinking-words", pose_look(Pose::Thinking, None, Some(short))),
        ("voice-thinking-words-long", pose_look(Pose::Thinking, None, Some(long))),
        ("voice-speaking", speaking()),
        ("voice-speaking-words", pose_look(Pose::Speaking, None, Some(short))),
        ("voice-announcement", pose_look(Pose::Announcement, Some(Chip::Announcement), None)),
        ("voice-timer", pose_look(Pose::Timer, Some(Chip::Timer), None)),
        ("voice-no-speech", pose_look(Pose::Error, Some(Chip::NoSpeech), None)),
        ("voice-not-understood", pose_look(Pose::Error, Some(Chip::NotUnderstood), None)),
        ("voice-failed", pose_look(Pose::Error, Some(Chip::Failed), None)),
        ("voice-unreachable", pose_look(Pose::Unreachable, Some(Chip::Unreachable), None)),
        ("voice-microphone-off", pose_look(Pose::MicrophoneOff, Some(Chip::MicrophoneOff), None)),
        ("voice-microphone-failed", pose_look(Pose::MicrophoneOff, Some(Chip::MicrophoneFailed), None)),
        ("voice-off", pose_look(Pose::VoiceOff, Some(Chip::VoiceOff), None)),
        ("voice-busy", pose_look(Pose::Busy, Some(Chip::Busy), None)),
        ("voice-speaking-badge", Overlay { badge, ..speaking() }),
    ];
    let voice = rows.into_iter().map(|(name, overlay)| (name, Kind::Voice, overlay, None));
    let clock = Overlay { look: None, badge, listening_run: None };
    let over_clock = [
        ("screensaver-badge", Kind::Clock { night: false, style: ClockStyle::Digits }, clock.clone(), longest_date(10, 16)),
        ("screensaver-badge-night", Kind::Clock { night: true, style: ClockStyle::Digits }, clock.clone(), longest_date(0, 8)),
        ("screensaver-analog-badge", Kind::Clock { night: false, style: ClockStyle::Analog }, clock.clone(), analog_date(10, 16)),
        ("screensaver-analog-badge-night", Kind::Clock { night: true, style: ClockStyle::Analog }, clock, analog_date(0, 8)),
    ];
    voice.chain(over_clock).collect()
}

#[cfg(target_os = "linux")]
pub fn prepare() {
    background();
    voice_render::prepare();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::SIZE;

    fn lit(pixmap: &Pixmap, x: u32, y: u32) -> [u8; 3] {
        let pixel = pixmap.pixel(x, y).expect("inside the pixmap");
        [pixel.red(), pixel.green(), pixel.blue()]
    }

    #[test]
    fn the_background_has_no_glow() {
        let picture = background();
        assert_eq!((picture.width(), picture.height()), (SIZE, SIZE));
        let corner = lit(picture, 0, SIZE - 1);
        let middle = lit(picture, SIZE / 2, SIZE / 2);
        assert!(corner[2] < 60 && middle[2] < 60, "{corner:?} {middle:?}");
    }

    #[test]
    fn words_are_cut_at_whitespace_of_any_width() {
        for space in [' ', '\u{a0}', '\u{2009}', '\u{202f}', '\u{3000}'] {
            let text = ["žluťoučký", "kůň", "úpěl", "ďábelské", "ódy"].join(&space.to_string());
            let cut = cut_to_fit(&text, |candidate| candidate.chars().count() <= 14);
            assert_eq!(cut, format!("{ELLIPSIS}ďábelské{space}ódy"), "{space:?}");
        }
        assert_eq!(cut_to_fit("žluťoučkýkůň", |candidate| candidate.chars().count() <= 5), format!("{ELLIPSIS}ýkůň"));
    }
}
