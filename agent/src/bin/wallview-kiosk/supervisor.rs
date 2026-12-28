use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

use crate::agent::{self, Link};
use crate::browser_allowed::{self, Verdict};
use crate::cage::{self, Settings};
use crate::devtools::Pipe;
use crate::flags::{self, Display};
use crate::freezer::{self, Freezer};
use crate::ladder::{self, Ladder, Step};
use crate::monitor::{Effect, Incidents, Monitor, INCIDENT_INTERVAL};
use crate::namespace::{self, DevTools, Launch};
use crate::url::DashboardUrl;
use crate::{layout, policies, sys, ui};

pub const UNAVAILABLE: i32 = 3;

const DEFAULT_URL: &str = "http://homeassistant.local:8123";
const SLOT_TREE: &str = "/usr/lib/wallview/chromium";
pub const PRELOAD: &str = "/usr/lib/wallview/kiosk-preload.so";
const OVERRIDE_FILE: &str = "chromium.erofs";
const OVERRIDE_MOUNT: &str = "chromium";
const CAGE_SOCKET_SECONDS: u64 = 20;
const CAGE_FAILURES: usize = 3;
const CAGE_FAILURE_WINDOW: Duration = Duration::from_secs(600);
const CAGE_BACKOFF: Duration = Duration::from_secs(60);
const RESTART_DELAY: Duration = Duration::from_secs(2);
const UI_SWITCH_POLL: Duration = Duration::from_secs(10);
const STOP_SECONDS: u64 = 30;
const USERDATA_SECONDS: u64 = 120;
const PIPE_GRACE: Duration = Duration::from_secs(2);
const GATE_POLL: Duration = Duration::from_secs(1);
const FREEZE_LIMIT: Duration = Duration::from_secs(90);
const HOLD_HEARTBEAT: Duration = Duration::from_secs(10);
const CRASH_LIMIT: usize = 3;
const CRASH_WINDOW: Duration = Duration::from_secs(600);
const MEMORY_INTERVAL: Duration = Duration::from_secs(10);
const MEMORY_RELOAD_INTERVAL: Duration = Duration::from_secs(300);
const LOW_MEMORY_KB: u64 = 96 * 1024;
const HEARTBEAT: &str = "browser.alive";
const STATUS: &str = "kiosk-status";
const LADDER: &str = "kiosk-ladder";
const VALIDATED: &str = "health/validated";
const WEBKIT_THIS_BOOT: &str = "kiosk-webkit";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fallback {
    Userdata,
    Tree,
    Override,
    Profile,
    Display,
    Failing,
}

impl Fallback {
    fn name(self) -> &'static str {
        match self {
            Self::Userdata => "userdata",
            Self::Tree => "tree",
            Self::Override => "override",
            Self::Profile => "profile",
            Self::Display => "display",
            Self::Failing => "failing",
        }
    }
}

pub struct Paths {
    pub run: PathBuf,
    pub data: PathBuf,
    pub userdata: PathBuf,
    pub os_release: PathBuf,
    pub resolv_conf: PathBuf,
    pub policies: PathBuf,
    pub tree: Option<PathBuf>,
    pub render_node: Option<PathBuf>,
    pub cage: Settings,
    pub ui: ui::Settings,
    pub event: PathBuf,
    pub display: bool,
    pub agent_socket: PathBuf,
    pub meminfo: PathBuf,
    pub builtin_wifi: PathBuf,
    pub preload: PathBuf,
}

static STOP: AtomicBool = AtomicBool::new(false);
static WAKE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn wake(signal: libc::c_int) {
    if signal != libc::SIGCHLD {
        STOP.store(true, Ordering::SeqCst);
    }
    let fd = WAKE.load(Ordering::SeqCst);
    if fd >= 0 {
        unsafe { libc::write(fd, [0u8].as_ptr().cast(), 1) };
    }
}

fn log(message: impl std::fmt::Display) {
    eprintln!("wallview-kiosk: {message}");
}

pub fn run(mut paths: Paths) -> Result<i32, String> {
    let _lock = Lock::take(paths.run.join("kiosk.pid")).map_err(|error| format!("kiosk.pid: {error}"))?;
    let wake_read = install_signals().map_err(|error| format!("signals: {error}"))?;
    let _published = Published::clear(&paths.run);
    if !wait_for(&wake_read, || paths.run.join("boot-complete").exists()) {
        return Ok(0);
    }
    let deadline = Instant::now() + Duration::from_secs(USERDATA_SECONDS);
    let mut ready = false;
    let mut failed = false;
    if !wait_for(&wake_read, || {
        ready = paths.run.join("userdata-ready").exists();
        failed = paths.run.join("userdata-failed").exists();
        ready || failed || Instant::now() >= deadline
    }) {
        return Ok(0);
    }
    if !ready {
        if failed {
            log("userdata failed, Chromium is not available for this boot");
        } else {
            log(format!("userdata not ready within {USERDATA_SECONDS} s, Chromium is not available for this boot"));
        }
        return Ok(unavailable(&paths.run, Fallback::Userdata));
    }
    let tree = match find_tree(&paths) {
        Ok(Some(tree)) => tree,
        Ok(None) => {
            log("no Chromium tree");
            return Ok(unavailable(&paths.run, Fallback::Tree));
        }
        Err((reason, error)) => {
            log(format!("Chromium tree: {error}"));
            return Ok(unavailable(&paths.run, reason));
        }
    };
    let profile = match prepare_profile(&paths.userdata) {
        Ok(profile) => profile,
        Err(error) => {
            log(format!("profile: {error}"));
            return Ok(unavailable(&paths.run, Fallback::Profile));
        }
    };
    if let Err(error) = ensure_file(&paths.resolv_conf) {
        log(format!("{}: {error}", paths.resolv_conf.display()));
    }
    if paths.display {
        match cage::display_card() {
            Ok(card) => paths.cage.card = Some(card),
            Err(error) => {
                log(format!("display: {error}; cage is not started"));
                return Ok(unavailable(&paths.run, Fallback::Display));
            }
        }
        if paths.render_node.is_none() {
            paths.render_node = cage::render_node().ok().flatten();
        }
    }
    let (freezer, note) = Freezer::setup();
    if let Some(note) = note {
        log(note);
    }
    let now = Instant::now();
    let ladder = Ladder::load(&paths.run.join(LADDER));
    let agent = Link::new(paths.agent_socket.clone(), now);
    let mut supervisor = Supervisor {
        paths,
        tree,
        profile,
        wake: wake_read,
        cage: None,
        cage_ready: false,
        cage_failures: Vec::new(),
        cage_next: now,
        ui: None,
        ui_failures: Vec::new(),
        ui_next: now,
        ui_off: false,
        cage_ui: false,
        browser: None,
        browser_next: now,
        restarting: None,
        incidents: Incidents::default(),
        devtools: None,
        splash_dropped: false,
        agent,
        browser_freezer: freezer.clone(),
        freezer,
        ladder,
        url: None,
        held: false,
        gate: None,
        frozen: None,
        deliberate: false,
        next_fresh: false,
        crashes: Vec::new(),
        pipe_closed_at: None,
        next_memory: now + MEMORY_INTERVAL,
        memory_reloaded: None,
        next_heartbeat: now,
        fallback: false,
        fallback_refused: false,
        start_failing: false,
    };
    Ok(supervisor.serve())
}

