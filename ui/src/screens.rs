use std::cmp::Reverse;
use std::sync::OnceLock;

use tiny_skia::{Color, Pixmap};

use crate::analog;
use crate::clock::ClockStyle;
use crate::facts::{Facts, Network, Signal};
use crate::paint::{rgb, rgba, Background, Canvas, Frame, Glow, Icon};
use crate::strings::Strings;
use crate::text::{plain, runtime, runtime_spans, spans, Align, Span, Style, Weight};
use crate::voice::Overlay;
use crate::voice_screen;

const SEPARATOR: &str = " · ";
pub(crate) const SURFACE: u32 = 0x0F172A;
pub(crate) const ELEVATED: u32 = 0x1E293B;
const BORDER: u32 = 0x2E3A4D;
pub(crate) const TEXT: u32 = 0xF8FAFC;
pub(crate) const TEXT_2: u32 = 0xA3B1C6;
const TEXT_3: u32 = 0x8291A7;
pub(crate) const PRIMARY: u32 = 0x0A84FF;
const PRIMARY_LIGHT: u32 = 0x5AC8FF;
pub(crate) const ACCENT: u32 = 0x22D3EE;
const SUCCESS: u32 = 0x22C55E;
pub(crate) const WARNING: u32 = 0xF59E0B;
const WARNING_TEXT: u32 = 0xFBBF24;
const STEP_RING: u32 = 0x3A475B;
pub(crate) const NIGHT_BACKGROUND: u32 = 0x000000;
pub(crate) const NIGHT_TEXT: u32 = 0x8A94A6;
pub(crate) const NIGHT_TEXT_AMBIENT: u32 = 0x69788F;
const NIGHT_ICON: u32 = 0x6B7588;
pub(crate) const WIDTH: f32 = 320.0;
const BESIDE_INFO_WIDTH: f32 = 264.0;
const INFO_ZONE: f32 = 276.0;
const VALUE_BREAKS: &[char] = &[':', '.', '+'];

pub(crate) const BACKGROUND: Background = Background {
    base: [(0.0, 0x0D1526), (0.6, 0x0F172A), (1.0, 0x0E1830)],
    glows: [
        Glow { centre: (0.08, 1.08), radii: (0.8125, 0.625), color: 0x0A84FF, alpha: 0.3, fade_at: 0.7 },
        Glow { centre: (1.0, 0.96), radii: (0.75, 0.53125), color: 0x003DFF, alpha: 0.22, fade_at: 0.7 },
        Glow { centre: (0.96, -0.08), radii: (0.6875, 0.5), color: 0x22D3EE, alpha: 0.1, fade_at: 0.7 },
    ],
};

const CLOCK_TOP: f32 = 4.0;
const CLOCK_SIZE: f32 = 88.0;
const CLOCK_TRACKING: f32 = -3.0;
const CLOCK_WEIGHT: Weight = Weight::Light;
const DATE_TOP: f32 = 94.0;
const DATE_SIZE: f32 = 16.0;

pub const SHIFT_EVERY_MINUTES: u32 = 2;
const SAVER_EDGE: f32 = 34.0;
const SAVER_DATE_TOP: f32 = 27.0;
const SAVER_DATE_SIZE: f32 = 16.0;
const SAVER_DATE_LINE: f32 = 20.0;
const SAVER_DATE_TRACKING: f32 = 1.0;
const SAVER_DIGITS_SIZE: f32 = 150.0;
const SAVER_DIGITS_TRACKING: f32 = -6.0;
const SAVER_HOUR_TOP: f32 = 40.0;
const SAVER_MINUTE_TOP: f32 = 160.0;

const INFO: Icon = Icon(&["circle 12 12 9.5", "M12 11v5.5", "M12 7.5h.01"]);
const CLOSE: Icon = Icon(&["M18 6L6 18M6 6l12 12"]);
pub(crate) const ALERT: Icon =
    Icon(&["M10.3 3.9L2.4 17.6A2 2 0 0 0 4.1 20.6h15.8a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z", "M12 9v4M12 17h.01"]);
const HOME_OFF: Icon = Icon(&["M3 10.5L12 3l9 7.5", "M5 9v11h14V9", "M2 2l20 20"]);
const WIFI_OFF: Icon = Icon(&[
    "M12 20h.01",
    "M8.5 16.43a5 5 0 0 1 7 0",
    "M5 12.86a10 10 0 0 1 5.17-2.69",
    "M19 12.86a10 10 0 0 0-2.01-1.52",
    "M2 8.82a15 15 0 0 1 4.18-2.64",
    "M22 8.82a15 15 0 0 0-11.29-3.76",
    "M2 2l20 20",
]);
const USER_OFF: Icon = Icon(&["circle 12 8 4", "M4 21a8 8 0 0 1 13-6.2", "M16 17l5 5M21 17l-5 5"]);
const MONITOR_X: Icon =
    Icon(&["M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z", "M8 21h8M12 17v4", "M9.5 7.5l5 5M14.5 7.5l-5 5"]);
const CHECK: Icon = Icon(&["M5 12.5l4.5 4.5L19 7.5"]);
const NEXT: Icon = Icon(&["M9 18l6-6-6-6"]);
const BAR_DOT: Icon = Icon(&["dot 12 19 1.6"]);
const BARS: [Icon; 3] =
    [Icon(&["M8.6 15.6a4.8 4.8 0 0 1 6.8 0"]), Icon(&["M5.4 12.4a9.3 9.3 0 0 1 13.2 0"]), Icon(&["M2.2 9.2a13.8 13.8 0 0 1 19.6 0"])];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LocalTime {
    pub hour: u32,
    pub minute: u32,
    pub second: Option<u32>,
    pub weekday: usize,
    pub day: u32,
    pub month: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Boot,
    Setup,
    Offline,
    Info,
    SignedOut { help: bool },
    DashboardProblem,
    Clock { night: bool, style: ClockStyle },
    Voice,
}

