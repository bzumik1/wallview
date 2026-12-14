mod facts;
#[cfg(any(target_os = "linux", test))]
mod fade;
#[cfg(any(target_os = "linux", test))]
mod indicator;
mod motion;
mod paint;
mod screen;
mod screens;
mod sequence;
#[cfg(target_os = "linux")]
mod service;
#[cfg(target_os = "linux")]
mod spike;
mod stage;
mod strings;
mod svgpath;
mod text;
#[cfg(any(target_os = "linux", test))]
mod touch;
mod voice;
mod voice_render;
mod voice_screen;
#[cfg(target_os = "linux")]
mod wayland;

use std::io::{self, BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use facts::{Facts, Network, Tracker};
use paint::Canvas;
use screen::{Screen, Situation};
use screens::{Kind, LocalTime, View};
use strings::Language;
use text::Fonts;
use voice::Overlay;

const USAGE: &str = "usage: wallview-ui render <fonts> <output directory>
       wallview-ui frames <fonts> <output directory> [interval ms]
       wallview-ui bench <fonts>
       wallview-ui follow <fonts> <socket> <png> [en|cs]
       wallview-ui run <fonts> <socket> <heartbeat> [en|cs]
       wallview-ui spike-ui <fonts> <uid|-> <cycles> <shown ms> <hidden ms>
       wallview-ui spike-browser <uid|-> <seconds>
       wallview-ui spike-taps <x> <y> <count> <interval ms>";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["render", fonts, output] => render_all(Path::new(fonts), Path::new(output)),
        ["frames", fonts, output] => sequence::frames(Path::new(fonts), Path::new(output), None),
        ["frames", fonts, output, interval] => {
            number(interval).and_then(|interval| sequence::frames(Path::new(fonts), Path::new(output), Some(interval)))
        }
        ["bench", fonts] => sequence::bench(Path::new(fonts)),
        ["follow", fonts, socket, png] => follow(Path::new(fonts), Path::new(socket), Path::new(png), Language::ENGLISH),
        ["follow", fonts, socket, png, code] => follow(Path::new(fonts), Path::new(socket), Path::new(png), chosen_language(code)),
        #[cfg(target_os = "linux")]
        ["run", fonts, socket, heartbeat] => run(fonts, socket, heartbeat, "en"),
        #[cfg(target_os = "linux")]
        ["run", fonts, socket, heartbeat, code] => run(fonts, socket, heartbeat, code),
        #[cfg(target_os = "linux")]
        ["spike-ui", fonts, uid, cycles, shown, hidden] => spike_ui(Path::new(fonts), uid, cycles, shown, hidden),
        #[cfg(target_os = "linux")]
        ["spike-browser", uid, seconds] => spike_browser(uid, seconds),
        #[cfg(target_os = "linux")]
        ["spike-taps", x, y, count, interval] => spike_taps(x, y, count, interval),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("wallview-ui: {error}");
            ExitCode::FAILURE
        }
    }
}

fn chosen_language(code: &str) -> Language {
    Language::from_code(code).unwrap_or_else(|| {
        eprintln!("wallview-ui: no strings for language {code}, English instead");
        Language::ENGLISH
    })
}

fn number<T: std::str::FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("not a number: {text}"))
}

#[cfg(target_os = "linux")]
fn optional_uid(uid: &str) -> Result<Option<u32>, String> {
    if uid == "-" {
        return Ok(None);
    }
    number(uid).map(Some)
}

#[cfg(target_os = "linux")]
fn run(fonts: &str, socket: &str, heartbeat: &str, code: &str) -> Result<(), String> {
    let language = chosen_language(code);
    service::run(service::Options { fonts: fonts.into(), socket: socket.into(), heartbeat: heartbeat.into(), language })
}