struct Frozen {
    since: Instant,
    applied: bool,
    confirmed: bool,
}

struct Supervisor {
    paths: Paths,
    tree: PathBuf,
    profile: PathBuf,
    wake: OwnedFd,
    cage: Option<libc::pid_t>,
    cage_ready: bool,
    cage_failures: Vec<Instant>,
    cage_next: Instant,
    ui: Option<libc::pid_t>,
    ui_failures: Vec<Instant>,
    ui_next: Instant,
    ui_off: bool,
    cage_ui: bool,
    browser: Option<libc::pid_t>,
    browser_next: Instant,
    restarting: Option<Instant>,
    incidents: Incidents,
    devtools: Option<(Pipe, Monitor)>,
    splash_dropped: bool,
    agent: Link,
    freezer: Freezer,
    browser_freezer: Freezer,
    ladder: Ladder,
    url: Option<DashboardUrl>,
    held: bool,
    gate: Option<&'static str>,
    frozen: Option<Frozen>,
    deliberate: bool,
    next_fresh: bool,
    crashes: Vec<Instant>,
    pipe_closed_at: Option<Instant>,
    next_memory: Instant,
    memory_reloaded: Option<Instant>,
    next_heartbeat: Instant,
    fallback: bool,
    fallback_refused: bool,
    start_failing: bool,
}

impl Supervisor {
    fn serve(&mut self) -> i32 {
        let mut next_ui_check = Instant::now();
        while !STOP.load(Ordering::SeqCst) && !self.fallback {
            self.reap();
            let now = Instant::now();
            if now >= next_ui_check {
                next_ui_check = now + Duration::from_secs(1);
                if let Some(pid) = self.ui {
                    if ui::blocking_dashboard(&self.paths.ui.directory, pid, boot_seconds()) {
                        log(format!("wallview-ui {pid} stopped responding with full input, killing"));
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                    }
                }
            }
            let events = self.agent.connect(now);
            self.agent_events(events);
            if self.cage.is_none() && now >= self.cage_next && !self.fallback {
                self.start_cage();
            }
            if let Some(pid) = self.cage.filter(|_| !self.cage_ready) {
                if cage::socket_ready(&self.paths.cage) {
                    self.cage_ready = true;
                    log(format!("cage {pid} is ready"));
                }
            }
            if self.cage_ready && self.ui.is_none() && now >= self.ui_next && !STOP.load(Ordering::SeqCst) && !self.fallback {
                self.start_ui(now);
            }
            if self.cage_ready && self.browser.is_none() && now >= self.browser_next && !STOP.load(Ordering::SeqCst) && !self.fallback && self.may_start() {
                self.start_browser();
            }
            self.check_freeze(now);
            self.check_memory(now);
            self.check_dashboard_time(now);
            self.hold_heartbeat(now);
            self.report_failing();
            let timeout = if !self.cage_ready || self.frozen.as_ref().is_some_and(|frozen| !frozen.confirmed) { 100 } else { 1000 };
            self.sleep(Duration::from_millis(timeout).min(next_ui_check.saturating_duration_since(Instant::now())));
        }
        self.stop();
        if self.fallback {
            unavailable(&self.paths.run, Fallback::Failing)
        } else {
            0
        }
    }

    fn may_start(&mut self) -> bool {
        if self.frozen.is_some() || self.held {
            return false;
        }
        let wifi = browser_allowed::current_wifi_hash(&self.paths.data, &self.paths.builtin_wifi);
        let gate = match browser_allowed::check(&self.paths.data, &wifi, 0) {
            Verdict::Allowed => None,
            Verdict::Missing => Some("is missing"),
            Verdict::Refused(reason) => Some(reason),
        };
        if gate != self.gate {
            match gate {
                Some(reason) => log(format!("waiting: {} {reason}", browser_allowed::FILE_NAME)),
                None => log(format!("{} allows the browser", browser_allowed::FILE_NAME)),
            }
            self.gate = gate;
            self.write_status();
            if gate.is_some() {
                self.agent_send("held".into());
            }
        }
        if gate.is_some() {
            self.browser_next = Instant::now() + GATE_POLL;
            return false;
        }
        true
    }

    fn start_cage(&mut self) {
        if let (Some(card), false) = (&self.paths.cage.card, self.splash_dropped) {
            match cage::drop_splash(card, || STOP.load(Ordering::SeqCst)) {
                Ok(()) => self.splash_dropped = true,
                Err(error) => log(format!("splash: {error}")),
            }
            if STOP.load(Ordering::SeqCst) {
                return;
            }
        }
        self.cage_ui = ui::enabled(&self.paths.data.join("ui"));
        let started = cage::prepare_runtime_directory(&self.paths.cage.runtime_directory).and_then(|()| cage::spawn(&self.paths.cage, self.cage_ui));
        match started {
            Ok(pid) => {
                log(format!("cage {pid} started"));
                self.cage = Some(pid);
                self.cage_ready = false;
                self.cage_next = Instant::now() + Duration::from_secs(CAGE_SOCKET_SECONDS);
            }
            Err(error) => {
                log(format!("cage: {error}"));
                self.cage_failed();
            }
        }
    }

