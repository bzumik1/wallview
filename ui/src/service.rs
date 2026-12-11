use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::facts::{Facts, Tracker};
use crate::fade::Hide;
use crate::screen::{self, Screen};
use crate::screens::{Kind, View};
use crate::strings::Language;
use crate::text::Fonts;
use crate::touch::{Action, Touches};
use crate::wayland::{copy_pixmap, Event, Presenter};
use crate::Surface;

const MAX_LINE: usize = 64 * 1024;
const RECONNECT_FIRST: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_secs(1);
const HEARTBEAT_EVERY: Duration = Duration::from_secs(5);
const HEARTBEAT_MIN: Duration = Duration::from_secs(1);
const AGENT_SILENCE: Duration = Duration::from_secs(60);
const MINUTE_LATE: Duration = Duration::from_millis(20);

pub struct Options {
    pub fonts: PathBuf,
    pub socket: PathBuf,
    pub heartbeat: PathBuf,
    pub language: Language,
}

fn log(message: impl std::fmt::Display) {
    eprintln!("wallview-ui: {message}");
}

struct Agent {
    path: PathBuf,
    stream: Option<UnixStream>,
    buffer: Vec<u8>,
    outgoing: Vec<u8>,
    reported: Option<Screen>,
    next_attempt: Instant,
    delay: Duration,
    failed_once: bool,
}

pub fn screen_message(screen: Screen) -> String {
    serde_json::json!({"type": "screen", "name": screen.name()}).to_string()
}

pub fn wake_message() -> String {
    serde_json::json!({"type": "wake"}).to_string()
}

impl Agent {
    fn new(path: PathBuf, now: Instant) -> Agent {
        Agent {
            path,
            stream: None,
            buffer: Vec::new(),
            outgoing: Vec::new(),
            reported: None,
            next_attempt: now,
            delay: RECONNECT_FIRST,
            failed_once: false,
        }
    }

    fn report(&mut self, screen: Screen, now: Instant) {
        if self.stream.is_some() && self.reported != Some(screen) {
            self.reported = Some(screen);
            self.send(&screen_message(screen), now);
        }
    }

    fn send(&mut self, line: &str, now: Instant) {
        if self.stream.is_none() {
            return;
        }
        self.outgoing.extend_from_slice(line.as_bytes());
        self.outgoing.push(b'\n');
        self.flush(now);
    }