#[cfg(target_os = "linux")]
fn spike_ui(fonts: &Path, uid: &str, cycles: &str, shown: &str, hidden: &str) -> Result<(), String> {
    let fonts = Fonts::load(fonts).map_err(|error| format!("fonts: {error}"))?;
    let (name, kind, facts, time) = fixtures().swap_remove(7);
    let overlay = Overlay::NONE;
    let view = View { kind, facts: &facts, strings: Language::ENGLISH.strings(), time, overlay: &overlay };
    eprintln!("wallview-ui: spike shows {name}");
    let (pixmap, ..) = draw(&fonts, &view);
    spike::ui(&pixmap, optional_uid(uid)?, number(cycles)?, Duration::from_millis(number(shown)?), Duration::from_millis(number(hidden)?))
}

#[cfg(target_os = "linux")]
fn spike_browser(uid: &str, seconds: &str) -> Result<(), String> {
    spike::browser(optional_uid(uid)?, Duration::from_secs(number(seconds)?))
}

#[cfg(target_os = "linux")]
fn spike_taps(x: &str, y: &str, count: &str, interval: &str) -> Result<(), String> {
    spike::taps(number(x)?, number(y)?, number(count)?, Duration::from_millis(number(interval)?))
}

fn draw(fonts: &Fonts, view: &View) -> (tiny_skia::Pixmap, Vec<String>, Vec<String>) {
    let mut canvas = Canvas::new(fonts, screens::background());
    screens::draw(&mut canvas, view);
    (canvas.pixmap, canvas.clipped, canvas.shortened)
}

fn save(pixmap: &tiny_skia::Pixmap, path: &Path) -> Result<(), String> {
    let temporary = path.with_extension("png.new");
    pixmap.save_png(&temporary).map_err(|error| format!("{}: {error}", temporary.display()))?;
    std::fs::rename(&temporary, path).map_err(|error| format!("{}: {error}", path.display()))
}

fn sample() -> Facts {
    Facts {
        name: "WallView A1B2".into(),
        version: "2026.12.1".into(),
        language: None,
        wifi_configured: true,
        wifi_connected: true,
        ssid: Some("HomeNet".into()),
        signal_dbm: Some(-58),
        address: Some("192.0.2.41".into()),
        in_range: [("HomeNet", -52), ("HomeNet-Guest", -60), ("Novak 2.4G", -71), ("Office-Secure", -80)]
            .into_iter()
            .map(|(ssid, dbm)| Network { ssid: ssid.into(), signal_dbm: Some(dbm) })
            .collect(),
        api_key: true,
        home_assistant_connected: true,
        time_synchronized: true,
        zone: Some("CET-1CEST,M3.5.0,M10.5.0/3".into()),
        display_on: true,
        sleep: screen::Sleep::None,
        dark_room: false,
        update_state: "good".into(),
        overheating: false,
        storage_problem: false,
        signed_in: Some(true),
        browser_page: None,
        browser_failing: false,
        browser_stalled: false,
        browser_certificate: false,
    }
}

const LONGEST_SSID: &str = "Vodafone-Homebox-ABCD1234-Guests";
const LONGEST_SPACED_SSID: &str = "Síť Novákových přízemí 5G";
const LONG_PANEL_NAME: &str = "WallView Obývací pokoj v podkroví";
const LONG_VALUE_FIXTURES: [&str; 11] = [
    "boot-wifi-longest-name",
    "boot-wifi-longest-spaced-name",
    "offline-wifi-longest-spaced-name",
    "offline-wifi-clock-longest-name",
    "offline-wifi-clock-longest-spaced-name",
    "setup-home-assistant-longest-name",
    "setup-home-assistant-long-panel-name",
    "setup-dashboard-long-panel-name",
    "info-longest-name",
    "info-long-panel-name",
    "info-longest-version",
];