    fn start_ui(&mut self, now: Instant) {
        let switch = self.paths.data.join("ui");
        if !self.cage_ui || !ui::enabled(&switch) {
            if !self.ui_off {
                log(format!("{} is off or was off when cage started, wallview-ui is not started", switch.display()));
                self.ui_off = true;
            }
            self.ui_next = now + UI_SWITCH_POLL;
            return;
        }
        self.ui_off = false;
        let setting = fs::read_to_string(self.paths.data.join("language")).ok();
        let language = ui::language(setting.as_deref().map(str::trim));
        let started = ui::prepare_directory(&self.paths.ui.directory).and_then(|()| ui::spawn(&self.paths.ui, &cage::socket(&self.paths.cage), &language));
        match started {
            Ok(pid) => {
                log(format!("wallview-ui {pid} started"));
                self.ui = Some(pid);
            }
            Err(error) => {
                log(format!("wallview-ui: {error}"));
                self.ui_failed(now);
            }
        }
    }

    fn ui_failed(&mut self, now: Instant) {
        self.ui_failures.retain(|at| now.duration_since(*at) < CAGE_FAILURE_WINDOW);
        self.ui_failures.push(now);
        if self.ui_failures.len() == CAGE_FAILURES {
            log(format!("wallview-ui failed {CAGE_FAILURES} times in {} minutes", CAGE_FAILURE_WINDOW.as_secs() / 60));
        }
        self.ui_next = now + if self.ui_failures.len() >= CAGE_FAILURES { CAGE_BACKOFF } else { RESTART_DELAY };
    }

    fn cage_failed(&mut self) {
        let now = Instant::now();
        self.cage_failures.retain(|at| now.duration_since(*at) < CAGE_FAILURE_WINDOW);
        self.cage_failures.push(now);
        let delay = if self.cage_failures.len() >= CAGE_FAILURES { CAGE_BACKOFF } else { RESTART_DELAY };
        if self.cage_failures.len() == CAGE_FAILURES {
            log(format!("cage failed {CAGE_FAILURES} times in {} minutes", CAGE_FAILURE_WINDOW.as_secs() / 60));
        }
        self.cage_next = now + delay;
        if self.ladder.cage_failed(boot_seconds()) {
            self.save_ladder();
            self.fall_back();
        } else {
            self.save_ladder();
        }
    }

    fn fall_back(&mut self) {
        if self.paths.run.join(VALIDATED).exists() {
            log("Chromium keeps failing, WebKit for this boot");
            report(&self.paths.event, "critical", "Chromium failing, WebKit for this boot");
            self.fallback = true;
        } else if !self.fallback_refused {
            self.fallback_refused = true;
            log("Chromium keeps failing, but the slot is not validated (trial), so no WebKit fallback");
        }
    }

    fn start_browser(&mut self) {
        match self.launch() {
            Ok(pid) => {
                log(format!("browser namespace {pid} started"));
                self.browser = Some(pid);
                self.agent_send("navigation-started".into());
                self.write_status();
            }
            Err(error) => {
                log(format!("browser: {error}"));
                let now = boot_seconds();
                if self.ladder.launch_failed(now) {
                    self.fall_back();
                }
                self.retry_later(now);
            }
        }
    }