    fn flush(&mut self, now: Instant) {
        let Some(stream) = &mut self.stream else {
            return;
        };
        let problem = loop {
            if self.outgoing.is_empty() {
                break None;
            }
            match stream.write(&self.outgoing) {
                Ok(0) => break Some("the agent stopped reading".to_string()),
                Ok(count) => {
                    self.outgoing.drain(..count);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break None,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => break Some(error.to_string()),
            }
        };
        if let Some(reason) = problem {
            self.lost(reason, now);
        } else if self.outgoing.len() > MAX_LINE {
            self.lost(format!("more than {MAX_LINE} bytes wait to be sent"), now);
        }
    }

    fn connect(&mut self, now: Instant) {
        if self.stream.is_some() || now < self.next_attempt {
            return;
        }
        match UnixStream::connect(&self.path).and_then(|stream| stream.set_nonblocking(true).map(|()| stream)) {
            Ok(stream) => {
                log(format!("connected to {}", self.path.display()));
                self.stream = Some(stream);
                self.buffer.clear();
                self.outgoing.clear();
                self.reported = None;
                self.delay = RECONNECT_FIRST;
                self.failed_once = false;
            }
            Err(error) => {
                if !self.failed_once {
                    log(format!("{}: {error}, retrying", self.path.display()));
                    self.failed_once = true;
                }
                self.next_attempt = now + self.delay;
                self.delay = (self.delay * 2).min(RECONNECT_MAX);
            }
        }
    }

    fn lost(&mut self, reason: impl std::fmt::Display, now: Instant) {
        log(format!("agent connection lost: {reason}"));
        self.stream = None;
        self.buffer.clear();
        self.outgoing.clear();
        self.reported = None;
        self.next_attempt = now + RECONNECT_FIRST;
        self.delay = RECONNECT_FIRST;
    }

    fn fd(&self) -> Option<i32> {
        self.stream.as_ref().map(|stream| stream.as_raw_fd())
    }

    fn read(&mut self, now: Instant) -> Vec<String> {
        let mut lines = Vec::new();
        let Some(stream) = &mut self.stream else {
            return lines;
        };
        let mut chunk = [0u8; 8192];
        let problem = loop {
            match stream.read(&mut chunk) {
                Ok(0) => break Some("closed by the agent".to_string()),
                Ok(count) => self.buffer.extend_from_slice(&chunk[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break None,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => break Some(error.to_string()),
            }
        };
        let (complete, rest) = split_lines(std::mem::take(&mut self.buffer));
        lines.extend(complete);
        self.buffer = rest;
        if let Some(reason) = problem {
            self.lost(reason, now);
        } else if self.buffer.len() > MAX_LINE {
            self.lost(format!("a line longer than {MAX_LINE} bytes"), now);
        }
        lines
    }
}

fn split_lines(buffer: Vec<u8>) -> (Vec<String>, Vec<u8>) {
    let Some(last) = buffer.iter().rposition(|byte| *byte == b'\n') else {
        return (Vec::new(), buffer);
    };
    let lines = buffer[..last]
        .split(|byte| *byte == b'\n')
        .filter(|line| line.len() <= MAX_LINE)
        .map(|line| String::from_utf8_lossy(line).into_owned())
        .collect();
    (lines, buffer[last + 1..].to_vec())
}

struct Heartbeat {
    path: PathBuf,
    written: Option<(Instant, String)>,
}

impl Heartbeat {
    fn write(&mut self, now: Instant, text: String) {
        if let Some((at, last)) = &self.written {
            let age = now.saturating_duration_since(*at);
            if age < HEARTBEAT_MIN || (age < HEARTBEAT_EVERY && *last == text) {
                return;
            }
        }
        if let Err(error) = write_atomic(&self.path, &format!("{} {text}\n", boot_seconds())) {
            log(format!("{}: {error}", self.path.display()));
        }
        self.written = Some((now, text));
    }

    fn due(&self, now: Instant) -> Duration {
        self.written.as_ref().map_or(Duration::ZERO, |(at, _)| HEARTBEAT_EVERY.saturating_sub(now.saturating_duration_since(*at)))
    }
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&temporary)?;
    file.write_all(text.as_bytes())?;
    fs::rename(&temporary, path)
}

fn boot_seconds() -> i64 {
    let mut now: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) };
    now.tv_sec as i64
}

pub fn heartbeat_text(pid: u32, screen: Screen, wayland: bool, pending: Option<Duration>) -> String {
    let pending = pending.map_or_else(|| "-".to_string(), |age| age.as_millis().to_string());
    format!("{pid} {} software {} {pending}", screen.name(), u8::from(wayland))
}

#[derive(Clone, PartialEq)]
enum Drawn {
    Frame(Kind, Box<Facts>, Option<(u32, u32, u32)>),
    Black,
}

enum Pending {
    Frame(tiny_skia::Pixmap),
    Solid { level: usize, opaque: bool },
}

struct Shown {
    screen: Screen,
    drawn: Drawn,
}

fn agent_silent(heard: Instant, now: Instant) -> bool {
    now.saturating_duration_since(heard) >= AGENT_SILENCE
}

fn drawn(kind: Kind, facts: &Facts, minute: Option<(u32, u32, u32)>) -> Drawn {
    match kind {
        Kind::Clock { .. } => Drawn::Frame(kind, Box::default(), minute),
        _ => Drawn::Frame(kind, Box::new(facts.clone()), minute),
    }
}

fn show(presenter: &mut Presenter, screen: Screen) -> Result<bool, String> {
    if presenter.mapped() {
        return Ok(false);
    }
    presenter.map()?;
    match presenter.configured_size() {
        Some((width, height)) if (width, height) != (0, 0) && (width, height) != (crate::wayland::WIDTH, crate::wayland::HEIGHT) => {
            log(format!("screen {} shown, scaled to {width}x{height}", screen.name()))
        }
        _ => log(format!("screen {} shown", screen.name())),
    }
    Ok(true)
}