fn fixtures() -> Vec<(&'static str, Kind, Facts, Option<LocalTime>)> {
    let facts = sample();
    let time = Some(LocalTime { hour: 14, minute: 27, weekday: 0, day: 1, month: 11 });
    let long_names = [("Vodafone-ABCD1234", -48), ("HomeNet", -55), ("Novak 2.4G", -71)]
        .into_iter()
        .map(|(ssid, dbm)| Network { ssid: ssid.into(), signal_dbm: Some(dbm) })
        .collect();
    let too_long_names =
        [("Vodafone-Homebox-ABCD1234-Guest", -50), ("Telekom-FRITZ-Box-7590-XY-5GHz", -62), ("Office-Secure-Second-Floor-East", -75)]
            .into_iter()
            .map(|(ssid, dbm)| Network { ssid: ssid.into(), signal_dbm: Some(dbm) })
            .collect();
    let wifi_lost = Facts { wifi_connected: false, signal_dbm: None, address: None, ..facts.clone() };
    vec![
        ("boot-wifi", Kind::Boot, Facts { home_assistant_connected: false, ..wifi_lost.clone() }, None),
        (
            "boot-wifi-long-name",
            Kind::Boot,
            Facts { ssid: Some("Office-Secure".into()), home_assistant_connected: false, ..wifi_lost.clone() },
            None,
        ),
        (
            "boot-wifi-medium-name",
            Kind::Boot,
            Facts { ssid: Some("Novak 2.4G".into()), home_assistant_connected: false, ..wifi_lost.clone() },
            None,
        ),
        ("boot-home-assistant", Kind::Boot, Facts { home_assistant_connected: false, ..facts.clone() }, None),
        ("setup-wifi", Kind::Setup, Facts { wifi_configured: false, api_key: false, ..wifi_lost.clone() }, None),
        (
            "setup-wifi-long-name",
            Kind::Setup,
            Facts { wifi_configured: false, api_key: false, in_range: long_names, ..wifi_lost.clone() },
            None,
        ),
        (
            "setup-wifi-too-long-names",
            Kind::Setup,
            Facts { wifi_configured: false, api_key: false, in_range: too_long_names, ..wifi_lost.clone() },
            None,
        ),
        ("setup-home-assistant", Kind::Setup, Facts { api_key: false, ..facts.clone() }, None),
        ("setup-dashboard", Kind::Setup, Facts { signed_in: Some(false), ..facts.clone() }, None),
        ("offline-home-assistant", Kind::Offline, Facts { home_assistant_connected: false, ..facts.clone() }, time),
        ("offline-no-time", Kind::Offline, Facts { home_assistant_connected: false, ..facts.clone() }, None),
        ("offline-wifi", Kind::Offline, wifi_lost.clone(), None),
        ("offline-wifi-clock", Kind::Offline, Facts { ssid: Some("Office-Secure".into()), ..wifi_lost.clone() }, time),
        ("info", Kind::Info, facts.clone(), None),
        ("info-overheating", Kind::Info, Facts { overheating: true, update_state: "rolled back".into(), ..facts.clone() }, None),
        ("info-wifi-lost", Kind::Info, Facts { home_assistant_connected: false, ..wifi_lost.clone() }, None),
        ("info-overheating-wrapped", Kind::Info, Facts { overheating: true, ..facts.clone() }, None),
        (
            "info-long-values",
            Kind::Info,
            Facts {
                storage_problem: true,
                ssid: Some("Vodafone-ABCD1234".into()),
                signal_dbm: Some(-80),
                version: "2026.12.10.dev3".into(),
                update_state: "failed".into(),
                ..facts.clone()
            },
            None,
        ),
        (
            "boot-wifi-longest-name",
            Kind::Boot,
            Facts { ssid: Some(LONGEST_SSID.into()), home_assistant_connected: false, ..wifi_lost.clone() },
            None,
        ),
        ("offline-wifi-longest-spaced-name", Kind::Offline, Facts { ssid: Some(LONGEST_SPACED_SSID.into()), ..wifi_lost.clone() }, None),
        ("offline-wifi-clock-longest-name", Kind::Offline, Facts { ssid: Some(LONGEST_SSID.into()), ..wifi_lost.clone() }, time),
        (
            "setup-home-assistant-longest-name",
            Kind::Setup,
            Facts { api_key: false, ssid: Some(LONGEST_SSID.into()), ..facts.clone() },
            None,
        ),
        ("info-longest-name", Kind::Info, Facts { ssid: Some(LONGEST_SSID.into()), signal_dbm: Some(-80), ..facts.clone() }, None),
        (
            "info-longest-spaced-name",
            Kind::Info,
            Facts { ssid: Some(LONGEST_SPACED_SSID.into()), signal_dbm: Some(-80), ..facts.clone() },
            None,
        ),
        (
            "setup-dashboard-long-panel-name",
            Kind::Setup,
            Facts { name: LONG_PANEL_NAME.into(), signed_in: Some(false), ..facts.clone() },
            None,
        ),
        ("info-long-panel-name", Kind::Info, Facts { name: LONG_PANEL_NAME.into(), ..facts.clone() }, None),
        (
            "boot-wifi-longest-spaced-name",
            Kind::Boot,
            Facts { ssid: Some(LONGEST_SPACED_SSID.into()), home_assistant_connected: false, ..wifi_lost.clone() },
            None,
        ),
        (
            "offline-wifi-clock-longest-spaced-name",
            Kind::Offline,
            Facts { ssid: Some(LONGEST_SPACED_SSID.into()), ..wifi_lost.clone() },
            time,
        ),
        (
            "setup-home-assistant-long-panel-name",
            Kind::Setup,
            Facts { api_key: false, name: LONG_PANEL_NAME.into(), ..facts.clone() },
            None,
        ),
        (
            "info-long-address-and-version",
            Kind::Info,
            Facts {
                address: Some("2001:0db8:85a3:1234:5678:8a2e:0370:7334".into()),
                version: "2026.12.10.dev128+g9faef2e".into(),
                ..facts.clone()
            },
            None,
        ),
        (
            "info-longest-version",
            Kind::Info,
            Facts { version: "2026.12.10.dev128+g9faef2e.d20261207.dirty.build.host.local".into(), ..facts.clone() },
            None,
        ),
        ("info-compressed-address", Kind::Info, Facts { address: Some("2a02:2001:2001:2001:c0::1".into()), ..facts.clone() }, None),
        ("signed-out", Kind::SignedOut { help: false }, Facts { browser_page: Some("authorize".into()), ..facts.clone() }, None),
        ("signed-out-help", Kind::SignedOut { help: true }, Facts { browser_page: Some("authorize".into()), ..facts.clone() }, None),
        ("dashboard-problem", Kind::DashboardProblem, Facts { browser_page: Some("error".into()), ..facts.clone() }, None),
        (
            "dashboard-problem-certificate",
            Kind::DashboardProblem,
            Facts { browser_page: Some("error".into()), browser_certificate: true, ..facts.clone() },
            None,
        ),
        ("dashboard-problem-browser", Kind::DashboardProblem, Facts { browser_failing: true, ..facts.clone() }, None),
        (
            "dashboard-problem-no-answer",
            Kind::DashboardProblem,
            Facts { browser_page: Some("error".into()), home_assistant_connected: false, ..facts.clone() },
            None,
        ),
        ("screensaver", Kind::Clock { night: false }, facts.clone(), time),
        ("screensaver-night", Kind::Clock { night: true }, facts.clone(), time),
        (
            "screensaver-morning-long-date",
            Kind::Clock { night: false },
            facts.clone(),
            Some(LocalTime { hour: 10, minute: 8, weekday: 3, day: 30, month: 10 }),
        ),
        (
            "screensaver-night-long-date",
            Kind::Clock { night: true },
            facts.clone(),
            Some(LocalTime { hour: 0, minute: 0, weekday: 2, day: 30, month: 8 }),
        ),
    ]
}