    fn launch(&mut self) -> Result<libc::pid_t, String> {
        prepare_profile(&self.paths.userdata).map_err(|error| format!("profile: {error}"))?;
        let data = &self.paths.data;
        let read = |name: &str| fs::read_to_string(data.join(name)).ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty());
        let url = DashboardUrl::parse(&read("url").unwrap_or_else(|| DEFAULT_URL.into())).map_err(|reason| format!("the dashboard URL {reason}"))?;
        let extra = if development(&self.paths.os_release) { read("chromium-args").map(|text| text.split_whitespace().map(String::from).collect()).unwrap_or_default() } else { Vec::new() };
        let preload = self.paths.preload.is_file().then(|| self.paths.preload.clone());
        if preload.is_none() {
            log(format!("no {}, the GPU process cannot start its sandbox", self.paths.preload.display()));
        }
        let language = ui::language(read("language").as_deref());
        let mut environment = flags::environment(Display::Wayland, Some(&language), preload.is_some());
        if let Some(zone) = read("timezone").filter(|zone| valid_time_zone(zone)) {
            environment.push(format!("TZ={zone}"));
        }
        let static_policies = fs::read(&self.paths.policies).map_err(|error| format!("{}: {error}", self.paths.policies.display()))?;
        let (commands_read, commands_write) = pipe().map_err(|error| error.to_string())?;
        let (events_read, events_write) = pipe().map_err(|error| error.to_string())?;
        let fresh = self.next_fresh;
        let cgroup = self.freezer.procs();
        self.browser_freezer = match (&self.freezer, &cgroup) {
            (Freezer::Cgroup(_), None) => {
                log("cannot open the browser's cgroup.procs, this browser freezes with SIGSTOP");
                Freezer::Signals
            }
            (freezer, _) => freezer.clone(),
        };
        let launch = Launch {
            tree: self.tree.clone(),
            profile: self.profile.clone(),
            wayland_socket: Some(cage::socket(&self.paths.cage)),
            render_node: self.paths.render_node.clone(),
            preload,
            resolv_conf: self.paths.resolv_conf.clone(),
            policies: policies::files(&static_policies, &url)?,
            arguments: flags::arguments(Display::Wayland, &url, &extra),
            environment,
            devtools: DevTools { commands: commands_read, events: events_write },
            fresh_profile: fresh,
            cgroup,
        };
        let pid = namespace::spawn(launch).map_err(|error| error.to_string())?;
        if std::mem::take(&mut self.next_fresh) {
            log("started with a fresh profile");
        }
        let mut monitor = Monitor::new(&url, self.paths.render_node.is_some(), Instant::now());
        monitor.allow_fresh_profile(!self.ladder.ready_fresh_done);
        self.url = Some(url);
        self.devtools = Some((Pipe::new(commands_write, events_read), monitor));
        self.restarting = None;
        self.pipe_closed_at = None;
        self.deliberate = false;
        self.handle_effects();
        Ok(pid)
    }

    fn browser_failed(&mut self, loaded: bool) {
        let now = boot_seconds();
        if !loaded {
            match self.ladder.failed_start(now) {
                Step::Restart => {}
                Step::FreshProfile => {
                    log(format!("{} failed starts, the next start uses a fresh profile", ladder::FRESH_AFTER_FAILED));
                    self.report_once("fresh profile");
                    self.next_fresh = true;
                }
                Step::Fallback => self.fall_back(),
            }
        }
        self.retry_later(now);
    }

    fn retry_later(&mut self, now: i64) {
        let delay = self.ladder.restart_delay(now);
        self.save_ladder();
        self.browser_next = Instant::now() + Duration::from_secs(delay);
        if delay > RESTART_DELAY.as_secs() {
            log(format!("next browser start in {delay} s"));
        }
    }

    fn save_ladder(&self) {
        if let Err(error) = write_atomic(&self.paths.run.join(LADDER), &self.ladder.render()) {
            log(format!("{LADDER}: {error}"));
        }
    }

    fn reap(&mut self) {
        let mut exited = Vec::new();
        loop {
            let mut status = 0;
            let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
            if pid <= 0 {
                break;
            }
            exited.push((pid, status));
        }
        exited.sort_by_key(|(pid, _)| Some(*pid) != self.cage);
        for (pid, status) in exited {
            if Some(pid) == self.cage {
                log(format!("cage {pid} exited ({})", describe(status)));
                self.cage = None;
                self.cage_ready = false;
                if !STOP.load(Ordering::SeqCst) && !self.fallback {
                    self.cage_failed();
                }
                if let Some(browser) = self.browser {
                    self.deliberate = true;
                    self.thaw("cage exited");
                    unsafe { libc::kill(browser, libc::SIGTERM) };
                }
                if let Some(ui) = self.ui {
                    unsafe { libc::kill(ui, libc::SIGTERM) };
                }
            } else if Some(pid) == self.ui {
                log(format!("wallview-ui {pid} exited ({})", describe(status)));
                self.ui = None;
                let now = Instant::now();
                if STOP.load(Ordering::SeqCst) || !self.cage.is_some_and(running) || !self.cage_ready {
                    self.ui_next = now + RESTART_DELAY;
                } else {
                    self.ui_failed(now);
                }
            } else if Some(pid) == self.browser {
                log(format!("browser namespace {pid} exited ({})", describe(status)));
                let loaded = self.devtools.as_ref().is_some_and(|(_, monitor)| monitor.ever_loaded());
                self.browser = None;
                self.devtools = None;
                self.restarting = None;
                self.pipe_closed_at = None;
                self.agent_send("browser-exited".into());
                let cage_gone = self.cage.is_none() || !self.cage_ready;
                if std::mem::take(&mut self.deliberate) || cage_gone {
                    self.browser_next = Instant::now() + RESTART_DELAY;
                } else {
                    self.browser_failed(loaded);
                }
                if self.held {
                    self.agent_send("held".into());
                }
                self.write_status();
            }
        }
        if let (Some(pid), Some(deadline)) = (self.browser, self.restarting) {
            if let Some(next) = kill_due(deadline, Instant::now()) {
                log(format!("browser namespace {pid} still running after {STOP_SECONDS} s, killing"));
                unsafe { libc::kill(pid, libc::SIGKILL) };
                self.restarting = Some(next);
            }
        }
        if self.cage.is_some() && !self.cage_ready && Instant::now() >= self.cage_next {
            log(format!("cage made no socket within {CAGE_SOCKET_SECONDS} s"));
            self.signal_cage(libc::SIGKILL);
        }
    }

    fn signal_cage(&self, signal: libc::c_int) {
        if let Some(pid) = self.cage {
            unsafe { libc::kill(pid, signal) };
        }
    }

    fn sleep(&mut self, timeout: Duration) {
        let now = Instant::now();
        let mut timeout = match &self.devtools {
            Some((pipe, monitor)) if !pipe.is_closed() && self.frozen.is_none() => timeout.min(monitor.next_deadline().saturating_duration_since(now)),
            _ => timeout,
        };
        if let Some(at) = self.agent.next_deadline() {
            timeout = timeout.min(at.saturating_duration_since(now));
        }
        let mut fds = vec![libc::pollfd { fd: self.wake.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
        if let Some((pipe, _)) = &self.devtools {
            if let Some(fd) = pipe.events_fd() {
                fds.push(libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
            }
            if let Some(fd) = pipe.commands_fd() {
                fds.push(libc::pollfd { fd, events: libc::POLLOUT, revents: 0 });
            }
        }
        if let Some(fd) = self.agent.fd() {
            fds.push(libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
        }
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout.as_micros().div_ceil(1000) as libc::c_int) };
        let mut buffer = [0u8; 4096];
        while unsafe { libc::read(self.wake.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
        let now = Instant::now();
        let events = self.agent.read(now);
        self.agent_events(events);
        let mut closed = false;
        if let Some((pipe, monitor)) = &mut self.devtools {
            pipe.flush();
            for message in pipe.read() {
                monitor.message(&message, now);
            }
            closed = pipe.is_closed();
            if !closed {
                monitor.tick(now);
            }
        }
        self.handle_effects();
        if closed {
            let since = *self.pipe_closed_at.get_or_insert(now);
            self.reap();
            if self.devtools.is_some() && pipe_close_due(since, Instant::now()) {
                self.restart(false, "the DevTools pipe closed");
            }
        }
    }

    fn agent_send(&mut self, line: String) {
        if let Some(agent::Event::Lost) = self.agent.send(&line, Instant::now()) {
            self.agent_lost();
        }
    }

    fn agent_events(&mut self, events: Vec<agent::Event>) {
        for event in events {
            match event {
                agent::Event::Connected => self.agent_connected(),
                agent::Event::Lost => self.agent_lost(),
                agent::Event::Command(command) => self.agent_command(command),
            }
        }
    }

    fn agent_connected(&mut self) {
        log("connected to the agent");
        let hello = self.devtools.as_ref().filter(|_| self.browser.is_some()).map_or_else(|| "hello chromium".to_string(), |(_, monitor)| monitor.hello());
        self.agent_send(hello);
        if self.frozen.as_ref().is_some_and(|frozen| frozen.confirmed) {
            self.agent_send("frozen".into());
        } else if (self.held || self.gate.is_some()) && self.browser.is_none() {
            self.agent_send("held".into());
        }
        if self.start_failing {
            self.agent_send("start-failing".into());
        }
    }

    fn report_failing(&mut self) {
        let failing = self.ladder.failing(boot_seconds());
        if failing != self.start_failing {
            self.start_failing = failing;
            if failing {
                log(format!("{} failed starts in {} minutes", ladder::FAILING_STARTS, ladder::WINDOW / 60));
            }
            self.agent_send(if failing { "start-failing" } else { "start-ok" }.into());
        }
    }

    fn agent_lost(&mut self) {
        log("lost the agent, releasing every hold");
        self.thaw("the agent's connection dropped");
        if std::mem::take(&mut self.held) {
            self.browser_next = Instant::now();
            self.write_status();
        }
    }

    fn agent_command(&mut self, command: agent::Command) {
        let now = Instant::now();
        match command {
            agent::Command::Navigate(target) => {
                let accepted = self.url.as_ref().is_some_and(|url| url.accepts(&target));
                let sent = accepted && self.frozen.is_none() && self.devtools.as_mut().is_some_and(|(_, monitor)| monitor.navigate(&target));
                if !accepted {
                    log("navigate refused: not the dashboard path or the pair page of the configured origin");
                } else if !sent {
                    log("navigate ignored: no page to navigate");
                }
            }
            agent::Command::Reload => {
                if self.frozen.is_some() || !self.devtools.as_mut().is_some_and(|(_, monitor)| monitor.reload()) {
                    log("reload ignored: no page to reload");
                }
            }
            agent::Command::Ping(id) => {
                if self.frozen.is_none() {
                    if let Some((_, monitor)) = &mut self.devtools {
                        monitor.agent_ping(id);
                    }
                }
            }
            agent::Command::Freeze => self.freeze(now),
            agent::Command::Thaw => self.thaw("thaw"),
            agent::Command::StopBrowser => {
                log("stop-browser: holding the browser");
                self.held = true;
                if self.browser.is_some() {
                    self.restart(true, "stop-browser");
                } else {
                    self.agent_send("held".into());
                }
                self.write_status();
            }
            agent::Command::StartBrowser => {
                if std::mem::take(&mut self.held) {
                    log("start-browser: the hold ends");
                    self.browser_next = now;
                    self.write_status();
                }
            }
            agent::Command::RestartBrowser { fresh } => {
                self.held = false;
                self.next_fresh |= fresh;
                if self.browser.is_some() {
                    self.restart(true, if fresh { "restart-browser with a fresh profile" } else { "restart-browser" });
                } else {
                    self.browser_next = now;
                }
                self.write_status();
            }
        }
        self.handle_effects();
    }

    fn freeze(&mut self, now: Instant) {
        if self.frozen.is_some() {
            return;
        }
        match (self.browser, &mut self.devtools) {
            (Some(init), Some((_, monitor))) if self.restarting.is_none() => {
                monitor.pause();
                self.browser_freezer.freeze(init);
                self.frozen = Some(Frozen { since: now, applied: true, confirmed: false });
                log(format!("freezing the browser ({})", self.browser_freezer.name()));
            }
            (Some(_), devtools) => {
                if let Some((_, monitor)) = devtools {
                    monitor.pause();
                }
                self.frozen = Some(Frozen { since: now, applied: false, confirmed: false });
                log("freeze: the browser is stopping, frozen once it has exited");
            }
            (None, _) => {
                self.frozen = Some(Frozen { since: now, applied: false, confirmed: true });
                log("frozen: no browser runs, its start waits for the thaw");
                self.agent_send("frozen".into());
            }
        }
        self.write_status();
    }

    fn thaw(&mut self, reason: &str) {
        let Some(frozen) = self.frozen.take() else { return };
        if frozen.applied {
            self.browser_freezer.thaw(self.browser);
        }
        log(format!("thawed: {reason}"));
        if let Some((_, monitor)) = &mut self.devtools {
            monitor.resume(Instant::now());
        }
        self.write_status();
    }

    fn check_freeze(&mut self, now: Instant) {
        let Some(frozen) = &self.frozen else { return };
        if now >= frozen.since + FREEZE_LIMIT {
            self.thaw("frozen for 90 s");
            return;
        }
        if frozen.confirmed {
            return;
        }
        let done = match self.browser {
            None => true,
            Some(init) => frozen.applied && self.browser_freezer.frozen(init),
        };
        if done {
            if let Some(frozen) = &mut self.frozen {
                frozen.confirmed = true;
            }
            log(if self.browser.is_some() { "the browser is frozen" } else { "frozen: no browser runs, its start waits for the thaw" });
            self.agent_send("frozen".into());
            self.write_status();
        }
    }

    fn check_memory(&mut self, now: Instant) {
        if now < self.next_memory {
            return;
        }
        self.next_memory = now + MEMORY_INTERVAL;
        if self.frozen.is_some() || self.browser.is_none() || self.memory_reloaded.is_some_and(|at| now < at + MEMORY_RELOAD_INTERVAL) {
            return;
        }
        let Some(available) = fs::read_to_string(&self.paths.meminfo).ok().and_then(|text| mem_available_kb(&text)) else { return };
        if available >= LOW_MEMORY_KB {
            return;
        }
        if self.devtools.as_mut().is_some_and(|(_, monitor)| monitor.reload()) {
            log(format!("MemAvailable {} MB, reloading the page", available / 1024));
            self.memory_reloaded = Some(now);
            self.report_once("low memory reload");
            self.handle_effects();
        }
    }

    fn check_dashboard_time(&mut self, now: Instant) {
        let Some(since) = self.devtools.as_ref().and_then(|(_, monitor)| monitor.dashboard_since()) else { return };
        if self.frozen.is_none() && self.ladder.on_dashboard(now.saturating_duration_since(since).as_secs() as i64) {
            log("30 minutes on the dashboard, the ladder counters are reset");
            self.save_ladder();
        }
    }

    fn hold_heartbeat(&mut self, now: Instant) {
        let holding = self.frozen.is_some() || (self.browser.is_none() && (self.held || self.gate.is_some()));
        if !holding || now < self.next_heartbeat {
            return;
        }
        self.next_heartbeat = now + HOLD_HEARTBEAT;
        self.write_heartbeat();
        self.write_status();
    }

    fn write_heartbeat(&self) {
        if let Err(error) = write_atomic(&self.paths.run.join(HEARTBEAT), &format!("{} {}\n", boot_seconds(), std::process::id())) {
            log(format!("heartbeat: {error}"));
        }
    }

    fn report_once(&mut self, detail: &'static str) {
        if self.incidents.due(detail, Instant::now()) {
            report(&self.paths.event, "warning", detail);
        } else {
            log(format!("{detail}, incident not reported again within {} s", INCIDENT_INTERVAL.as_secs()));
        }
    }

    fn handle_effects(&mut self) {
        let Some((_, monitor)) = &mut self.devtools else { return };
        let effects = monitor.take_effects();
        let mut status = false;
        for effect in effects {
            match effect {
                Effect::Send(message) => {
                    if let Some((pipe, _)) = &mut self.devtools {
                        pipe.send(&message);
                    }
                }
                Effect::Heartbeat => {
                    if self.frozen.is_none() {
                        self.write_heartbeat();
                    }
                    status = true;
                }
                Effect::StatusChanged => status = true,
                Effect::KillRenderers => {
                    if let Some(init) = self.browser {
                        let killed = kill_renderers(init);
                        log(format!("the page does not answer, killing {killed} renderer processes"));
                        if let Some(reason) = after_kill(killed) {
                            self.restart(false, reason);
                        }
                    }
                }
                Effect::Restart(reason) => self.restart(false, reason),
                Effect::Incident(detail) => self.report_once(detail),
                Effect::Log(message) => log(message),
                Effect::Agent(line) => self.agent_send(line),
                Effect::Loaded => {
                    self.ladder.loaded(boot_seconds());
                    self.save_ladder();
                }
                Effect::Crashed => {
                    let now = Instant::now();
                    self.crashes.retain(|at| now.duration_since(*at) < CRASH_WINDOW);
                    self.crashes.push(now);
                    if self.crashes.len() >= CRASH_LIMIT {
                        self.crashes.clear();
                        self.restart(false, "the kiosk page keeps crashing");
                    }
                }
                Effect::FreshProfile => {
                    if self.ladder.take_ready_fresh() {
                        self.save_ladder();
                        self.report_once("fresh profile");
                        self.next_fresh = true;
                        self.restart(true, "the dashboard missed its ready signal three times, fresh profile");
                    }
                }
            }
        }
        if status {
            self.write_status();
        }
    }

    fn restart(&mut self, deliberate: bool, reason: &str) {
        if STOP.load(Ordering::SeqCst) {
            return;
        }
        self.deliberate |= deliberate;
        if self.restarting.is_some() {
            return;
        }
        if let Some(init) = self.browser {
            log(format!("{reason}, restarting the browser"));
            self.thaw("the browser restarts");
            unsafe { libc::kill(init, libc::SIGTERM) };
            self.restarting = Some(Instant::now() + Duration::from_secs(STOP_SECONDS));
        }
    }

    fn write_status(&self) {
        let running = self.browser.is_some() && self.devtools.is_some();
        let state = if self.frozen.is_some() {
            "frozen"
        } else if running {
            "running"
        } else if self.held || self.gate.is_some() {
            "held"
        } else {
            "stopped"
        };
        let (page, compositing, loaded) = match (&self.devtools, running) {
            (Some((_, monitor)), true) => (monitor.page().name(), monitor.compositing().name(), monitor.document_loaded()),
            _ => ("starting", "unknown", false),
        };
        let text = format!("engine=chromium\nstate={state}\npage={page}\nloaded={}\ncompositing={compositing}\ntime={}\n", u8::from(loaded), boot_seconds());
        if let Err(error) = write_atomic(&self.paths.run.join(STATUS), &text) {
            log(format!("status: {error}"));
        }
    }

    fn stop(&mut self) {
        log("stopping");
        self.thaw("stopping");
        if let Some(pid) = self.browser {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        if let Some(pid) = self.ui {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        self.signal_cage(libc::SIGTERM);
        let deadline = Instant::now() + Duration::from_secs(STOP_SECONDS);
        while self.browser.is_some() || self.cage.is_some() || self.ui.is_some() {
            if Instant::now() >= deadline {
                log(format!("still running after {STOP_SECONDS} s, killing"));
                for pid in self.browser.iter().chain(self.cage.iter()).chain(self.ui.iter()) {
                    unsafe { libc::kill(*pid, libc::SIGKILL) };
                }
                let mut status = 0;
                for pid in self.browser.take().into_iter().chain(self.cage.take()).chain(self.ui.take()) {
                    unsafe { libc::waitpid(pid, &mut status, 0) };
                }
                break;
            }
            self.deliberate = true;
            self.reap();
            let mut fd = libc::pollfd { fd: self.wake.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut fd, 1, 100) };
            let mut buffer = [0u8; 64];
            while unsafe { libc::read(self.wake.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
        }
    }
}

fn kill_due(deadline: Instant, now: Instant) -> Option<Instant> {
    (now >= deadline).then(|| deadline + Duration::from_secs(STOP_SECONDS))
}

fn pipe_close_due(closed_at: Instant, now: Instant) -> bool {
    now >= closed_at + PIPE_GRACE
}

fn after_kill(killed: usize) -> Option<&'static str> {
    (killed == 0).then_some("no renderer process to kill")
}

fn running(pid: libc::pid_t) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !zombie(&stat))
}

fn zombie(stat: &str) -> bool {
    stat.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with('Z'))
}

fn mem_available_kb(meminfo: &str) -> Option<u64> {
    meminfo.lines().find_map(|line| line.strip_prefix("MemAvailable:")).and_then(|rest| rest.split_whitespace().next()).and_then(|value| value.parse().ok())
}

fn describe(status: libc::c_int) -> String {
    if libc::WIFEXITED(status) {
        format!("status {}", libc::WEXITSTATUS(status))
    } else {
        format!("signal {}", libc::WTERMSIG(status))
    }
}

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    sys::check(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) })?;
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

