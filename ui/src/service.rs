use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::analog::Sweeper;
use crate::centre::Centre;
use crate::clock::ClockStyle;
use crate::facts::{Facts, Tracker};
use crate::fade::{Hide, Show};
use crate::indicator::{Contents, Indicator};
use crate::motion::Source;
use crate::plan::{self, Surface};
use crate::reported::Reported;
use crate::screen::{self, Screen, Sleep};
use crate::screens::{Kind, LocalTime, View};
use crate::stage::Stage;
use crate::strings::Language;
use crate::text::Fonts;
use crate::touch::{Action, Contact, Tap, Touches};
use crate::voice::{Message, Overlay, Voice};
use crate::voice_render::BUFFER_BYTES;
use crate::wayland::{self, copy_pixmap, missing_for_control_centre, Event, Presenter};

const MAX_LINE: usize = 64 * 1024;
const CONTROL_CENTRE: &str = "control-centre";
const RECONNECT_FIRST: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_secs(1);
const HEARTBEAT_EVERY: Duration = Duration::from_secs(5);
const HEARTBEAT_MIN: Duration = Duration::from_secs(1);
const AGENT_SILENCE: Duration = Duration::from_secs(60);
const MINUTE_LATE: Duration = Duration::from_millis(20);
const AGENT_STALL: Duration = Duration::from_secs(5);
const STUCK_TOUCH: Duration = Duration::from_secs(5);
const OWN_WAKE: Duration = Duration::from_secs(2);
const AFTER_LIFT: Duration = Duration::from_millis(250);
const SWEEP_EVERY: Duration = Duration::from_millis(50);
const SWEEP_BUSY_RETRY: Duration = Duration::from_millis(4);

pub struct Options {
    pub fonts: PathBuf,
    pub socket: PathBuf,
    pub heartbeat: PathBuf,
    pub language: Language,
    pub control_centre: bool,
}

fn log(message: impl std::fmt::Display) {
    eprintln!("wallview-ui: {message}");
}

struct Agent {
    path: PathBuf,
    stream: Option<UnixStream>,
    buffer: Vec<u8>,
    outgoing: Vec<u8>,
    reported: Option<&'static str>,
    stated: bool,
    stalled_since: Option<Instant>,
    next_attempt: Instant,
    delay: Duration,
    failed_once: bool,
    generation: u64,
}

pub fn levels_message(on: bool) -> String {
    serde_json::json!({"type": "voice_levels", "on": on}).to_string()
}

fn send_settings(centre: &mut Centre, agent: &mut Agent) {
    let messages = centre.take_messages();
    if agent.accepts_settings() {
        for message in messages {
            agent.send(&message.json(), Instant::now());
        }
    }
}

fn picture_of(wanted: Option<&Drawn>, mut render: impl FnMut(Kind, &Overlay) -> tiny_skia::Pixmap) -> Option<Vec<u8>> {
    match wanted? {
        Drawn::Frame(kind, _, _, overlay) => {
            let mut bytes = vec![0; BUFFER_BYTES];
            copy_pixmap(&render(*kind, overlay), 255, &mut bytes);
            Some(bytes)
        }
        Drawn::Black => Some([0, 0, 0, 255].repeat(BUFFER_BYTES / 4)),
    }
}

pub fn screen_message(name: &str) -> String {
    serde_json::json!({"type": "screen", "name": name}).to_string()
}