fn render_all(fonts: &Path, output: &Path) -> Result<(), String> {
    let fonts = Fonts::load(fonts).map_err(|error| format!("fonts: {error}"))?;
    let mut problems = Vec::new();
    let mut unused: Vec<&str> = LONG_VALUE_FIXTURES.to_vec();
    for language in Language::all() {
        let directory = output.join(language.code());
        std::fs::create_dir_all(&directory).map_err(|error| format!("{}: {error}", directory.display()))?;
        let voice =
            voice_screen::fixtures(language.code()).into_iter().map(|(name, kind, overlay, time)| (name, kind, sample(), time, overlay));
        let others = fixtures().into_iter().map(|(name, kind, facts, time)| (name, kind, facts, time, Overlay::NONE));
        for (name, kind, facts, time, overlay) in others.chain(voice) {
            let view = View { kind, facts: &facts, strings: language.strings(), time, overlay: &overlay };
            let (pixmap, clipped, shortened) = draw(&fonts, &view);
            save(&pixmap, &directory.join(format!("{name}.png")))?;
            let at = |text: String, kind: &str| format!("{}/{name}: {kind}: {text}", language.code());
            problems.extend(clipped.into_iter().map(|text| at(text, "clipped")));
            if !shortened.is_empty() {
                unused.retain(|listed| *listed != name);
            }
            if !LONG_VALUE_FIXTURES.contains(&name) {
                problems.extend(shortened.into_iter().map(|text| at(text, "shortened")));
            }
        }
        save(&black(), &directory.join("display-off.png"))?;
    }
    problems.extend(unused.into_iter().map(|name| format!("{name}: listed as a long-value fixture but shortens nothing")));
    if problems.is_empty() {
        return Ok(());
    }
    Err(format!("text that does not fit:\n{}", problems.join("\n")))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Surface {
    Nothing,
    Black,
    Frame(Kind),
}

fn surface(screen: Screen, situation: &Situation, time: Option<LocalTime>, dark_room: bool) -> Surface {
    match screen {
        Screen::Screensaver if time.is_some() => Surface::Frame(Kind::Clock { night: dark_room }),
        Screen::Screensaver | Screen::DisplayOff => Surface::Black,
        other => kind(other, situation).map_or(Surface::Nothing, Surface::Frame),
    }
}

fn black() -> tiny_skia::Pixmap {
    let mut pixmap = tiny_skia::Pixmap::new(paint::SIZE, paint::SIZE).expect("a valid size");
    pixmap.fill(tiny_skia::Color::BLACK);
    pixmap
}

fn kind(screen: Screen, situation: &Situation) -> Option<Kind> {
    match screen {
        Screen::Boot => Some(Kind::Boot),
        Screen::Setup => Some(Kind::Setup),
        Screen::Offline => Some(Kind::Offline),
        Screen::Info => Some(Kind::Info),
        Screen::SignedOut => Some(Kind::SignedOut { help: situation.signed_out_help }),
        Screen::DashboardProblem => Some(Kind::DashboardProblem),
        Screen::Voice => Some(Kind::Voice),
        _ => None,
    }
}

extern "C" {
    fn tzset();
}

fn local_time(zone: &str) -> Option<LocalTime> {
    std::env::set_var("TZ", zone);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        tzset();
        let now = libc::time(std::ptr::null_mut());
        if libc::localtime_r(&now, &mut tm).is_null() {
            return None;
        }
    }
    Some(LocalTime {
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        weekday: ((tm.tm_wday + 6) % 7) as usize,
        day: tm.tm_mday as u32,
        month: tm.tm_mon as usize,
    })
}