struct Lock {
    path: PathBuf,
    _file: File,
}

impl Lock {
    fn take(path: PathBuf) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).create(true).mode(0o644).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&path)?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::other("another supervisor holds the lock"));
        }
        let line = format!("{}\n", std::process::id());
        file.write_all_at(line.as_bytes(), 0)?;
        file.set_len(line.len() as u64)?;
        Ok(Self { path, _file: file })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

struct Published {
    run: PathBuf,
}

impl Published {
    fn clear(run: &Path) -> Self {
        let published = Self { run: run.to_path_buf() };
        published.remove();
        published
    }

    fn remove(&self) {
        for name in [HEARTBEAT, STATUS] {
            let _ = fs::remove_file(self.run.join(name));
        }
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        self.remove();
    }
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o644).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&temporary)?;
    io::Write::write_all(&mut file, text.as_bytes())?;
    fs::rename(&temporary, path)
}

fn unavailable(run: &Path, reason: Fallback) -> i32 {
    if let Err(error) = write_atomic(&run.join(WEBKIT_THIS_BOOT), &format!("{}\n", reason.name())) {
        log(format!("{WEBKIT_THIS_BOOT}: {error}"));
    }
    UNAVAILABLE
}

fn boot_seconds() -> i64 {
    let mut now: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) };
    now.tv_sec as i64
}