pub fn run(options: Options) -> Result<(), String> {
    let fonts = Fonts::load(&options.fonts).map_err(|error| format!("fonts: {error}"))?;
    std::thread::spawn(crate::screens::prepare);
    let mut presenter = Presenter::connect()?;
    log(format!("connected to the compositor, {} globals", presenter.globals.len()));
    let mut clock_checked = false;
    let start = Instant::now();
    let mut agent = Agent::new(options.socket.clone(), start);
    let mut heartbeat = Heartbeat { path: options.heartbeat.clone(), written: None };
    let mut tracker = Tracker::default();
    let mut touches = Touches::default();
    let mut facts: Option<Facts> = None;
    let mut shown: Option<Shown> = None;
    let mut pending: Option<Pending> = None;
    let mut hide: Option<(Hide, usize)> = None;
    let mut committed_at: Option<Instant> = None;
    let mut heard = start;
    let mut silent = false;
    loop {
        let now = Instant::now();
        agent.connect(now);
        if agent.stream.is_some() && facts.is_some() {
            heard = now;
        }
        if agent_silent(heard, now) != silent {
            silent = !silent;
            log(if silent { "no state from the agent for 60 s, the surface gives way to the browser" } else { "agent state is back" });
        }
        let current = facts.clone().unwrap_or_default();
        let situation = facts.as_ref().map(|current| tracker.situation(current, now)).unwrap_or_default();
        let screen = match &facts {
            _ if silent => Screen::Dashboard,
            Some(_) => screen::service_screen(&situation),
            None => Screen::Boot,
        };
        agent.report(screen, now);
        let time = current.zone.as_deref().filter(|_| current.time_synchronized).and_then(crate::local_time);
        let minute = time.as_ref().map(|time| (time.day, time.hour, time.minute));
        let wanted = match crate::surface(screen, &situation, time, current.dark_room) {
            Surface::Frame(kind) => Some(drawn(kind, &current, minute)),
            Surface::Black => Some(Drawn::Black),
            Surface::Nothing => None,
        };
        match wanted {
            Some(wanted) => {
                if show(&mut presenter, screen)? {
                    shown = None;
                }
                if hide.take().is_some() {
                    log(format!("screen {}, the fade stops", screen.name()));
                    shown = None;
                }
                if shown.as_ref().is_none_or(|shown| shown.drawn != wanted) {
                    if shown.as_ref().is_some_and(|shown| shown.screen != screen) {
                        log(format!("screen {}", screen.name()));
                    }
                    pending = Some(match &wanted {
                        Drawn::Frame(kind, ..) => {
                            let view = View { kind: *kind, facts: &current, strings: options.language.strings(), time };
                            Pending::Frame(crate::draw(&fonts, &view).0)
                        }
                        Drawn::Black => Pending::Solid { level: 0, opaque: true },
                    });
                    shown = Some(Shown { screen, drawn: wanted });
                }
            }
            None if presenter.mapped() => {
                let asleep = shown.as_ref().is_some_and(|shown| shown.screen.asleep());
                if hide.is_none() && asleep {
                    log(format!("screen {}, the surface uncovers the browser and fades", screen.name()));
                    hide = Some((Hide::start(now), 0));
                    pending = Some(Pending::Solid { level: 0, opaque: false });
                }
                shown = None;
                match hide.map(|(fade, level)| (fade.level(now), level)) {
                    Some((Some(level), at)) => {
                        if level != at {
                            hide = hide.map(|(fade, _)| (fade, level));
                            pending = Some(Pending::Solid { level, opaque: false });
                        }
                    }
                    _ => {
                        presenter.unmap()?;
                        log(format!("screen {}, surface removed", screen.name()));
                        hide = None;
                        pending = None;
                        committed_at = None;
                    }
                }
            }
            None => {
                shown = None;
                pending = None;
                committed_at = None;
            }
        }
        if let Some(next) = &pending {
            if presenter.has_feedback() {
                committed_at.get_or_insert(now);
            }
            let presented = match next {
                Pending::Frame(pixmap) => presenter.present(|target| copy_pixmap(pixmap, target), true)?,
                Pending::Solid { level, opaque } => presenter.present_solid(*level, *opaque)?,
            };
            if presented {
                pending = None;
            }
        }
        agent.flush(now);
        heartbeat.write(now, heartbeat_text(std::process::id(), screen, true, committed_at.map(|at| now.saturating_duration_since(at))));
        let mut timeout = TICK.min(heartbeat.due(now)).max(Duration::from_millis(10));
        if let Some(grace) = tracker.next_change(now) {
            timeout = timeout.min(grace + Duration::from_millis(50));
        }
        if agent.stream.is_none() {
            timeout = timeout.min(agent.next_attempt.saturating_duration_since(now));
        }
        if shown.as_ref().is_some_and(|shown| matches!(shown.drawn, Drawn::Frame(Kind::Clock { .. }, ..))) {
            timeout = timeout.min(crate::until_next_minute() + MINUTE_LATE);
        }
        if let Some((fade, _)) = &hide {
            timeout = timeout.min(fade.next_change(now));
        }
        let (events, agent_ready) = presenter.wait_with(timeout, agent.fd())?;
        if !clock_checked && presenter.mapped() {
            clock_checked = true;
            if !presenter.clock_monotonic() {
                log("the presentation clock is not CLOCK_MONOTONIC, presentation times are ignored");
            }
        }
        let asleep = screen.asleep() && presenter.mapped() && hide.is_none();
        let mut woken = false;
        for event in events {
            match event {
                Event::Presented(_) | Event::Discarded => committed_at = None,
                Event::Closed => log("the compositor asked to close the surface, ignored"),
                Event::Touch(contact) => woken |= touches.handle(contact, asleep) == Some(Action::Wake),
                _ => {}
            }
        }
        if woken {
            log(format!("touch on screen {}, waking", screen.name()));
            agent.send(&wake_message(), Instant::now());
        }
        if agent_ready {
            for line in agent.read(Instant::now()) {
                if let Some(new) = Facts::parse(&line) {
                    facts = Some(new);
                    heard = Instant::now();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{service_screen, Situation, Sleep};

    #[test]
    fn splits_complete_lines_and_keeps_the_rest() {
        let (lines, rest) = split_lines(b"one\ntwo\nthr".to_vec());
        assert_eq!(lines, vec!["one".to_string(), "two".to_string()]);
        assert_eq!(rest, b"thr".to_vec());
        let (lines, rest) = split_lines(b"partial".to_vec());
        assert!(lines.is_empty());
        assert_eq!(rest, b"partial".to_vec());
    }

    #[test]
    fn drops_lines_over_the_cap() {
        let mut buffer = vec![b'x'; MAX_LINE + 1];
        buffer.extend_from_slice(b"\nok\n");
        let (lines, rest) = split_lines(buffer);
        assert_eq!(lines, vec!["ok".to_string()]);
        assert!(rest.is_empty());
    }

    #[test]
    fn a_page_that_may_win_over_setup_does() {
        let setup = Situation { setup: true, dashboard_loaded: true, ..Situation::default() };
        assert_eq!(service_screen(&setup), Screen::Setup);
        assert_eq!(service_screen(&Situation { page_over_setup: true, ..setup }), Screen::Dashboard);
        assert_eq!(service_screen(&Situation { dashboard_problem: true, ..setup }), Screen::Setup);
        assert_eq!(service_screen(&Situation { dashboard_problem: true, page_over_setup: true, ..setup }), Screen::DashboardProblem);
        assert_eq!(service_screen(&Situation { sleep: Sleep::Off, page_over_setup: true, ..setup }), Screen::DisplayOff);
    }

    #[test]
    fn setup_step_three_keeps_the_login_page_covered() {
        let step_three = Facts {
            wifi_configured: true,
            wifi_connected: true,
            api_key: true,
            home_assistant_connected: true,
            signed_in: Some(false),
            display_on: true,
            ..Facts::default()
        };
        let screen = |facts: &Facts| service_screen(&Tracker::default().situation(facts, Instant::now()));
        for page in ["authorize", "hand-over", "local"] {
            assert_eq!(screen(&Facts { browser_page: Some(page.into()), ..step_three.clone() }), Screen::Setup, "{page}");
        }
        assert_eq!(screen(&Facts { browser_page: Some("dashboard".into()), ..step_three.clone() }), Screen::Dashboard);
        assert_eq!(screen(&Facts { browser_page: Some("error".into()), ..step_three.clone() }), Screen::DashboardProblem);
        let no_key = Facts { api_key: false, browser_page: Some("authorize".into()), ..step_three };
        assert_eq!(screen(&no_key), Screen::Setup);
        assert_eq!(screen(&Facts { browser_page: Some("dashboard".into()), ..no_key }), Screen::Dashboard);
    }

    #[test]
    fn the_agent_counts_as_silent_after_a_minute() {
        let start = Instant::now();
        assert!(!agent_silent(start, start + AGENT_SILENCE - Duration::from_secs(1)));
        assert!(agent_silent(start, start + AGENT_SILENCE));
    }

    #[test]
    fn heartbeat_names_screen_presenter_and_pending_frame() {
        assert_eq!(heartbeat_text(42, Screen::Boot, true, None), "42 boot software 1 -");
        assert_eq!(heartbeat_text(42, Screen::Dashboard, true, Some(Duration::from_millis(250))), "42 dashboard software 1 250");
    }

    fn received(server: &mut UnixStream) -> Vec<String> {
        std::thread::sleep(Duration::from_millis(50));
        server.set_nonblocking(true).unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(count @ 1..) = server.read(&mut chunk) {
            bytes.extend_from_slice(&chunk[..count]);
        }
        String::from_utf8(bytes).unwrap().lines().map(str::to_string).collect()
    }

    #[test]
    fn reports_each_screen_once_per_connection_and_sends_wake() {
        let directory = std::env::temp_dir().join(format!("wallview-ui-report-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("ui.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let start = Instant::now();
        let mut agent = Agent::new(path.clone(), start);
        agent.report(Screen::Boot, start);
        agent.connect(start);
        let (mut server, _) = listener.accept().unwrap();
        agent.report(Screen::Dashboard, start);
        agent.report(Screen::Dashboard, start);
        agent.report(Screen::Screensaver, start);
        agent.send(&wake_message(), start);
        agent.report(Screen::DisplayOff, start);
        assert_eq!(
            received(&mut server),
            vec![
                r#"{"name":"dashboard","type":"screen"}"#,
                r#"{"name":"screensaver","type":"screen"}"#,
                r#"{"type":"wake"}"#,
                r#"{"name":"display-off","type":"screen"}"#
            ]
        );
        drop(server);
        std::thread::sleep(Duration::from_millis(50));
        agent.read(start);
        assert!(agent.stream.is_none());
        agent.connect(start + RECONNECT_FIRST);
        let (mut server, _) = listener.accept().unwrap();
        agent.report(Screen::DisplayOff, start + RECONNECT_FIRST);
        assert_eq!(received(&mut server), vec![r#"{"name":"display-off","type":"screen"}"#]);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn reconnects_after_the_agent_goes_away() {
        let directory = std::env::temp_dir().join(format!("wallview-ui-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("ui.sock");
        let start = Instant::now();
        let mut agent = Agent::new(path.clone(), start);
        agent.connect(start);
        assert!(agent.stream.is_none());
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        agent.connect(start + RECONNECT_FIRST);
        assert!(agent.stream.is_some());
        let (mut server, _) = listener.accept().unwrap();
        server.write_all(b"{\"type\":\"state\"}\n").unwrap();
        drop(server);
        std::thread::sleep(Duration::from_millis(50));
        let lines = agent.read(start + RECONNECT_FIRST);
        assert_eq!(lines, vec!["{\"type\":\"state\"}".to_string()]);
        assert!(agent.stream.is_none());
        agent.connect(start + RECONNECT_FIRST * 2);
        assert!(agent.stream.is_some());
        fs::remove_dir_all(&directory).unwrap();
    }
}