type Shown = (Screen, Surface, Facts, Option<(u32, u32, u32)>);

fn until_next_minute() -> Duration {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Duration::from_secs(60) - Duration::from_millis((now.as_millis() % 60_000) as u64)
}

fn follow(fonts: &Path, socket: &Path, png: &Path, language: Language) -> Result<(), String> {
    let fonts = Fonts::load(fonts).map_err(|error| format!("fonts: {error}"))?;
    let stream = UnixStream::connect(socket).map_err(|error| format!("{}: {error}", socket.display()))?;
    let mut reader = BufReader::new(stream);
    let mut tracker = Tracker::default();
    let mut facts: Option<Facts> = None;
    let mut shown: Option<Shown> = None;
    let mut line = String::new();
    loop {
        let grace = tracker.next_change(Instant::now()).unwrap_or(Duration::MAX);
        let wait = grace.min(until_next_minute()) + Duration::from_millis(100);
        reader.get_ref().set_read_timeout(Some(wait)).map_err(|error| error.to_string())?;
        match reader.read_line(&mut line) {
            Ok(0) => return Err("the agent closed the socket".into()),
            Ok(_) => {
                if let Some(new) = Facts::parse(&line) {
                    facts = Some(new);
                }
                line.clear();
            }
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(error) => return Err(error.to_string()),
        }
        let Some(current) = &facts else {
            continue;
        };
        let situation = tracker.situation(current, Instant::now());
        let screen = screen::service_screen(&situation);
        let time = current.zone.as_deref().filter(|_| current.time_synchronized).and_then(local_time);
        let surface = surface(screen, &situation, time, current.dark_room);
        let minute = time.as_ref().map(|time| (time.day, time.hour, time.minute));
        if shown.as_ref().is_some_and(|(screen_shown, surface_shown, facts_shown, minute_shown)| {
            *screen_shown == screen && *surface_shown == surface && facts_shown == current && *minute_shown == minute
        }) {
            continue;
        }
        if shown.as_ref().is_none_or(|(screen_shown, ..)| *screen_shown != screen) {
            eprintln!("wallview-ui: screen {}", screen.name());
        }
        match surface {
            Surface::Frame(kind) => {
                let view = View { kind, facts: current, strings: current.language(language).strings(), time, overlay: &Overlay::NONE };
                save(&draw(&fonts, &view).0, png)?;
            }
            Surface::Black => save(&black(), png)?,
            Surface::Nothing => {}
        }
        shown = Some((screen, surface, current.clone(), minute));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_out_turns_to_its_help_with_the_situation() {
        let waiting = Situation { signed_out: true, ..Situation::default() };
        assert_eq!(kind(Screen::SignedOut, &waiting), Some(Kind::SignedOut { help: false }));
        let help = Situation { signed_out_help: true, ..waiting };
        assert_eq!(kind(Screen::SignedOut, &help), Some(Kind::SignedOut { help: true }));
        assert_eq!(kind(Screen::DashboardProblem, &waiting), Some(Kind::DashboardProblem));
        assert_eq!(kind(Screen::Dashboard, &waiting), None);
    }

    #[test]
    fn sleep_screens_draw_the_clock_only_with_the_time() {
        let situation = Situation::default();
        let time = Some(LocalTime { hour: 21, minute: 43, weekday: 4, day: 11, month: 11 });
        assert_eq!(surface(Screen::Screensaver, &situation, time, false), Surface::Frame(Kind::Clock { night: false }));
        assert_eq!(surface(Screen::Screensaver, &situation, time, true), Surface::Frame(Kind::Clock { night: true }));
        assert_eq!(surface(Screen::Screensaver, &situation, None, true), Surface::Black);
        assert_eq!(surface(Screen::DisplayOff, &situation, time, false), Surface::Black);
        assert_eq!(surface(Screen::Dashboard, &situation, time, false), Surface::Nothing);
        assert_eq!(surface(Screen::Offline, &situation, time, false), Surface::Frame(Kind::Offline));
    }

    #[test]
    fn every_long_value_fixture_exists() {
        let names: Vec<&str> = fixtures().into_iter().map(|(name, ..)| name).collect();
        let missing: Vec<&&str> = LONG_VALUE_FIXTURES.iter().filter(|name| !names.contains(name)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}