fn report(event: &Path, severity: &str, detail: &str) {
    let spawned = Command::new(event).args(["browser_recovery", severity, detail]).stdin(Stdio::null()).stdout(Stdio::null()).spawn();
    if let Err(error) = spawned {
        log(format!("{}: {error}", event.display()));
    }
}

fn kill_renderers(init: libc::pid_t) -> usize {
    let renderers = renderer_pids(init, &freezer::process_parents(), |pid| fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default());
    renderers.into_iter().filter(|pid| unsafe { libc::kill(*pid, libc::SIGKILL) } == 0).count()
}

fn renderer_pids(init: libc::pid_t, parents: &std::collections::HashMap<libc::pid_t, libc::pid_t>, cmdline: impl Fn(libc::pid_t) -> Vec<u8>) -> Vec<libc::pid_t> {
    freezer::descendants(init, parents).into_iter().filter(|pid| cmdline(*pid).split(|byte| *byte == 0 || *byte == b' ').any(|argument| argument == b"--type=renderer")).collect()
}

fn install_signals() -> io::Result<OwnedFd> {
    let (read, write) = pipe()?;
    for fd in [&read, &write] {
        sys::check(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) })?;
    }
    WAKE.store(write.as_raw_fd(), Ordering::SeqCst);
    std::mem::forget(write);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGCHLD] {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = wake as extern "C" fn(libc::c_int) as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART | libc::SA_NOCLDSTOP;
        sys::check(unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) })?;
    }
    Ok(read)
}