pub fn stop_message(run: u64) -> String {
    serde_json::json!({"type": "voice_stop", "run": run}).to_string()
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
            stated: false,
            stalled_since: None,
            next_attempt: now,
            delay: RECONNECT_FIRST,
            failed_once: false,
            generation: 0,
        }
    }

    fn report(&mut self, name: &'static str, now: Instant) {
        if self.stream.is_some() && self.stated && self.reported != Some(name) {
            self.reported = Some(name);
            self.send(&screen_message(name), now);
        }
    }

    fn accepts_settings(&self) -> bool {
        self.stream.is_some() && self.stated && self.reported == Some(CONTROL_CENTRE)
    }

    fn send(&mut self, line: &str, now: Instant) -> bool {
        if self.stream.is_none() {
            return false;
        }
        self.outgoing.extend_from_slice(line.as_bytes());
        self.outgoing.push(b'\n');
        self.flush(now);
        self.stream.is_some()
    }

    fn flush(&mut self, now: Instant) {
        let Some(stream) = &mut self.stream else {
            return;
        };
        let waiting = self.outgoing.len();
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
        if self.outgoing.is_empty() || self.outgoing.len() < waiting {
            self.stalled_since = None;
        } else {
            self.stalled_since.get_or_insert(now);
        }
        if let Some(reason) = problem {
            self.lost(reason, now);
        } else if self.outgoing.len() > MAX_LINE {
            self.lost(format!("more than {MAX_LINE} bytes wait to be sent"), now);
        } else if self.stalled_since.is_some_and(|since| now.saturating_duration_since(since) >= AGENT_STALL) {
            self.lost(format!("the agent has not read for {} s", AGENT_STALL.as_secs()), now);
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
                self.stated = false;
                self.stalled_since = None;
                self.delay = RECONNECT_FIRST;
                self.failed_once = false;
                self.generation += 1;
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
        self.generation += 1;
        self.stream = None;
        self.buffer.clear();
        self.outgoing.clear();
        self.reported = None;
        self.stated = false;
        self.stalled_since = None;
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
    Frame(Kind, Box<Facts>, Option<(u32, u32, u32)>, Overlay),
    Black,
}

enum Pending {
    Frame(tiny_skia::Pixmap),
    Black,
    Showing(u8),
    Fading(u8),
}

#[derive(Default)]
struct FadeTiming {
    steps: u32,
    longest_step: Duration,
    presented: u32,
    last_presented: Option<u64>,
    longest_gap: u64,
}

impl FadeTiming {
    fn stepped(&mut self, took: Duration) {
        self.steps += 1;
        self.longest_step = self.longest_step.max(took);
    }

    fn presented(&mut self, at: u64) {
        if let Some(last) = self.last_presented {
            self.longest_gap = self.longest_gap.max(at.saturating_sub(last));
        }
        self.last_presented = Some(at);
        self.presented += 1;
    }

    fn summary(&self) -> String {
        let gap = if self.presented > 1 {
            format!(", the longest gap between presented frames {} ms", self.longest_gap / 1_000_000)
        } else {
            String::new()
        };
        format!("{} fade steps, the longest {} ms, {} presented{gap}", self.steps, self.longest_step.as_millis(), self.presented)
    }
}

#[derive(Clone, Copy)]
struct Hiding {
    hide: Hide,
    alpha: Option<u8>,
    own_wake: bool,
    touching: bool,
    lifted: Option<Instant>,
}

impl Hiding {
    fn guarded(&self, now: Instant) -> bool {
        if self.own_wake {
            self.hide.alpha(now).is_some()
        } else {
            self.hide.guarding(now)
        }
    }

    fn touched(&mut self, held: bool, now: Instant) -> bool {
        let claimed = !self.own_wake && !held && self.hide.phase(now) == "hold";
        self.own_wake |= claimed;
        claimed
    }

    fn lift_pending(&self, now: Instant) -> Option<Duration> {
        self.lifted.map(|at| (at + AFTER_LIFT).saturating_duration_since(now)).filter(|left| !left.is_zero())
    }

    fn next_change(&self, now: Instant) -> Option<Duration> {
        let hide = self.hide.next_change(now).filter(|_| self.hide.alpha(now).is_some() || self.guarded(now));
        [hide, self.lift_pending(now)].into_iter().flatten().min()
    }
}

#[derive(Debug, PartialEq)]
enum Uncover {
    Fade(u8),
    Wait,
    Remove,
}

#[allow(clippy::too_many_arguments)]
fn uncover(
    hiding: &mut Option<Hiding>,
    asleep: bool,
    own_wake: bool,
    black: bool,
    from: u8,
    touching: bool,
    lifted: Option<Instant>,
    now: Instant,
) -> Uncover {
    if hiding.is_none() && asleep {
        *hiding = Some(Hiding { hide: Hide::start(now, black, from), alpha: None, own_wake, touching, lifted: None });
    }
    let Some(current) = hiding else {
        return Uncover::Remove;
    };
    if !touching {
        if current.touching {
            current.lifted = Some(now);
        }
        current.lifted = current.lifted.max(lifted);
    }
    current.touching = touching;
    let alpha = match current.hide.alpha(now) {
        Some(alpha) => alpha,
        None if touching || current.guarded(now) || current.lift_pending(now).is_some() => 0,
        None => {
            *hiding = None;
            return Uncover::Remove;
        }
    };
    if current.alpha == Some(alpha) {
        return Uncover::Wait;
    }
    current.alpha = Some(alpha);
    Uncover::Fade(alpha)
}

fn stuck(held: bool, last_touch: Option<Instant>, now: Instant) -> bool {
    held && last_touch.is_none_or(|at| now.saturating_duration_since(at) >= STUCK_TOUCH)
}

fn minute_clock() -> (u64, f32) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (now.as_secs() / 60, (now.as_millis() % 60_000) as f32 / 1000.0)
}

fn sweeps(drawn: &Drawn) -> bool {
    matches!(drawn, Drawn::Frame(Kind::Clock { night, style }, ..) if style.sweeps(*night))
}

fn surface_name(drawn: &Drawn) -> &'static str {
    match drawn {
        Drawn::Frame(Kind::Clock { night: false, style: ClockStyle::Digits }, ..) => "clock",
        Drawn::Frame(Kind::Clock { night: true, style: ClockStyle::Digits }, ..) => "night clock",
        Drawn::Frame(Kind::Clock { night: false, style: ClockStyle::Analog }, ..) => "analog clock",
        Drawn::Frame(Kind::Clock { night: true, style: ClockStyle::Analog }, ..) => "night analog clock",
        Drawn::Frame(Kind::Voice, ..) => "voice",
        Drawn::Frame(..) => "frame",
        Drawn::Black => "black",
    }
}

struct Shown {
    screen: Screen,
    drawn: Drawn,
}

fn agent_silent(heard: Instant, now: Instant) -> bool {
    now.saturating_duration_since(heard) >= AGENT_SILENCE
}

fn chosen_screen(stated: Option<Screen>, silent: bool) -> Screen {
    match stated {
        Some(screen) if screen.asleep() => screen,
        _ if silent => Screen::Dashboard,
        Some(screen) => screen,
        None => Screen::Boot,
    }
}

fn drawn(kind: Kind, facts: &Facts, minute: Option<(u32, u32, u32)>, overlay: &Overlay) -> Drawn {
    let language_only = || Box::new(Facts { language: facts.language.clone(), ..Facts::default() });
    match kind {
        Kind::Clock { .. } => Drawn::Frame(kind, language_only(), minute, overlay.over_clock()),
        Kind::Voice => Drawn::Frame(kind, language_only(), None, overlay.clone()),
        _ => Drawn::Frame(kind, Box::new(facts.clone()), minute, Overlay::NONE),
    }
}

fn contents_of(drawn: &Drawn) -> Contents {
    match drawn {
        Drawn::Frame(Kind::Voice | Kind::Clock { .. }, _, _, overlay) => Contents { speech: overlay.listening_run, badge: overlay.badge },
        _ => Contents::default(),
    }
}

fn monotonic_ms() -> u64 {
    crate::wayland::now_ns() / 1_000_000
}