pub struct View<'a> {
    pub kind: Kind,
    pub facts: &'a Facts,
    pub strings: &'static Strings,
    pub time: Option<LocalTime>,
    pub overlay: &'a Overlay,
}

pub fn background() -> Color {
    rgb(SURFACE)
}

pub fn draw(canvas: &mut Canvas, view: &View) {
    match view.kind {
        Kind::Boot => boot(canvas, view),
        Kind::Setup => setup(canvas, view),
        Kind::Offline => offline(canvas, view),
        Kind::Info => info(canvas, view),
        Kind::SignedOut { help } => signed_out(canvas, view, help),
        Kind::DashboardProblem => dashboard_problem(canvas, view),
        Kind::Clock { night, style: ClockStyle::Digits } => screensaver(canvas, view, night),
        Kind::Clock { night, style: ClockStyle::Analog } => analog::draw(canvas, view, night),
        Kind::Voice => voice_screen::draw(canvas, view),
    }
}

#[cfg(target_os = "linux")]
pub fn prepare() {
    dashboard_background();
    voice_screen::prepare();
}

pub(crate) fn dashboard_background() -> &'static Pixmap {
    static PICTURE: OnceLock<Pixmap> = OnceLock::new();
    PICTURE.get_or_init(|| BACKGROUND.render())
}

fn keep_info_zone_free(canvas: &mut Canvas, what: &str, right: f32, bottom: f32) {
    if right > INFO_ZONE && bottom > INFO_ZONE {
        canvas.clipped.push(format!("{what} reaches into the (i) button's zone, to {right} dp × {bottom} dp"));
    }
}

fn info_button(canvas: &mut Canvas) {
    canvas.icon(&INFO, 288.0, 288.0, 20.0, rgb(TEXT_3), 2.0);
}

fn colors(base: u32) -> (Color, Color) {
    (rgb(base), rgb(TEXT))
}

fn boot(canvas: &mut Canvas, view: &View) {
    let breath = 0.5;
    canvas.glow(
        (160.0, 160.0),
        (126.0, 84.0),
        &[(0.0, rgba(PRIMARY, 0.55 * breath)), (0.5, rgba(PRIMARY, 0.14 * breath)), (1.0, rgba(PRIMARY, 0.0))],
    );
    canvas.logo(90.0, 125.0, 140.0, 1.0);
    let strings = view.strings;
    let facts = view.facts;
    let status = if !facts.wifi_connected {
        match &facts.ssid {
            Some(ssid) => runtime_spans(strings.boot_wifi, &[("ssid", ssid)]),
            None => plain(strings.boot_wifi_unknown),
        }
    } else if !facts.home_assistant_connected {
        plain(strings.boot_home_assistant)
    } else {
        plain(strings.boot_dashboard)
    };
    let style = Style::new(Weight::Medium, 14.0, 17.0).align(Align::Centre);
    let (centre, width) = beside_info_button(fitted_width(canvas, &status, &style, BESIDE_INFO_WIDTH));
    canvas.text(&status, style, Frame::new(centre - width / 2.0, 292.0, width, 1), colors(TEXT_2));
    info_button(canvas);
}

fn offline(canvas: &mut Canvas, view: &View) {
    let strings = view.strings;
    let facts = view.facts;
    canvas.cover(dashboard_background());
    let wifi_title = || match &facts.ssid {
        Some(ssid) => runtime_spans(strings.offline_wifi, &[("ssid", ssid)]),
        None => plain(strings.offline_wifi_unknown),
    };
    match view.time {
        Some(time) => {
            clock(canvas, view, time);
            if facts.wifi_connected {
                status_line(canvas, &HOME_OFF, &plain(strings.offline_home_assistant));
            } else {
                status_line(canvas, &WIFI_OFF, &wifi_title());
            }
        }
        None if !facts.wifi_connected => {
            let top = 82.0;
            canvas.logo(105.0, top, 110.0, 0.9);
            let style = Style::new(Weight::SemiBold, 18.0, 22.0);
            icon_line(canvas, &WIFI_OFF, 22.0, rgb(WARNING), &wifi_title(), style, 160.0, top + 88.0, 296.0);
            let style = Style::new(Weight::Regular, 14.0, 18.0).align(Align::Centre);
            canvas.text(&plain(strings.offline_retrying), style, Frame::new(12.0, top + 118.0, 296.0, 1), colors(TEXT_2));
        }
        None => {
            canvas.logo(105.0, 108.0, 110.0, 0.9);
            status_line(canvas, &HOME_OFF, &plain(strings.offline_home_assistant));
        }
    }
    info_button(canvas);
}

fn signed_out(canvas: &mut Canvas, view: &View, help: bool) {
    let strings = view.strings;
    if help {
        problem(canvas, &USER_OFF, strings.signed_out_title, Some(strings.signed_out_body), 268.0);
    } else {
        problem(canvas, &USER_OFF, strings.signed_out_waiting, None, 268.0);
    }
}

fn dashboard_problem(canvas: &mut Canvas, view: &View) {
    let strings = view.strings;
    let facts = view.facts;
    problem(canvas, &MONITOR_X, strings.dashboard_problem_title, Some(dashboard_problem_reason(facts, strings)), 272.0);
}