fn wait_for(wake: &OwnedFd, mut done: impl FnMut() -> bool) -> bool {
    while !done() {
        if STOP.load(Ordering::SeqCst) {
            return false;
        }
        let mut fd = libc::pollfd { fd: wake.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        unsafe { libc::poll(&mut fd, 1, 1000) };
        let mut buffer = [0u8; 64];
        while unsafe { libc::read(wake.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
    }
    !STOP.load(Ordering::SeqCst)
}

pub fn development(os_release: &Path) -> bool {
    fs::read_to_string(os_release).is_ok_and(|text| text.lines().any(|line| line.trim() == "WALLVIEW_VARIANT=dev"))
}

fn has_chromium(tree: &Path) -> bool {
    tree.join(layout::CHROMIUM.trim_start_matches('/')).is_file()
}

fn find_tree(paths: &Paths) -> Result<Option<PathBuf>, (Fallback, io::Error)> {
    if let Some(tree) = &paths.tree {
        return Ok(has_chromium(tree).then(|| tree.clone()));
    }
    if has_chromium(Path::new(SLOT_TREE)) {
        return Ok(Some(SLOT_TREE.into()));
    }
    if !development(&paths.os_release) {
        return Ok(None);
    }
    let file = paths.userdata.join(OVERRIDE_FILE);
    let status = match fs::symlink_metadata(&file) {
        Ok(status) => status,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err((Fallback::Tree, error)),
    };
    if !status.file_type().is_file() || status.uid() != 0 || status.mode() & 0o022 != 0 {
        let error = io::Error::new(io::ErrorKind::InvalidInput, format!("{} is not a root-owned file writable only by root", file.display()));
        return Err((Fallback::Override, error));
    }
    let target = paths.run.join(OVERRIDE_MOUNT);
    mount_override(&file, &target).map_err(|error| (Fallback::Tree, error))?;
    if !has_chromium(&target) {
        return Err((Fallback::Tree, io::Error::new(io::ErrorKind::InvalidData, format!("{} holds no Chromium", file.display()))));
    }
    Ok(Some(target))
}

fn mount_override(file: &Path, target: &Path) -> io::Result<()> {
    if mounted(target)? {
        return Ok(());
    }
    fs::create_dir_all(target)?;
    let output = Command::new("mount").args(["-t", "erofs", "-o", "ro,nosuid,nodev,loop"]).arg(file).arg(target).output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("mount {}: {}", file.display(), String::from_utf8_lossy(&output.stderr).trim())));
    }
    log(format!("development override {} mounted", file.display()));
    Ok(())
}