fn uncovered(presenter: &mut Presenter, strip: bool, frame: crate::gesture::Frame) -> Result<(), String> {
    if strip {
        presenter.show_strip(frame)
    } else {
        presenter.unmap()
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
    let mut presenter = Presenter::connect(options.control_centre)?;
    log(format!("connected to the compositor, {} globals", presenter.globals.len()));
    let control_centre = options.control_centre && presenter.control_centre_available();
    if control_centre {
        log("the control centre is on");
    } else if options.control_centre {
        log(format!(
            "the control centre stays off: the compositor has no {}",
            missing_for_control_centre(&presenter.globals).unwrap_or("usable globals")
        ));
    }
    let mut centre = Centre::default();
    let mut clock_checked = false;
    let start = Instant::now();
    let mut agent = Agent::new(options.socket.clone(), start);
    let mut heartbeat = Heartbeat { path: options.heartbeat.clone(), written: None };
    let mut tracker = Tracker::default();
    let mut touches = Touches::default();
    let mut tap = Tap::default();
    let mut voice_since = 0;
    let mut facts: Option<Facts> = None;
    let mut shown: Option<Shown> = None;
    let mut pending: Option<Pending> = None;
    let mut frame: Option<tiny_skia::Pixmap> = None;
    let mut hiding: Option<Hiding> = None;
    let mut hidden: Option<Drawn> = None;
    let mut woke_at: Option<Instant> = None;
    let mut last_touch: Option<Instant> = None;
    let mut last_lift: Option<Instant> = None;
    let mut timing = FadeTiming::default();
    let mut showing: Option<Show> = None;
    let mut surface_alpha = 255u8;
    let mut committed_at: Option<Instant> = None;
    let mut sleep_committed = false;
    let mut heard = start;
    let mut silent = false;
    let mut voice = Voice::default();
    let mut indicator = Indicator::default();
    let mut seen_generation = 0;
    let mut stage: Option<Stage> = None;
    let mut sweep: Option<Sweeper> = None;
    let mut sweep_at = start;
    let mut left_for: Option<Option<Drawn>> = None;
    let mut levels_sent = false;
    let badge = crate::voice_screen::badge_layer(&fonts);
    loop {
        let now = Instant::now();
        let clock_ms = monotonic_ms();
        agent.connect(now);
        if agent.generation != seen_generation {
            seen_generation = agent.generation;
            voice.reset();
            indicator.reset();
            levels_sent = false;
            centre.disconnected();
        }
        if agent.stream.is_some() && facts.is_some() {
            heard = now;
        }
        if agent_silent(heard, now) != silent {
            silent = !silent;
            log(if silent { "no state from the agent for 60 s, the browser shows unless the panel sleeps" } else { "agent state is back" });
        }
        let current = facts.clone().unwrap_or_default();
        let mut situation = facts.as_ref().map(|current| tracker.situation(current, now)).unwrap_or_default();
        let overlay = voice.overlay(clock_ms);
        situation.voice = voice.shows(clock_ms);
        indicator.want(Contents { speech: overlay.listening_run, badge: overlay.badge });
        if indicator.retry(clock_ms) {
            shown = None;
        }
        let screen = chosen_screen(facts.as_ref().map(|_| screen::service_screen(&situation)), silent);
        let time = current.zone.as_deref().filter(|_| current.time_synchronized).and_then(crate::local_time);
        let minute = time.as_ref().map(|time| (time.day, time.hour, time.minute));
        let offered = control_centre && !silent && current.api_key && centre.has_state();
        let plan = plan::plan(screen, &situation, time, current.dark_room, current.clock_style, offered);
        let centre_active = plan.control_centre && hiding.is_none() && stage.is_none();
        if !centre_active {
            if centre.reset() {
                log(format!("control-centre: closed at once on screen {}", screen.name()));
            }
            presenter.sheet_close_now()?;
        }
        send_settings(&mut centre, &mut agent);
        agent.report(if centre_active && centre.frame().edge >= 1 { CONTROL_CENTRE } else { screen.name() }, now);
        let wanted = match plan.surface {
            Surface::Frame(kind) => Some(drawn(kind, &current, minute, &overlay)),
            Surface::Black => Some(Drawn::Black),
            Surface::Nothing => None,
        };
        let language = current.language(options.language);
        let strings = language.strings();
        if plan.control_centre {
            centre.paint(&mut presenter, &fonts, language);
        }
        match (&wanted, stage.as_mut()) {
            (Some(drawn @ Drawn::Frame(Kind::Voice, _, _, voiced)), active) if voiced.look.is_some() => {
                let label = || crate::voice_screen::layer(&fonts, voiced, strings);
                match active {
                    Some(active) => {
                        if active.resumes() {
                            voice_since = clock_ms;
                        }
                        if active.resumes() || active.overlay() != voiced {
                            active.show(voiced.clone(), label(), clock_ms);
                        }
                    }
                    None => {
                        let under = presenter.snapshot();
                        show(&mut presenter, screen)?;
                        sweep = None;
                        stage = Stage::enter(voiced.clone(), label(), under, clock_ms, clock_ms);
                        voice_since = clock_ms;
                        log(format!("screen {}: voice", screen.name()));
                        pending = None;
                        showing = None;
                        hiding = None;
                        hidden = None;
                        frame = None;
                        sleep_committed = false;
                        surface_alpha = 255;
                    }
                }
                left_for = None;
                shown = Some(Shown { screen, drawn: drawn.clone() });
            }
            (_, Some(active)) if left_for.as_ref() != Some(&wanted) => {
                let hand = time.map(|time| LocalTime { second: Some(minute_clock().1 as u32), ..time });
                let under = picture_of(wanted.as_ref(), |kind, overlay| {
                    crate::draw(&fonts, &View { kind, facts: &current, strings, time: hand, overlay }).0
                });
                active.leave(under, clock_ms);
                left_for = Some(wanted.clone());
            }
            _ => {}
        }
        if let Some(active) = stage.as_mut() {
            active.set_badge(overlay.badge.and(badge.as_ref()));
            active.playback(voice.playback(clock_ms), clock_ms);
        }
        if stage.as_ref().is_some_and(|active| active.gone(clock_ms)) {
            if let Some(done) = stage.take() {
                log(format!("screen {}, the voice screen left after {}", screen.name(), done.summary()));
            }
            left_for = None;
            shown = None;
            if wanted.is_none() {
                uncovered(&mut presenter, plan.control_centre, centre.frame())?;
                committed_at = None;
                touches = Touches::default();
            }
        }
        let levels_wanted = stage.as_ref().is_some_and(|active| !active.leaving());
        if levels_wanted != levels_sent && agent.send(&levels_message(levels_wanted), now) {
            levels_sent = levels_wanted;
        }
        match wanted {
            _ if stage.is_some() => {}
            Some(wanted) => {
                let mapped_now = show(&mut presenter, screen)?;
                if mapped_now {
                    shown = None;
                }
                let mut resumed_at = None;
                if let Some(stopped) = hiding.take() {
                    log(format!("screen {}, the hide stops in the {}", screen.name(), stopped.hide.phase(now)));
                    shown = None;
                    resumed_at = Some(surface_alpha);
                    if let (Some(drawn), Some(pixmap)) = (hidden.take(), &frame) {
                        if drawn == wanted && !sweeps(&wanted) {
                            pending = Some(Pending::Frame(pixmap.clone()));
                            shown = Some(Shown { screen, drawn });
                        }
                    }
                }
                if shown.as_ref().is_none_or(|shown| shown.drawn != wanted) {
                    let before = shown.as_ref().map(|shown| (shown.screen, surface_name(&shown.drawn)));
                    if before != Some((screen, surface_name(&wanted))) {
                        log(format!("screen {}: {}", screen.name(), surface_name(&wanted)));
                    }
                    sweep = None;
                    pending = Some(match &wanted {
                        Drawn::Frame(kind, _, _, drawn_overlay) => {
                            let view = View { kind: *kind, facts: &current, strings, time, overlay: drawn_overlay };
                            let base = crate::draw(&fonts, &view).0;
                            match time {
                                Some(time) if sweeps(&wanted) => {
                                    let (minute, second) = minute_clock();
                                    let sweeper = Sweeper::new(base, time, minute, second);
                                    let pixmap = sweeper.live().clone();
                                    sweep = Some(sweeper);
                                    Pending::Frame(pixmap)
                                }
                                _ => Pending::Frame(base),
                            }
                        }
                        Drawn::Black => Pending::Black,
                    });
                    shown = Some(Shown { screen, drawn: wanted.clone() });
                }
                let clock = matches!(wanted, Drawn::Frame(Kind::Clock { .. }, ..));
                if !clock && showing.take().is_some() {
                    log(format!("screen {}, the clock's fade-in stops", screen.name()));
                }
                let from = if mapped_now { Some(0) } else { resumed_at.filter(|alpha| *alpha < 255) };
                if let (true, None, Some(from)) = (clock, showing, from) {
                    showing = Some(Show::start(now, from));
                    timing = FadeTiming::default();
                    log(format!("screen {}, the clock fades in from {from}", screen.name()));
                }
                if let Some(current) = showing {
                    if let Some(Pending::Frame(pixmap)) = pending.take() {
                        frame = Some(pixmap);
                    }
                    if let Some(sweeper) = sweep.as_mut() {
                        frame = Some(sweeper.frame(minute_clock().1).clone());
                    }
                    match (current.alpha(now), &frame) {
                        (Some(alpha), Some(_)) => {
                            if alpha != surface_alpha || !sleep_committed {
                                pending = Some(Pending::Showing(alpha));
                            }
                        }
                        (_, Some(pixmap)) => {
                            showing = None;
                            pending = Some(Pending::Frame(pixmap.clone()));
                            log(format!("screen {}, the clock faded in after {}", screen.name(), timing.summary()));
                        }
                        (_, None) => showing = None,
                    }
                }
            }
            None if presenter.mapped() => {
                let unseen = hiding.is_none() && !sleep_committed && shown.as_ref().is_some_and(|shown| shown.screen.asleep());
                if unseen {
                    log(format!("screen {}, the sleep surface was never committed and goes at once", screen.name()));
                }
                let asleep = shown.as_ref().is_some_and(|shown| shown.screen.asleep()) && sleep_committed;
                let own_wake = woke_at.is_some_and(|at| now.saturating_duration_since(at) < OWN_WAKE);
                if hiding.is_none() && asleep {
                    match pending.take() {
                        Some(Pending::Frame(pixmap)) if showing.is_none() => frame = Some(pixmap),
                        Some(Pending::Black) => frame = None,
                        _ => {}
                    }
                    if let Some(sweeper) = sweep.take() {
                        frame = Some(sweeper.into_live());
                    }
                    if showing.take().is_some() {
                        log(format!("screen {}, the clock's fade-in stops at {surface_alpha}", screen.name()));
                    }
                    hidden = shown.take().map(|shown| shown.drawn);
                    woke_at = None;
                    timing = FadeTiming::default();
                    let fading = if frame.is_some() { "the clock" } else { "black" };
                    let wake = if own_wake { "its own touch" } else { "the agent" };
                    log(format!("screen {}, the surface uncovers the browser and fades {fading} (woken by {wake})", screen.name()));
                }
                shown = None;
                if hiding.is_some() && stuck(touches.held(), last_touch, now) {
                    log("a touch had no event for 5 s and is forgotten");
                    touches = Touches::default();
                }
                match uncover(&mut hiding, asleep, own_wake, frame.is_none(), surface_alpha, touches.held(), last_lift, now) {
                    Uncover::Fade(alpha) => pending = Some(Pending::Fading(alpha)),
                    Uncover::Wait => {}
                    Uncover::Remove => {
                        uncovered(&mut presenter, plan.control_centre, centre.frame())?;
                        sleep_committed = false;
                        let steps = if timing.steps > 0 { format!(" after {}", timing.summary()) } else { String::new() };
                        log(format!("screen {}, surface removed{steps}", screen.name()));
                        pending = None;
                        committed_at = None;
                        frame = None;
                        hidden = None;
                        sweep = None;
                        touches = Touches::default();
                    }
                }
            }
            None => {
                shown = None;
                pending = None;
                committed_at = None;
                showing = None;
                sweep = None;
                if plan.control_centre {
                    presenter.show_strip(centre.frame())?;
                } else if presenter.striped() {
                    presenter.unmap()?;
                    touches = Touches::default();
                }
            }
        }
        if let Some(next) = pending.take() {
            if presenter.has_feedback() {
                committed_at.get_or_insert(now);
            }
            let started = Instant::now();
            let presented = match &next {
                Pending::Frame(pixmap) => presenter.present(|target| copy_pixmap(pixmap, 255, target), true)?,
                Pending::Black => presenter.present_solid(255, true)?,
                Pending::Showing(alpha) => match &frame {
                    Some(pixmap) => presenter.present(|target| copy_pixmap(pixmap, *alpha, target), false)?,
                    None => false,
                },
                Pending::Fading(0) => presenter.present_solid(0, false)?,
                Pending::Fading(alpha) => match &frame {
                    Some(pixmap) => presenter.present(|target| copy_pixmap(pixmap, *alpha, target), false)?,
                    None => presenter.present_solid(*alpha, false)?,
                },
            };
            if presented {
                if let Some(sweeper) = sweep.as_mut() {
                    sweeper.forget_buffers();
                    sweep_at = now + SWEEP_EVERY;
                }
            }
            match next {
                next if !presented => pending = Some(next),
                Pending::Frame(pixmap) => {
                    let contents = shown.as_ref().map(|shown| contents_of(&shown.drawn)).unwrap_or_default();
                    indicator.committed(presenter.serial(), contents, monotonic_ms());
                    frame = (screen.asleep() || hiding.is_some()).then_some(pixmap);
                    sleep_committed = screen.asleep();
                    surface_alpha = 255;
                }
                Pending::Black => {
                    frame = None;
                    sleep_committed = screen.asleep();
                    surface_alpha = 255;
                }
                Pending::Showing(alpha) => {
                    sleep_committed = screen.asleep();
                    surface_alpha = alpha;
                    timing.stepped(started.elapsed());
                }
                Pending::Fading(alpha) => {
                    surface_alpha = alpha;
                    timing.stepped(started.elapsed());
                }
            }
        }
        let mut sweeping = false;
        let mut minute_rolled = false;
        if let Some(sweeper) = sweep.as_mut() {
            let steady = stage.is_none()
                && showing.is_none()
                && hiding.is_none()
                && pending.is_none()
                && sleep_committed
                && surface_alpha == 255
                && shown.as_ref().is_some_and(|shown| sweeps(&shown.drawn));
            let (minute, second) = minute_clock();
            sweeping = steady && sweeper.minute() == minute;
            minute_rolled = steady && sweeper.minute() != minute;
            if sweeping && now >= sweep_at {
                let presented = presenter.present_part(
                    |index, target| {
                        let area = sweeper.paint(index, target, second);
                        (area.left as i32, area.top as i32, area.width() as i32, area.height() as i32)
                    },
                    true,
                )?;
                if presented {
                    if presenter.has_feedback() {
                        committed_at.get_or_insert(now);
                    }
                    sweep_at = (sweep_at + SWEEP_EVERY).max(now);
                } else {
                    sweep_at = now + SWEEP_BUSY_RETRY;
                }
            }
        }
        if let Some(active) = stage.as_mut() {
            let at = monotonic_ms();
            if active.due(at) {
                let contents = Contents { speech: active.overlay().listening_run, badge: active.confirms(overlay.badge) };
                let opaque = active.opaque(at);
                let started = Instant::now();
                let mut labelled = false;
                let presented = presenter.present_part(
                    |index, target| {
                        let painted = active.paint(index, target, at);
                        labelled = painted.labelled;
                        let area = painted.damage;
                        (area.left as i32, area.top as i32, area.width() as i32, area.height() as i32)
                    },
                    opaque,
                )?;
                if presented {
                    active.committed(presenter.serial(), at, started.elapsed());
                    if presenter.has_feedback() {
                        committed_at.get_or_insert(now);
                    }
                    if labelled {
                        indicator.committed(presenter.serial(), contents, at);
                    }
                }
            }
        }
        agent.flush(now);
        heartbeat.write(now, heartbeat_text(std::process::id(), screen, true, committed_at.map(|at| now.saturating_duration_since(at))));
        let tick = if screen.asleep() { crate::until_next_minute() + MINUTE_LATE } else { TICK };
        let mut timeout = tick.min(heartbeat.due(now)).max(Duration::from_millis(10));
        if let Some(grace) = tracker.next_change(now) {
            timeout = timeout.min(grace + Duration::from_millis(50));
        }
        if agent.stream.is_none() {
            timeout = timeout.min(agent.next_attempt.saturating_duration_since(now));
        }
        if shown.as_ref().is_some_and(|shown| matches!(shown.drawn, Drawn::Frame(Kind::Clock { .. }, ..))) {
            timeout = timeout.min(crate::until_next_minute() + MINUTE_LATE);
        }
        if sweeping {
            timeout = timeout.min(sweep_at.saturating_duration_since(now));
        }
        if minute_rolled {
            timeout = timeout.min(SWEEP_EVERY);
        }
        if let Some(change) = hiding.and_then(|current| current.next_change(now)) {
            timeout = timeout.min(change);
        }
        if let Some(change) = showing.and_then(|current| current.next_change(now)) {
            timeout = timeout.min(change);
        }
        if let (Some(_), true, Some(at)) = (hiding, touches.held(), last_touch) {
            timeout = timeout.min((at + STUCK_TOUCH).saturating_duration_since(now));
        }
        if let Some(since) = agent.stalled_since {
            timeout = timeout.min((since + AGENT_STALL).saturating_duration_since(now));
        }
        if centre_active {
            if let Some(wait) = centre.wait(presenter.sheet_waiting()) {
                timeout = timeout.min(wait);
            }
            if centre.frame().edge > 0 && presenter.sheet_unpresented() {
                timeout = Duration::ZERO;
            }
        }
        let after_render = monotonic_ms();
        if let Some(change) = voice.next_change(after_render) {
            timeout = timeout.min(change);
        }
        if let Some(change) = indicator.next_change(after_render) {
            timeout = timeout.min(change);
        }
        if let Some(active) = &stage {
            timeout = timeout.min(active.wait(after_render));
        }
        let (events, agent_ready) = presenter.wait_with(timeout, agent.fd(), !agent.outgoing.is_empty())?;
        if !clock_checked && presenter.mapped() {
            clock_checked = true;
            if !presenter.clock_monotonic() {
                log("the presentation clock is not CLOCK_MONOTONIC, presentation times are ignored");
            }
        }
        let asleep = screen.asleep() && presenter.mapped() && hiding.is_none();
        let mut woken = false;
        let mut confirmations = Vec::new();
        let mut newest_callback: Option<u64> = None;
        for event in events {
            match event {
                Event::Presented(at) => {
                    committed_at = None;
                    if showing.is_some() || hiding.is_some_and(|current| current.hide.alpha(Instant::now()).is_some()) {
                        timing.presented(at);
                    }
                }
                Event::Discarded => committed_at = None,
                Event::Feedback { serial, presented: true } => confirmations.extend(indicator.presented(serial)),
                Event::Feedback { serial, presented: false } => indicator.discarded(serial, monotonic_ms()),
                Event::SheetPresented { at } => centre.presented(at),
                Event::SheetDiscarded => centre.discarded(),
                Event::Callback(serial) => {
                    if let Some(active) = stage.as_mut() {
                        active.callback(serial);
                    }
                    if !presenter.has_feedback() {
                        newest_callback = newest_callback.max(Some(serial));
                    }
                }
                Event::Closed => log("the compositor asked to close the surface, ignored"),
                Event::Touch(contact) => {
                    let now = Instant::now();
                    if stuck(touches.held(), last_touch, now) {
                        log("a touch had no event for 5 s and is forgotten");
                        touches = Touches::default();
                    }
                    let held = touches.held();
                    if matches!(contact, Contact::Down { .. }) && hiding.as_mut().is_some_and(|current| current.touched(held, now)) {
                        log("a touch during the hold counts as the wake's own touch");
                    }
                    last_touch = Some(now);
                    if centre_active {
                        centre.touch(contact, wayland::now_ns() as f64 / 1e6);
                    }
                    let shown_since = stage.as_ref().filter(|active| !active.leaving()).map(|_| voice_since);
                    let at = monotonic_ms();
                    if tap.handle(contact, !touches.held(), shown_since, at) {
                        if let Some(run) = voice.tap(at) {
                            let told = agent.send(&stop_message(run), now);
                            log(format!("touch on the voice screen, stopping run {run}{}", if told { "" } else { ", no agent to tell" }));
                        }
                    }
                    woken |= touches.handle(contact, asleep) == Some(Action::Wake);
                    if held && !touches.held() {
                        last_lift = Some(now);
                    }
                }
                _ => {}
            }
        }
        if centre_active {
            centre.step(wayland::now_ns());
            send_settings(&mut centre, &mut agent);
            if plan.control_centre {
                centre.paint(&mut presenter, &fonts, language);
            }
            if let Some(serial) = presenter.sheet_expire(wayland::now_ns()) {
                centre.timed_out(serial);
            }
            presenter.sheet_present(centre.frame())?;
        }
        if let Some(serial) = newest_callback {
            confirmations.extend(indicator.presented(serial));
        }
        for line in confirmations {
            agent.send(&line, Instant::now());
        }
        if woken {
            woke_at = Some(Instant::now());
            let told = agent.send(&wake_message(), Instant::now());
            log(format!("touch on screen {}, waking{}", screen.name(), if told { "" } else { ", no agent to tell" }));
        }
        if agent_ready {
            for line in agent.read(Instant::now()) {
                if let Some(state) = Facts::state(&line) {
                    let reported = if control_centre { Reported::from_state(&state) } else { None };
                    let new = Facts::from_state(state);
                    if control_centre {
                        centre.state(if new.api_key { reported } else { None });
                    }
                    facts = Some(new);
                    agent.stated = true;
                    heard = Instant::now();
                } else if let Some(message) = Message::parse(&line) {
                    let awake = facts.as_ref().is_some_and(|facts| facts.sleep == Sleep::None);
                    match message {
                        Message::Level { run, microphone, speech, at } => {
                            if let Some(active) = stage.as_mut().filter(|_| voice.run() == Some(run)) {
                                for (source, level) in [(Source::Microphone, microphone), (Source::Speech, speech)] {
                                    if let Some(level) = level {
                                        active.level(run, source, level, at);
                                    }
                                }
                            }
                        }
                        Message::Filler { run, at, until, levels } => {
                            if let Some(active) = stage.as_mut().filter(|_| voice.run() == Some(run)) {
                                active.filler(at, until, levels, monotonic_ms());
                            }
                        }
                        message => voice.apply(message, monotonic_ms(), awake),
                    }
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
        agent.report(Screen::Boot.name(), start);
        assert!(!agent.send(&wake_message(), start));
        agent.connect(start);
        let (mut server, _) = listener.accept().unwrap();
        agent.report(Screen::Boot.name(), start);
        agent.stated = true;
        agent.report(Screen::Dashboard.name(), start);
        agent.report(Screen::Dashboard.name(), start);
        agent.report(Screen::Screensaver.name(), start);
        assert!(agent.send(&wake_message(), start));
        agent.report(Screen::DisplayOff.name(), start);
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
        agent.report(Screen::DisplayOff.name(), start + RECONNECT_FIRST);
        assert!(received(&mut server).is_empty());
        agent.stated = true;
        agent.report(Screen::DisplayOff.name(), start + RECONNECT_FIRST);
        assert_eq!(received(&mut server), vec![r#"{"name":"display-off","type":"screen"}"#]);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn uncovering_holds_then_fades_once_a_frame() {
        let start = Instant::now();
        let mut hiding = None;
        assert_eq!(uncover(&mut hiding, false, false, false, 255, false, None, start), Uncover::Remove);
        assert!(hiding.is_none());
        assert_eq!(uncover(&mut hiding, true, false, false, 255, false, None, start), Uncover::Fade(255));
        assert_eq!(uncover(&mut hiding, false, false, false, 255, false, None, start + Duration::from_millis(30)), Uncover::Wait);
        let first = Hide::start(start, false, 255).alpha(start + crate::fade::HOLD).unwrap();
        assert!(first < 255 && first > 245, "{first}");
        assert_eq!(uncover(&mut hiding, false, false, false, 255, false, None, start + crate::fade::HOLD), Uncover::Fade(first));
        let mut alphas = Vec::new();
        let mut now = start + crate::fade::HOLD;
        while now < start + crate::fade::HOLD + crate::fade::FADE {
            now += crate::fade::FRAME;
            match uncover(&mut hiding, false, false, false, 255, false, None, now) {
                Uncover::Fade(alpha) => alphas.push(alpha),
                Uncover::Wait => {}
                Uncover::Remove => panic!("removed during the fade at {:?}", now - start),
            }
        }
        assert_eq!(alphas.len(), crate::fade::FADE.as_nanos().div_ceil(crate::fade::FRAME.as_nanos()) as usize - 1, "{alphas:?}");
        assert!(alphas.windows(2).all(|pair| pair[0] > pair[1]), "{alphas:?}");
        assert_eq!(alphas.last(), Some(&0));
        assert!(hiding.is_some());
    }

    #[test]
    fn after_a_wake_from_elsewhere_the_clear_surface_swallows_touches_for_a_second() {
        let start = Instant::now();
        let at = |milliseconds: u64| start + Duration::from_millis(milliseconds);
        let mut hiding = None;
        uncover(&mut hiding, true, false, false, 255, false, None, start);
        assert_eq!(uncover(&mut hiding, false, false, false, 255, false, None, at(400)), Uncover::Fade(0));
        assert_eq!(hiding.unwrap().next_change(at(400)), Some(Duration::from_millis(600)));
        assert_eq!(uncover(&mut hiding, false, false, false, 255, false, None, at(999)), Uncover::Wait);
        assert_eq!(uncover(&mut hiding, false, false, false, 255, false, None, at(1000)), Uncover::Remove);
        assert!(hiding.is_none());
        let mut hiding = None;
        uncover(&mut hiding, true, false, false, 255, false, None, start);
        assert_eq!(uncover(&mut hiding, false, false, false, 255, true, None, at(900)), Uncover::Fade(0));
        assert_eq!(uncover(&mut hiding, false, false, false, 255, true, None, at(3000)), Uncover::Wait);
        assert_eq!(uncover(&mut hiding, false, false, false, 255, false, None, at(3001)), Uncover::Wait);
        assert_eq!(hiding.unwrap().next_change(at(3001)), Some(AFTER_LIFT));
        assert_eq!(uncover(&mut hiding, false, false, false, 255, false, None, at(3250)), Uncover::Wait);
        assert_eq!(uncover(&mut hiding, false, false, false, 255, false, None, at(3251)), Uncover::Remove);
        let mut hiding = None;
        assert_eq!(uncover(&mut hiding, false, false, false, 255, true, None, start), Uncover::Remove);
    }

    #[test]
    fn after_its_own_waking_touch_the_surface_goes_soon_after_the_finger_lifts() {
        let start = Instant::now();
        let at = |milliseconds: u64| start + Duration::from_millis(milliseconds);
        let fading = |result| matches!(result, Uncover::Fade(alpha) if alpha > 0 && alpha < 255);
        let mut hiding = None;
        assert_eq!(uncover(&mut hiding, true, true, false, 255, true, None, start), Uncover::Fade(255));
        assert!(fading(uncover(&mut hiding, false, true, false, 255, false, None, at(300))));
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, None, at(400)), Uncover::Fade(0));
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, None, at(549)), Uncover::Wait);
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, None, at(550)), Uncover::Remove);
        let mut hiding = None;
        uncover(&mut hiding, true, true, false, 255, false, None, start);
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, None, at(399)), Uncover::Fade(0));
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, None, at(400)), Uncover::Remove);
        let mut hiding = None;
        uncover(&mut hiding, true, true, false, 255, false, Some(start), start);
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, None, at(399)), Uncover::Fade(0));
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, None, at(400)), Uncover::Remove);
    }

    #[test]
    fn a_down_and_up_between_two_calls_still_waits_for_the_after_lift_time() {
        let start = Instant::now();
        let at = |milliseconds: u64| start + Duration::from_millis(milliseconds);
        let mut hiding = None;
        uncover(&mut hiding, true, true, false, 255, false, None, start);
        assert!(matches!(uncover(&mut hiding, false, true, false, 255, false, None, at(350)), Uncover::Fade(alpha) if alpha > 0));
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, Some(at(380)), at(399)), Uncover::Fade(0));
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, Some(at(380)), at(400)), Uncover::Wait);
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, Some(at(100)), at(629)), Uncover::Wait);
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, Some(at(380)), at(630)), Uncover::Remove);
    }

    #[test]
    fn a_hide_starts_from_the_alpha_the_surface_was_committed_at() {
        let start = Instant::now();
        let mut hiding = None;
        assert_eq!(uncover(&mut hiding, true, false, false, 120, false, None, start), Uncover::Fade(120));
        assert_eq!(uncover(&mut hiding, false, false, false, 120, false, None, start + crate::fade::HOLD / 2), Uncover::Wait);
        assert!(
            matches!(uncover(&mut hiding, false, false, false, 120, false, None, start + crate::fade::HOLD), Uncover::Fade(alpha) if alpha < 120)
        );
    }

    #[test]
    fn black_commits_each_level_once() {
        let start = Instant::now();
        let mut hiding = None;
        let mut commits = Vec::new();
        let mut now = start;
        loop {
            match uncover(&mut hiding, now == start, true, true, 255, false, None, now) {
                Uncover::Fade(alpha) => commits.push(alpha),
                Uncover::Wait => {}
                Uncover::Remove => break,
            }
            now += crate::fade::FRAME / 4;
        }
        assert_eq!(commits.first(), Some(&255));
        assert_eq!(commits.last(), Some(&0));
        assert!(commits.windows(2).all(|pair| pair[0] > pair[1]), "{commits:?}");
        assert!(commits.iter().all(|alpha| crate::fade::black_alpha(*alpha) == *alpha), "{commits:?}");
    }

    #[test]
    fn a_silent_agent_keeps_a_sleep_surface_and_uncovers_anything_else() {
        assert_eq!(chosen_screen(Some(Screen::Screensaver), true), Screen::Screensaver);
        assert_eq!(chosen_screen(Some(Screen::DisplayOff), true), Screen::DisplayOff);
        assert_eq!(chosen_screen(Some(Screen::Setup), true), Screen::Dashboard);
        assert_eq!(chosen_screen(None, true), Screen::Dashboard);
        assert_eq!(chosen_screen(Some(Screen::Setup), false), Screen::Setup);
        assert_eq!(chosen_screen(None, false), Screen::Boot);
    }

    #[test]
    fn a_sleep_surface_never_committed_is_removed_without_a_hide() {
        let start = Instant::now();
        let mut hiding = None;
        assert_eq!(uncover(&mut hiding, false, true, false, 255, false, Some(start), start), Uncover::Remove);
        assert!(hiding.is_none());
    }

    #[test]
    fn a_touch_during_the_hold_makes_the_wake_its_own() {
        let start = Instant::now();
        let at = |milliseconds: u64| start + Duration::from_millis(milliseconds);
        let mut hiding = None;
        uncover(&mut hiding, true, false, false, 255, false, None, start);
        let mut current = hiding.unwrap();
        assert!(!current.touched(true, at(10)));
        assert!(current.touched(false, at(10)));
        assert!(!current.touched(false, at(20)));
        assert!(current.own_wake);
        let mut later = hiding.unwrap();
        assert!(!later.touched(false, start + crate::fade::HOLD));
        assert!(!later.own_wake);
    }

    #[test]
    fn a_touch_without_events_for_five_seconds_is_stuck() {
        let start = Instant::now();
        assert!(!stuck(false, Some(start), start + STUCK_TOUCH));
        assert!(!stuck(true, Some(start), start + STUCK_TOUCH - Duration::from_millis(1)));
        assert!(stuck(true, Some(start), start + STUCK_TOUCH));
        assert!(stuck(true, None, start));
    }

    #[test]
    fn drops_an_agent_that_stops_reading() {
        let (server, client) = UnixStream::pair().unwrap();
        client.set_nonblocking(true).unwrap();
        let start = Instant::now();
        let mut agent = Agent::new(PathBuf::from("/nonexistent"), start);
        agent.stream = Some(client);
        let line = "x".repeat(1000);
        while agent.outgoing.is_empty() {
            assert!(agent.send(&line, start));
        }
        agent.flush(start + AGENT_STALL - Duration::from_secs(1));
        assert!(agent.stream.is_some());
        agent.flush(start + AGENT_STALL);
        assert!(agent.stream.is_none());
        drop(server);
    }

    #[test]
    fn names_the_surface_in_the_log() {
        assert_eq!(
            surface_name(&drawn(Kind::Clock { night: true, style: ClockStyle::Digits }, &Facts::default(), None, &Overlay::NONE)),
            "night clock"
        );
        assert_eq!(
            surface_name(&drawn(Kind::Clock { night: false, style: ClockStyle::Digits }, &Facts::default(), None, &Overlay::NONE)),
            "clock"
        );
        let analog = |night| drawn(Kind::Clock { night, style: ClockStyle::Analog }, &Facts::default(), None, &Overlay::NONE);
        assert_eq!(surface_name(&analog(false)), "analog clock");
        assert_eq!(surface_name(&analog(true)), "night analog clock");
        assert_eq!(surface_name(&Drawn::Black), "black");
    }

    #[test]
    fn only_the_analog_clock_by_day_sweeps() {
        let clock = |night, style| drawn(Kind::Clock { night, style }, &Facts::default(), None, &Overlay::NONE);
        assert!(sweeps(&clock(false, ClockStyle::Analog)));
        assert!(!sweeps(&clock(true, ClockStyle::Analog)));
        assert!(!sweeps(&clock(false, ClockStyle::Digits)));
        assert!(!sweeps(&clock(true, ClockStyle::Digits)));
        assert!(!sweeps(&Drawn::Black));
        assert!(!sweeps(&drawn(Kind::Voice, &Facts::default(), None, &Overlay::NONE)));
    }

    #[test]
    fn a_new_clock_style_is_a_new_picture() {
        let at = Some((1, 2, 3));
        let digits = drawn(Kind::Clock { night: false, style: ClockStyle::Digits }, &Facts::default(), at, &Overlay::NONE);
        let analog = drawn(Kind::Clock { night: false, style: ClockStyle::Analog }, &Facts::default(), at, &Overlay::NONE);
        assert!(digits != analog);
    }

    #[test]
    fn only_the_voice_screen_and_the_clock_carry_the_indicator() {
        use crate::voice::{Badge, Chip, Look, Pose};
        let overlay = Overlay {
            look: Some(Look { pose: Pose::Wake, chip: Some(Chip::Listening), words: None }),
            badge: Some(Badge { id: Some(2) }),
            listening_run: Some(5),
        };
        let facts = Facts::default();
        let voice = drawn(Kind::Voice, &facts, None, &overlay);
        assert_eq!(contents_of(&voice), Contents { speech: Some(5), badge: Some(Badge { id: Some(2) }) });
        let clock = drawn(Kind::Clock { night: false, style: ClockStyle::Digits }, &facts, None, &overlay);
        assert_eq!(contents_of(&clock), Contents { speech: None, badge: Some(Badge { id: Some(2) }) });
        assert_eq!(contents_of(&drawn(Kind::Boot, &facts, None, &overlay)), Contents::default());
        assert_eq!(contents_of(&Drawn::Black), Contents::default());
    }

    #[test]
    fn a_new_badge_id_alone_draws_a_new_frame_and_is_answered() {
        let line = |badge: u64| format!(r#"{{"type":"voice","phase":"idle","microphone":"wake","run":1,"badge":{badge}}}"#);
        let facts = Facts::default();
        for kind in [Kind::Voice, Kind::Clock { night: false, style: ClockStyle::Digits }] {
            let mut voice = Voice::default();
            let mut indicator = Indicator::default();
            let mut frames = Vec::new();
            for (serial, badge) in [(1, 4), (2, 5)] {
                voice.apply(Message::parse(&line(badge)).unwrap(), 100, true);
                let overlay = voice.overlay(100);
                indicator.want(Contents { speech: overlay.listening_run, badge: overlay.badge });
                let frame = drawn(kind, &facts, None, &overlay);
                indicator.committed(serial, contents_of(&frame), 100);
                assert_eq!(
                    indicator.presented(serial),
                    vec![format!(r#"{{"badge":{badge},"microphone":"wake","run":null,"type":"voice_shown"}}"#)]
                );
                frames.push(frame);
            }
            assert!(frames[0] != frames[1]);
        }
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
        assert_eq!(agent.generation, 0);
        agent.connect(start + RECONNECT_FIRST);
        assert!(agent.stream.is_some());
        assert_eq!(agent.generation, 1);
        let (mut server, _) = listener.accept().unwrap();
        server.write_all(b"{\"type\":\"state\"}\n").unwrap();
        drop(server);
        std::thread::sleep(Duration::from_millis(50));
        let lines = agent.read(start + RECONNECT_FIRST);
        assert_eq!(lines, vec!["{\"type\":\"state\"}".to_string()]);
        assert!(agent.stream.is_none());
        assert_eq!(agent.generation, 2);
        agent.connect(start + RECONNECT_FIRST * 2);
        assert!(agent.stream.is_some());
        assert_eq!(agent.generation, 3);
        fs::remove_dir_all(&directory).unwrap();
    }
}