fn dashboard_problem_reason(facts: &Facts, strings: &'static Strings) -> &'static str {
    if facts.browser_certificate || facts.browser_page.as_deref() == Some("certificate-error") {
        strings.dashboard_problem_certificate
    } else if facts.browser_failing {
        strings.dashboard_problem_browser
    } else if facts.home_assistant_connected {
        strings.dashboard_problem_page
    } else {
        strings.dashboard_problem_no_answer
    }
}

fn problem(canvas: &mut Canvas, icon: &Icon, title: &str, body: Option<&str>, width: f32) {
    let left = (WIDTH - width) / 2.0;
    let badge = 56.0;
    let title_style = Style { tracking: -0.2, ..Style::new(Weight::SemiBold, 22.0, 26.4).align(Align::Centre) };
    let body_style = Style::new(Weight::Regular, 16.0, 22.0).align(Align::Centre);
    let title = plain(title);
    let body = body.map(|body| spans(body, &[]));
    let title_height = canvas.fonts.layout(&title, &title_style, width, 2).height(&title_style);
    let body_height = body.as_ref().map_or(0.0, |body| 8.0 + canvas.fonts.layout(body, &body_style, width, 4).height(&body_style));
    let top = ((WIDTH - badge - 16.0 - title_height - body_height) / 2.0).round();
    canvas.circle(WIDTH / 2.0, top + badge / 2.0, badge / 2.0, Some(rgba(WARNING, 0.15)), None);
    canvas.icon(icon, WIDTH / 2.0 - 15.0, top + badge / 2.0 - 15.0, 30.0, rgb(WARNING), 2.0);
    let mut y = top + badge + 16.0;
    y += canvas.text(&title, title_style, Frame::new(left, y, width, 2), colors(TEXT));
    if let Some(body) = body {
        y += 8.0 + canvas.text(&body, body_style, Frame::new(left, y + 8.0, width, 4), (rgb(TEXT_2), rgb(TEXT)));
    }
    keep_info_zone_free(canvas, "Problem text", left + width, y);
    info_button(canvas);
}

fn status_line(canvas: &mut Canvas, icon: &Icon, text: &[Span]) {
    let style = Style::new(Weight::Medium, 16.0, 20.0);
    let (centre, width) = beside_info_button(20.0 + 8.0 + fitted_width(canvas, text, &style, BESIDE_INFO_WIDTH - 20.0 - 8.0));
    icon_line(canvas, icon, 20.0, rgb(WARNING), text, style, centre, 289.0, width);
}

fn clock(canvas: &mut Canvas, view: &View, time: LocalTime) {
    let strings = view.strings;
    let (hour, minute) = clock_digits(time);
    let clock = format!("{hour}:{minute}");
    let style = Style::new(CLOCK_WEIGHT, CLOCK_SIZE, CLOCK_SIZE).tabular(CLOCK_TRACKING).align(Align::Centre);
    canvas.text(&plain(&clock), style, Frame::new(-CLOCK_TRACKING / 2.0, CLOCK_TOP, WIDTH, 1), colors(TEXT));
    let day = time.day.to_string();
    let date = spans(strings.date, &[("weekday", strings.weekdays[time.weekday]), ("day", &day), ("month", strings.months[time.month])]);
    let style = Style::new(Weight::Regular, DATE_SIZE, 19.0).tabular(0.0).align(Align::Centre);
    canvas.text(&date, style, Frame::new(12.0, DATE_TOP, 296.0, 1), colors(TEXT_2));
}

pub fn pixel_shift(time: LocalTime) -> (i32, i32) {
    let step = ((time.hour * 60 + time.minute) / SHIFT_EVERY_MINUTES % 16) as i32;
    let along = step % 4;
    match step / 4 {
        0 => (along - 2, -2),
        1 => (2, along - 2),
        2 => (2 - along, 2),
        _ => (-2, 2 - along),
    }
}

pub fn clock_digits(time: LocalTime) -> (String, String) {
    (time.hour.to_string(), format!("{:02}", time.minute))
}

fn screensaver(canvas: &mut Canvas, view: &View, night: bool) {
    let Some(time) = view.time else {
        return;
    };
    let strings = view.strings;
    let (hour_color, minute_color, date_color) = if night {
        canvas.pixmap.fill(rgb(NIGHT_BACKGROUND));
        (NIGHT_ICON, NIGHT_TEXT_AMBIENT, NIGHT_TEXT_AMBIENT)
    } else {
        canvas.cover(dashboard_background());
        (PRIMARY_LIGHT, TEXT, TEXT_2)
    };
    let (x, y) = pixel_shift(time);
    canvas.shift(x, y);
    let day = time.day.to_string();
    let date: Vec<Span> =
        spans(strings.date, &[("weekday", strings.weekdays[time.weekday]), ("day", &day), ("month", strings.months[time.month])])
            .into_iter()
            .map(|span| Span { text: span.text.to_uppercase(), ..span })
            .collect();
    let style = Style::new(Weight::Medium, SAVER_DATE_SIZE, SAVER_DATE_LINE).tabular(SAVER_DATE_TRACKING);
    let date_text: String = date.iter().map(|span| span.text.as_str()).collect();
    let left = SAVER_EDGE - canvas.ink(&date_text, &style).0;
    let frame = Frame::new(left, SAVER_DATE_TOP, WIDTH - SAVER_EDGE - left, 1);
    canvas.text(&date, style, frame, (rgb(date_color), rgb(date_color)));
    let (hour, minute) = clock_digits(time);
    let hour = format!("{hour:0>2}");
    let style = Style::new(Weight::SemiBold, SAVER_DIGITS_SIZE, SAVER_DIGITS_SIZE).tabular(SAVER_DIGITS_TRACKING);
    let left = SAVER_EDGE - canvas.ink(&hour, &style).0;
    canvas.text(&plain(&hour), style, Frame::new(left, SAVER_HOUR_TOP, WIDTH, 1), (rgb(hour_color), rgb(hour_color)));
    let left = WIDTH - SAVER_EDGE - canvas.ink("00", &style).1;
    canvas.text(&plain(&minute), style, Frame::new(left, SAVER_MINUTE_TOP, WIDTH, 1), (rgb(minute_color), rgb(minute_color)));
    canvas.shift(0, 0);
    voice_screen::badge_over_clock(canvas, view.overlay, night);
}

fn beside_info_button(content_width: f32) -> (f32, f32) {
    if content_width <= 232.0 {
        (160.0, 232.0)
    } else if content_width <= BESIDE_INFO_WIDTH {
        (276.0 - content_width / 2.0, content_width)
    } else {
        (144.0, BESIDE_INFO_WIDTH)
    }
}

fn fitted_width(canvas: &Canvas, text: &[Span], style: &Style, width: f32) -> f32 {
    canvas.fonts.layout(text, style, width, 1).width().min(width)
}

#[allow(clippy::too_many_arguments)]
fn icon_line(canvas: &mut Canvas, icon: &Icon, size: f32, color: Color, text: &[Span], style: Style, centre: f32, y: f32, width: f32) {
    let gap = 8.0;
    let text_width = fitted_width(canvas, text, &style, width - size - gap);
    let left = centre - (size + gap + text_width) / 2.0;
    canvas.icon(icon, left, y + (style.line_height - size) / 2.0, size, color, 2.0);
    canvas.text(text, style, Frame::new(left + size + gap, y, width - size - gap, 1), colors(TEXT));
}

fn info(canvas: &mut Canvas, view: &View) {
    let strings = view.strings;
    let facts = view.facts;
    let title = Style::new(Weight::SemiBold, 18.0, 22.0);
    canvas.text(&runtime(&facts.name), title, Frame::new(16.0, 13.0, 250.0, 1), colors(TEXT));
    canvas.icon(&CLOSE, 285.0, 13.0, 22.0, rgb(TEXT), 2.0);

    let mut y = 56.0;
    let diagnosis = if facts.overheating {
        Some(strings.diagnosis_overheating)
    } else if facts.storage_problem {
        Some(strings.diagnosis_storage)
    } else {
        None
    };
    if let Some(diagnosis) = diagnosis {
        let style = Style::new(Weight::Medium, 16.0, 21.0);
        let layout = canvas.fonts.layout(&plain(diagnosis), &style, 238.0, 2);
        let height = layout.height(&style).max(22.0) + 20.0;
        canvas.rounded_rect(12.0, 48.0, 296.0, height, 14.0, rgba(WARNING, 0.1), Some(rgba(WARNING, 0.4)));
        canvas.icon(&ALERT, 25.0, 59.0, 22.0, rgb(WARNING), 2.0);
        canvas.text(&plain(diagnosis), style, Frame::new(57.0, 58.0, 238.0, 2), colors(TEXT));
        y = 48.0 + height + 8.0;
    }

    let version = facts.version.as_str();
    let version_value = match facts.update_state.as_str() {
        "good" => parts(strings.update_good, &[("version", version)]),
        "rolled back" => parts(strings.update_rolled_back, &[("version", version)]),
        "failed" => parts(strings.update_failed, &[("version", version)]),
        _ => vec![runtime(version)],
    };
    let ssid = facts.ssid.clone().unwrap_or_default();
    let wifi_value = match facts.signal() {
        Some(Signal::Strong) => parts(strings.signal_strong, &[("ssid", &ssid)]),
        Some(Signal::Good) => parts(strings.signal_good, &[("ssid", &ssid)]),
        Some(Signal::Weak) => parts(strings.signal_weak, &[("ssid", &ssid)]),
        None if facts.wifi_connected => vec![runtime(&ssid)],
        None => vec![plain(strings.not_connected)],
    };
    let wifi_color = if facts.wifi_connected || !facts.wifi_configured { TEXT } else { WARNING_TEXT };
    let address = match &facts.address {
        Some(address) => runtime(address),
        None => plain(strings.no_address),
    };
    let (home_assistant_value, home_assistant_color) = if !facts.api_key {
        (strings.not_added, TEXT)
    } else if facts.home_assistant_connected {
        (strings.connected, TEXT)
    } else {
        (strings.not_connected, WARNING_TEXT)
    };
    let time_value = if facts.time_synchronized { strings.synchronised } else { strings.not_synchronised };
    let rows: [(&str, Vec<Vec<Span>>, u32); 5] = [
        (strings.info_wifi, wifi_value, wifi_color),
        (strings.info_home_assistant, vec![plain(home_assistant_value)], home_assistant_color),
        (strings.info_time, vec![plain(time_value)], TEXT),
        (strings.info_version, version_value, TEXT),
        (strings.info_address, vec![address], TEXT),
    ];
    let key_style = Style::new(Weight::Regular, 14.0, 19.0);
    let value_style = Style::new(Weight::Regular, 14.0, 19.0).align(Align::Right).break_after(VALUE_BREAKS);
    let value_width = 168.0;
    let values: Vec<Vec<Vec<Span>>> = rows.iter().map(|(_, value, _)| value_lines(canvas, value, &value_style, value_width)).collect();
    let value_heights: Vec<f32> = values
        .iter()
        .map(|lines| lines.iter().map(|line| canvas.fonts.layout(line, &value_style, value_width, 2).height(&value_style)).sum())
        .collect();
    let content: f32 = value_heights.iter().sum();
    let hint_style = Style::new(Weight::Regular, 13.0, 17.6);
    let hint_gap = 8.0;
    let padding_above = |bottom: f32| (((bottom - y - content) / rows.len() as f32).floor() / 2.0).min(6.0);
    let hints = [(strings.restart_hint, 2, 4.0), (strings.restart_hint_compact, 1, 3.0)];
    let hint = hints.into_iter().find_map(|(text, max_lines, least_padding)| {
        let top = 310.0 - canvas.fonts.layout(&plain(text), &hint_style, 288.0, max_lines).height(&hint_style);
        (padding_above(top - hint_gap) >= least_padding).then_some((text, max_lines, top))
    });
    let bottom = hint.map_or(310.0, |(_, _, top)| top - hint_gap);
    let padding = padding_above(bottom).max(0.0);
    for (index, (((key, _, color), lines), height)) in rows.iter().zip(&values).zip(value_heights).enumerate() {
        if index > 0 {
            canvas.line(0.0, y + 0.5, WIDTH, y + 0.5, rgb(BORDER));
        }
        canvas.text(&plain(key), key_style, Frame::new(16.0, y + padding, 110.0, 1), colors(TEXT_2));
        let mut line_y = y + padding;
        for line in lines {
            line_y += canvas.text(line, value_style, Frame::new(136.0, line_y, value_width, 2), colors(*color));
        }
        y += 2.0 * padding + height;
    }
    if y > bottom {
        canvas.clipped.push(format!("Info rows end at {y} dp, below {bottom} dp"));
    }
    if let Some((text, max_lines, top)) = hint {
        canvas.text(&plain(text), hint_style, Frame::new(16.0, top, 288.0, max_lines), colors(TEXT_2));
    }
}

fn parts(template: &str, values: &[(&str, &str)]) -> Vec<Vec<Span>> {
    template.split(SEPARATOR).map(|part| runtime_spans(part, values)).collect()
}

fn value_lines(canvas: &Canvas, parts: &[Vec<Span>], style: &Style, width: f32) -> Vec<Vec<Span>> {
    let joined = parts.join(&Span { text: SEPARATOR.into(), emphasis: false, runtime: false });
    if parts.len() > 1 && canvas.measure(&joined, style) > width {
        parts.to_vec()
    } else {
        vec![joined]
    }
}

fn setup(canvas: &mut Canvas, view: &View) {
    let strings = view.strings;
    let facts = view.facts;
    if facts.storage_problem {
        canvas.icon(&ALERT, 138.0, 80.0, 44.0, rgb(WARNING), 2.0);
        let style = Style::new(Weight::Medium, 18.0, 24.0).align(Align::Centre);
        canvas.text(&plain(strings.diagnosis_storage), style, Frame::new(20.0, 144.0, 280.0, 4), colors(TEXT));
        return;
    }
    let active = if !facts.wifi_configured || !facts.wifi_connected {
        0
    } else if !facts.api_key {
        1
    } else {
        2
    };

    canvas.logo(14.0, 17.0, 28.0, 1.0);
    let mut name_right = 304.0;
    if active < 2 {
        let style = Style::new(Weight::SemiBold, 14.0, 17.0);
        let label = plain(strings.other_language);
        let width = canvas.measure(&label, &style) + 20.0;
        let left = 308.0 - width;
        canvas.rounded_rect(left, 9.5, width, 29.0, 10.0, rgb(SURFACE), Some(rgb(BORDER)));
        canvas.text(&label, style, Frame::new(left + 10.0, 15.5, width - 20.0, 1), colors(TEXT_2));
        name_right = left - 8.0;
    }
    let title = Style::new(Weight::SemiBold, 18.0, 22.0);
    canvas.text(&runtime(&facts.name), title, Frame::new(51.0, 13.0, name_right - 51.0, 1), colors(TEXT));

    let mut y = 48.0;
    for step in 0..active {
        let value = match (step, &facts.ssid) {
            (0, Some(ssid)) => runtime(ssid),
            _ => plain(strings.connected),
        };
        canvas.circle(28.0, y + 16.5, 12.0, Some(rgba(SUCCESS, 0.2)), None);
        canvas.icon(&CHECK, 19.5, y + 8.0, 17.0, rgb(SUCCESS), 2.0);
        let name_style = Style::new(Weight::Regular, 16.0, 20.0);
        canvas.text(&plain(strings.step_names[step]), name_style, Frame::new(50.0, y + 6.5, 130.0, 1), colors(TEXT));
        let value_style = Style::new(Weight::Regular, 14.0, 17.0).align(Align::Right);
        canvas.text(&value, value_style, Frame::new(184.0, y + 8.0, 120.0, 1), colors(TEXT_2));
        keep_info_zone_free(canvas, "Setup step done", 304.0, y + 33.0);
        y += 36.0;
    }

    y = active_card(canvas, view, active, y);
    keep_info_zone_free(canvas, "Setup card", 308.0, y);
    y += 3.0;

    if active < 2 {
        let number_style = Style::new(Weight::SemiBold, 13.0, 16.0).align(Align::Centre);
        let name_style = Style::new(Weight::Regular, 16.0, 20.0);
        let mut x = 16.0;
        for (step, step_name) in strings.step_names.iter().enumerate().skip(active + 1) {
            let name = plain(step_name);
            let measured = canvas.measure(&name, &name_style);
            if x > 16.0 && x + 34.0 + measured > 304.0 {
                x = 16.0;
                y += 36.0;
            }
            let width = measured.min(304.0 - x - 34.0);
            canvas.circle(x + 12.0, y + 16.5, 12.0, None, Some((rgb(STEP_RING), 2.0)));
            let number = (step + 1).to_string();
            canvas.text(&plain(&number), number_style, Frame::new(x, y + 8.5, 24.0, 1), colors(TEXT_3));
            canvas.text(&name, name_style, Frame::new(x + 34.0, y + 6.5, width, 1), colors(TEXT_3));
            keep_info_zone_free(canvas, "Setup step to come", x + 34.0 + width, y + 33.0);
            x += 34.0 + width + 14.0;
        }
        y += 33.0;
    }

    if active == 0 {
        let right = in_range(canvas, view, y + 6.0);
        y += 6.0 + 44.0;
        keep_info_zone_free(canvas, "Networks in range", right, y);
    }
    if y > 320.0 {
        canvas.clipped.push(format!("Setup ends at {y} dp, below the screen"));
    }
    info_button(canvas);
}

fn active_card(canvas: &mut Canvas, view: &View, active: usize, top: f32) -> f32 {
    let strings = view.strings;
    let left = 25.0;
    let width = 270.0;
    let label_style = Style { tracking: 0.3, ..Style::new(Weight::SemiBold, 13.0, 16.0) };
    let title_style = Style::new(Weight::SemiBold, 18.0, 22.5);
    let body_style = Style::new(Weight::Regular, 14.0, 19.3);
    let (title, body) = match active {
        0 => (strings.wifi_title, spans(strings.wifi_body, &[])),
        1 => (strings.home_assistant_title, spans(strings.home_assistant_body, &[])),
        _ => {
            let name = whole_if_short(canvas, &view.facts.name, &body_style, width / 2.0);
            (strings.dashboard_title, runtime_spans(strings.dashboard_body, &[("name", &name)]))
        }
    };
    let note_style = Style::new(Weight::Medium, 13.0, 17.0);

    let title_height = canvas.fonts.layout(&plain(title), &title_style, width, 2).height(&title_style);
    let body_height = canvas.fonts.layout(&body, &body_style, width, 4).height(&body_style);
    let note_height = if active == 0 { 7.0 + 17.0 } else { 0.0 };
    let height = 11.0 + 16.0 + 5.0 + title_height + 4.0 + body_height + note_height + 12.0;
    canvas.rounded_rect(12.0, top, 296.0, height, 14.0, rgb(ELEVATED), Some(rgb(BORDER)));

    let mut y = top + 11.0;
    canvas.circle(left + 4.0, y + 8.0, 4.0, Some(rgb(ACCENT)), None);
    canvas.circle(left + 4.0, y + 8.0, 7.0, None, Some((rgba(ACCENT, 0.4), 1.5)));
    canvas.text(&plain(strings.step_labels[active]), label_style, Frame::new(left + 16.0, y, width - 16.0, 1), colors(PRIMARY_LIGHT));
    y += 16.0 + 5.0;
    y += canvas.text(&plain(title), title_style, Frame::new(left, y, width, 2), colors(TEXT));
    y += 4.0;
    y += canvas.text(&body, body_style, Frame::new(left, y, width, 4), colors(TEXT_2));
    if active == 0 {
        y += 7.0;
        canvas.icon(&INFO, left, y, 17.0, rgb(WARNING_TEXT), 2.0);
        canvas.text(
            &spans(strings.wifi_note, &[("band", &strings.decimal(2.4, 1))]),
            note_style,
            Frame::new(left + 23.0, y, width - 23.0, 1),
            colors(WARNING_TEXT),
        );
    }
    top + height
}

fn whole_if_short(canvas: &Canvas, name: &str, style: &Style, width: f32) -> String {
    if canvas.measure(&plain(name), style) <= width {
        name.replace(' ', "\u{a0}")
    } else {
        joined_after_one_letter_words(name)
    }
}

fn joined_after_one_letter_words(name: &str) -> String {
    let mut result = String::new();
    for (index, word) in name.split(' ').filter(|word| !word.is_empty()).enumerate() {
        if index > 0 {
            let previous_is_one_letter = result
                .rsplit([' ', '\u{a0}'])
                .next()
                .is_some_and(|last| last.chars().count() == 1 && last.chars().all(char::is_alphabetic));
            result.push(if previous_is_one_letter { '\u{a0}' } else { ' ' });
        }
        result.push_str(word);
    }
    result
}

fn in_range(canvas: &mut Canvas, view: &View, top: f32) -> f32 {
    let label_style = Style::new(Weight::SemiBold, 14.0, 17.0);
    let label = plain(view.strings.in_range);
    let label_width = canvas.measure(&label, &label_style);
    canvas.text(&label, label_style, Frame::new(16.0, top + 13.5, label_width, 1), colors(TEXT));
    let end = 259.0;
    let item_style = Style::new(Weight::Regular, 14.0, 17.0);
    let mut networks: Vec<&Network> = view.facts.in_range.iter().collect();
    networks.sort_by_key(|network| Reverse(network.signal_dbm.unwrap_or(i64::MIN)));
    let gap = 12.0;
    let start = 16.0 + label_width + gap;
    let limit = end - gap / 2.0;
    let item_width = |canvas: &Canvas, network: &Network| 16.0 + 6.0 + canvas.measure(&plain(&network.ssid), &item_style);
    let more = |count: usize| spans(view.strings.in_range_more(count), &[("count", &count.to_string())]);
    let row_width = |canvas: &Canvas, chosen: &[&Network]| {
        let items: f32 = chosen.iter().map(|network| item_width(canvas, network) + gap).sum();
        let rest = networks.len() - chosen.len();
        if rest > 0 {
            items + canvas.measure(&more(rest), &item_style)
        } else {
            items - gap
        }
    };
    let mut chosen: Vec<&Network> = Vec::new();
    for network in &networks {
        let candidate: Vec<&Network> = chosen.iter().copied().chain([*network]).collect();
        if chosen.len() < 2 && start + row_width(canvas, &candidate) <= limit {
            chosen = candidate;
        }
    }
    let mut x = start;
    for network in &chosen {
        let width = item_width(canvas, network);
        let bars = network.signal_dbm.map_or(0, |dbm| Signal::from_dbm(dbm).bars());
        let icon_y = top + 14.0;
        canvas.icon(&BAR_DOT, x, icon_y, 16.0, rgb(TEXT_2), 2.2);
        for (index, bar) in BARS.iter().enumerate() {
            let alpha = if index < bars { 1.0 } else { 0.25 };
            canvas.icon(bar, x, icon_y, 16.0, rgba(TEXT_2, alpha), 2.2);
        }
        canvas.text(&runtime(&network.ssid), item_style, Frame::new(x + 22.0, top + 13.5, width - 22.0, 1), colors(TEXT_2));
        x += width + gap;
    }
    let rest = networks.len() - chosen.len();
    if rest > 0 {
        let label = if chosen.is_empty() { spans(view.strings.in_range_count(rest), &[("count", &rest.to_string())]) } else { more(rest) };
        canvas.text(&label, item_style, Frame::new(x, top + 13.5, limit - x, 1), colors(TEXT_3));
    }
    canvas.icon(&NEXT, end, top + 13.5, 17.0, rgb(TEXT_3), 2.0);
    end + 17.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::Language;

    fn at(hour: u32, minute: u32) -> LocalTime {
        LocalTime { hour, minute, second: None, weekday: 4, day: 11, month: 11 }
    }

    #[test]
    fn the_pixel_shift_walks_a_four_pixel_square_one_pixel_at_a_time() {
        let day: Vec<(i32, i32)> = (0..24 * 60).map(|minute| pixel_shift(at(minute / 60, minute % 60))).collect();
        for (minute, shift) in day.iter().enumerate() {
            assert!(shift.0.abs() <= 2 && shift.1.abs() <= 2, "{minute}: {shift:?}");
            let next = day[(minute + 1) % day.len()];
            let moved = (next.0 - shift.0).abs() + (next.1 - shift.1).abs();
            match (minute + 1) % SHIFT_EVERY_MINUTES as usize {
                0 => assert_eq!(moved, 1, "{minute}: {shift:?} to {next:?}"),
                _ => assert_eq!(moved, 0, "{minute}: {shift:?} to {next:?}"),
            }
        }
        let mut cycle: Vec<(i32, i32)> = day.iter().step_by(SHIFT_EVERY_MINUTES as usize).take(16).copied().collect();
        cycle.sort();
        cycle.dedup();
        assert_eq!(cycle.len(), 16);
        assert_eq!(pixel_shift(at(9, 0)), pixel_shift(at(9, 32)));
    }

    #[test]
    fn both_clocks_use_twenty_four_hours() {
        let digits = |hour, minute| clock_digits(at(hour, minute));
        assert_eq!(digits(21, 43), ("21".to_string(), "43".to_string()));
        assert_eq!(digits(9, 5), ("9".to_string(), "05".to_string()));
        assert_eq!(digits(0, 0), ("0".to_string(), "00".to_string()));
        assert_eq!(digits(12, 30), ("12".to_string(), "30".to_string()));
    }

    #[test]
    fn the_dashboard_problem_names_the_first_reason_that_applies() {
        let strings = Language::ENGLISH.strings();
        let error = Facts { browser_page: Some("error".into()), home_assistant_connected: true, ..Facts::default() };
        let reason = |facts: &Facts| dashboard_problem_reason(facts, strings);
        assert_eq!(reason(&error), strings.dashboard_problem_page);
        assert_eq!(reason(&Facts { home_assistant_connected: false, ..error.clone() }), strings.dashboard_problem_no_answer);
        assert_eq!(reason(&Facts { browser_failing: true, ..error.clone() }), strings.dashboard_problem_browser);
        assert_eq!(
            reason(&Facts { browser_failing: true, browser_certificate: true, ..error.clone() }),
            strings.dashboard_problem_certificate
        );
        assert_eq!(
            reason(&Facts { browser_failing: true, browser_page: Some("certificate-error".into()), ..error }),
            strings.dashboard_problem_certificate
        );
    }

    #[test]
    fn a_long_name_breaks_only_after_words_longer_than_one_letter() {
        assert_eq!(joined_after_one_letter_words("Obývací pokoj v podkroví"), "Obývací pokoj v\u{a0}podkroví");
        assert_eq!(joined_after_one_letter_words("A v k domu"), "A\u{a0}v\u{a0}k\u{a0}domu");
        assert_eq!(joined_after_one_letter_words("Kitchen"), "Kitchen");
        assert_eq!(joined_after_one_letter_words("Pokoj v  podkroví"), "Pokoj v\u{a0}podkroví");
        assert_eq!(joined_after_one_letter_words("Kuchyň - linka"), "Kuchyň - linka");
    }

    #[test]
    fn the_background_is_the_dashboard_picture() {
        let picture = dashboard_background();
        let expected = [
            ((0, 0), [13, 21, 38]),
            ((40, 470), [13, 49, 96]),
            ((479, 460), [11, 32, 93]),
            ((460, 10), [14, 34, 52]),
            ((240, 240), [15, 23, 41]),
        ];
        for ((x, y), [red, green, blue]) in expected {
            let pixel = picture.pixel(x, y).expect("inside the picture");
            assert_eq!(pixel.alpha(), 255);
            for (actual, wanted) in [(pixel.red(), red), (pixel.green(), green), (pixel.blue(), blue)] {
                assert!(actual.abs_diff(wanted) <= 1, "pixel {x},{y}: {actual} for {wanted}");
            }
        }
    }

    fn design_tokens() -> serde_json::Value {
        serde_json::from_str(include_str!("../../docs/design/tokens.json")).expect("tokens.json is valid JSON")
    }

    fn hex(color: u32) -> String {
        format!("#{color:06X}")
    }

    fn token_color(tokens: &serde_json::Value, pointer: &str) -> u32 {
        let value = tokens.pointer(pointer).and_then(serde_json::Value::as_str).unwrap_or_else(|| panic!("{pointer} is a string"));
        let digits = value.strip_prefix('#').filter(|digits| digits.len() == 6).unwrap_or_else(|| panic!("{pointer} is #RRGGBB"));
        u32::from_str_radix(digits, 16).unwrap_or_else(|_| panic!("{pointer} is hexadecimal"))
    }

    fn token_number(tokens: &serde_json::Value, pointer: &str) -> f64 {
        tokens.pointer(pointer).and_then(serde_json::Value::as_f64).unwrap_or_else(|| panic!("{pointer} is a number"))
    }

    fn css_weight(weight: Weight) -> f64 {
        match weight {
            Weight::ExtraLight => 200.0,
            Weight::Light => 300.0,
            Weight::Regular => 400.0,
            Weight::Medium => 500.0,
            Weight::SemiBold => 600.0,
        }
    }

    fn token_hexes(value: &serde_json::Value, found: &mut Vec<String>) {
        match value {
            serde_json::Value::String(text) if text.len() == 7 && text.starts_with('#') => found.push(text.to_uppercase()),
            serde_json::Value::Array(items) => items.iter().for_each(|item| token_hexes(item, found)),
            serde_json::Value::Object(fields) => fields.values().for_each(|item| token_hexes(item, found)),
            _ => {}
        }
    }

    fn color_literals(source: &str) -> Vec<(usize, String)> {
        let mut found = Vec::new();
        for (number, line) in source.lines().enumerate() {
            let bytes = line.as_bytes();
            for start in line.match_indices("0x").map(|(index, _)| index) {
                let digits = bytes[start + 2..].iter().take_while(|byte| byte.is_ascii_hexdigit()).count();
                let glued = start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
                if digits == 6 && !glued {
                    found.push((number + 1, format!("#{}", line[start + 2..start + 8].to_uppercase())));
                }
            }
        }
        found
    }

    #[test]
    fn every_color_literal_is_a_design_token() {
        let mut tokens = Vec::new();
        token_hexes(&design_tokens(), &mut tokens);
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut checked = 0;
        for entry in std::fs::read_dir(&directory).expect("ui/src is readable") {
            let path = entry.expect("ui/src entry").path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("source is readable");
            let logo = path.file_name().and_then(|name| name.to_str()) == Some("paint.rs");
            for (line, color) in color_literals(&source) {
                if logo && source.lines().nth(line - 1).is_some_and(|text| text.trim_start().starts_with("stops:")) {
                    continue;
                }
                assert!(tokens.contains(&color), "{}:{line}: {color} is not in tokens.json", path.display());
                checked += 1;
            }
        }
        assert!(checked >= 19, "only {checked} colour literals found");
    }

    #[test]
    fn colors_are_the_design_tokens() {
        let tokens = design_tokens();
        let colors = [
            ("/color/surface", SURFACE),
            ("/color/elevated", ELEVATED),
            ("/color/border", BORDER),
            ("/color/text", TEXT),
            ("/color/text-2", TEXT_2),
            ("/color/text-3", TEXT_3),
            ("/color/primary", PRIMARY),
            ("/color/primary-light", PRIMARY_LIGHT),
            ("/color/accent", ACCENT),
            ("/color/success", SUCCESS),
            ("/color/warning", WARNING),
            ("/color/warning-text", WARNING_TEXT),
            ("/color/step-ring", STEP_RING),
            ("/night/background", NIGHT_BACKGROUND),
            ("/night/text", NIGHT_TEXT),
            ("/night/text-ambient", NIGHT_TEXT_AMBIENT),
            ("/night/icon", NIGHT_ICON),
        ];
        for (pointer, color) in colors {
            assert_eq!(hex(token_color(&tokens, pointer)), hex(color), "{pointer}");
        }
    }

    #[test]
    fn clock_and_background_are_the_design_tokens() {
        let tokens = design_tokens();
        assert_eq!(token_number(&tokens, "/clock/top"), f64::from(CLOCK_TOP), "clock top");
        assert_eq!(token_number(&tokens, "/clock/size"), f64::from(CLOCK_SIZE), "clock size");
        assert_eq!(token_number(&tokens, "/clock/letter-spacing"), f64::from(CLOCK_TRACKING), "clock letter spacing");
        assert_eq!(token_number(&tokens, "/clock/weight"), css_weight(CLOCK_WEIGHT), "clock weight");
        assert_eq!(token_number(&tokens, "/clock/date-top"), f64::from(DATE_TOP), "date top");
        assert_eq!(token_number(&tokens, "/clock/date-size"), f64::from(DATE_SIZE), "date size");
        for (pointer, length) in [
            ("/background/base", BACKGROUND.base.len()),
            ("/background/base-stops", BACKGROUND.base.len()),
            ("/background/glows", BACKGROUND.glows.len()),
        ] {
            let entries = tokens.pointer(pointer).and_then(serde_json::Value::as_array).map(Vec::len);
            assert_eq!(entries, Some(length), "{pointer}");
        }
        for (index, (stop, color)) in BACKGROUND.base.iter().enumerate() {
            assert_eq!(token_number(&tokens, &format!("/background/base-stops/{index}")), *stop, "base stop {index}");
            assert_eq!(hex(token_color(&tokens, &format!("/background/base/{index}"))), hex(*color), "base colour {index}");
        }
        for (index, glow) in BACKGROUND.glows.iter().enumerate() {
            let field = |name: &str| token_number(&tokens, &format!("/background/glows/{index}/{name}"));
            assert_eq!((field("x"), field("y")), glow.centre, "glow {index} centre");
            assert_eq!((field("rx"), field("ry")), glow.radii, "glow {index} radii");
            assert_eq!(field("alpha"), glow.alpha, "glow {index} alpha");
            assert_eq!(field("fade-at"), glow.fade_at, "glow {index} fade");
            assert_eq!(hex(token_color(&tokens, &format!("/background/glows/{index}/color"))), hex(glow.color), "glow {index} colour");
        }
    }
}