fn mounted(target: &Path) -> io::Result<bool> {
    let target = target.to_string_lossy();
    Ok(fs::read_to_string("/proc/self/mountinfo")?.lines().any(|line| line.split(' ').nth(4) == Some(&target)))
}

fn prepare_profile(userdata: &Path) -> io::Result<PathBuf> {
    let browser = userdata.join("browser");
    ensure_directory(&browser, 0, 0)?;
    let profile = browser.join("chromium");
    ensure_directory(&profile, layout::KIOSK_UID, layout::KIOSK_GID)?;
    Ok(profile)
}

fn ensure_directory(path: &Path, uid: libc::uid_t, gid: libc::gid_t) -> io::Result<()> {
    let status = match fs::symlink_metadata(path) {
        Ok(status) => status,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let c_path = sys::path(path)?;
            sys::check(unsafe { libc::mkdir(c_path.as_ptr(), 0o700) })?;
            sys::check(unsafe { libc::chown(c_path.as_ptr(), uid, gid) })?;
            fs::symlink_metadata(path)?
        }
        Err(error) => return Err(error),
    };
    if !status.file_type().is_dir() || status.uid() != uid {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is not a directory owned by uid {uid}", path.display())));
    }
    if status.mode() & 0o7777 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn ensure_file(path: &Path) -> io::Result<()> {
    OpenOptions::new().write(true).create(true).mode(0o644).custom_flags(libc::O_CLOEXEC).open(path).map(drop)
}

fn valid_time_zone(zone: &str) -> bool {
    !zone.is_empty()
        && zone.len() <= 64
        && !zone.starts_with([':', '/'])
        && !zone.contains("..")
        && zone.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b',' | b'.' | b':' | b'/' | b'<' | b'>' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_zones() {
        assert!(valid_time_zone("CET-1CEST,M3.5.0,M10.5.0/3"));
        assert!(valid_time_zone("Europe/Prague"));
        assert!(valid_time_zone("<+0530>-5:30"));
        assert!(!valid_time_zone(""));
        assert!(!valid_time_zone("/etc/passwd"));
        assert!(!valid_time_zone(":Europe/Prague"));
        assert!(!valid_time_zone("../../etc/x"));
        assert!(!valid_time_zone("Europe/Prague\n"));
    }

    #[test]
    fn the_reason_for_webkit_is_written_for_this_boot() {
        let run = std::env::temp_dir().join(format!("wallview-kiosk-fallback-{}", std::process::id()));
        fs::create_dir_all(&run).unwrap();
        for (reason, text) in [
            (Fallback::Userdata, "userdata\n"),
            (Fallback::Tree, "tree\n"),
            (Fallback::Override, "override\n"),
            (Fallback::Profile, "profile\n"),
            (Fallback::Display, "display\n"),
            (Fallback::Failing, "failing\n"),
        ] {
            assert_eq!(unavailable(&run, reason), UNAVAILABLE);
            assert_eq!(fs::read_to_string(run.join(WEBKIT_THIS_BOOT)).unwrap(), text);
        }
        assert!(!run.join("kiosk-webkit.tmp").exists());
        fs::remove_dir_all(&run).unwrap();
    }

    #[test]
    fn a_closed_pipe_waits_for_the_exit_before_restarting() {
        let closed = Instant::now();
        assert!(!pipe_close_due(closed, closed + Duration::from_millis(1999)));
        assert!(pipe_close_due(closed, closed + PIPE_GRACE));
    }

    #[test]
    fn a_restart_sigkills_every_thirty_seconds() {
        let deadline = Instant::now();
        assert_eq!(kill_due(deadline, deadline - Duration::from_secs(1)), None);
        let next = kill_due(deadline, deadline).unwrap();
        assert_eq!(next, deadline + Duration::from_secs(STOP_SECONDS));
        assert_eq!(kill_due(next, next + Duration::from_secs(1)), Some(next + Duration::from_secs(STOP_SECONDS)));
    }

    #[test]
    fn a_hang_kill_that_kills_nothing_restarts() {
        assert_eq!(after_kill(0), Some("no renderer process to kill"));
        assert_eq!(after_kill(2), None);
        let parents = std::collections::HashMap::from([(10, 1), (11, 10), (12, 11), (13, 11), (14, 13), (20, 1)]);
        let cmdline = |pid: libc::pid_t| match pid {
            12 => b"/usr/lib/chromium/chromium --type=renderer --lang=en".to_vec(),
            14 => b"/usr/lib/chromium/chromium\0--type=renderer".to_vec(),
            20 => b"chromium --type=renderer".to_vec(),
            _ => b"chromium --type=gpu-process".to_vec(),
        };
        assert_eq!(renderer_pids(10, &parents, cmdline), vec![12, 14]);
        assert!(renderer_pids(20, &parents, |_| b"chromium --type=renderer".to_vec()).is_empty());
    }

    #[test]
    fn reads_mem_available() {
        assert_eq!(mem_available_kb("MemTotal:  2000000 kB\nMemFree:  10 kB\nMemAvailable:   98304 kB\n"), Some(98304));
        assert_eq!(mem_available_kb("MemTotal: 1 kB\n"), None);
    }

    #[test]
    fn tells_a_zombie_from_a_running_process() {
        assert!(zombie("812 (cage) Z 1 812 812 0 -1"));
        assert!(!zombie("812 (a) Z) S 1 812 812 0 -1"));
        assert!(!zombie("812 (cage) S 1 812 812 0 -1"));
    }

    #[test]
    fn variant() {
        let directory = std::env::temp_dir().join(format!("wallview-kiosk-variant-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let file = directory.join("os-release");
        fs::write(&file, "NAME=WallView\nWALLVIEW_VARIANT=dev\n").unwrap();
        assert!(development(&file));
        fs::write(&file, "NAME=WallView\nWALLVIEW_VARIANT=release\n").unwrap();
        assert!(!development(&file));
        fs::remove_dir_all(&directory).unwrap();
    }
}
