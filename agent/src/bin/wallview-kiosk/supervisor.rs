use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

use crate::cage::{self, Settings};
use crate::devtools::Pipe;
use crate::flags::{self, Display};
use crate::monitor::{Effect, Incidents, Monitor, INCIDENT_INTERVAL};
use crate::namespace::{self, DevTools, Launch};
use crate::url::DashboardUrl;
use crate::{layout, policies, sys};

pub const UNAVAILABLE: i32 = 3;

const DEFAULT_URL: &str = "http://homeassistant.local:8123";
const SLOT_TREE: &str = "/usr/lib/wallview/chromium";
const OVERRIDE_FILE: &str = "chromium.erofs";
const OVERRIDE_MOUNT: &str = "chromium";
const CAGE_SOCKET_SECONDS: u64 = 20;
const CAGE_FAILURES: usize = 3;
const CAGE_FAILURE_WINDOW: Duration = Duration::from_secs(600);
const CAGE_BACKOFF: Duration = Duration::from_secs(60);
const RESTART_DELAY: Duration = Duration::from_secs(2);
const STOP_SECONDS: u64 = 30;
const USERDATA_SECONDS: u64 = 120;
const HEARTBEAT: &str = "browser.alive";
const STATUS: &str = "kiosk-status";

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
    pub event: PathBuf,
    pub display: bool,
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
        return Ok(UNAVAILABLE);
    }
    let tree = match find_tree(&paths) {
        Ok(Some(tree)) => tree,
        Ok(None) => {
            log("no Chromium tree");
            return Ok(UNAVAILABLE);
        }
        Err(error) => {
            log(format!("Chromium tree: {error}"));
            return Ok(UNAVAILABLE);
        }
    };
    let profile = match prepare_profile(&paths.userdata) {
        Ok(profile) => profile,
        Err(error) => {
            log(format!("profile: {error}"));
            return Ok(UNAVAILABLE);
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
                return Ok(UNAVAILABLE);
            }
        }
        if paths.render_node.is_none() {
            paths.render_node = cage::render_node().ok().flatten();
        }
    }
    let mut supervisor = Supervisor { paths, tree, profile, wake: wake_read, cage: None, cage_ready: false, cage_failures: Vec::new(), cage_next: Instant::now(), browser: None, browser_next: Instant::now(), restarting: None, devtools: None, incidents: Incidents::default(), splash_dropped: false };
    supervisor.serve();
    Ok(0)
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
    browser: Option<libc::pid_t>,
    browser_next: Instant,
    restarting: Option<Instant>,
    incidents: Incidents,
    devtools: Option<(Pipe, Monitor)>,
    splash_dropped: bool,
}

impl Supervisor {
    fn serve(&mut self) {
        while !STOP.load(Ordering::SeqCst) {
            self.reap();
            let now = Instant::now();
            if self.cage.is_none() && now >= self.cage_next {
                self.start_cage();
            }
            if let Some(pid) = self.cage.filter(|_| !self.cage_ready) {
                if cage::socket_ready(&self.paths.cage) {
                    self.cage_ready = true;
                    log(format!("cage {pid} is ready"));
                }
            }
            if self.cage_ready && self.browser.is_none() && now >= self.browser_next && !STOP.load(Ordering::SeqCst) {
                self.start_browser();
            }
            self.sleep(Duration::from_millis(if self.cage_ready { 1000 } else { 100 }));
        }
        self.stop();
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
        let started = cage::prepare_runtime_directory(&self.paths.cage.runtime_directory).and_then(|()| cage::spawn(&self.paths.cage));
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

    fn cage_failed(&mut self) {
        let now = Instant::now();
        self.cage_failures.retain(|at| now.duration_since(*at) < CAGE_FAILURE_WINDOW);
        self.cage_failures.push(now);
        let delay = if self.cage_failures.len() >= CAGE_FAILURES { CAGE_BACKOFF } else { RESTART_DELAY };
        if self.cage_failures.len() == CAGE_FAILURES {
            log(format!("cage failed {CAGE_FAILURES} times in {} minutes", CAGE_FAILURE_WINDOW.as_secs() / 60));
        }
        self.cage_next = now + delay;
    }

    fn start_browser(&mut self) {
        match self.launch() {
            Ok(pid) => {
                log(format!("browser namespace {pid} started"));
                self.browser = Some(pid);
                self.write_status();
            }
            Err(error) => {
                log(format!("browser: {error}"));
                self.browser_next = Instant::now() + RESTART_DELAY;
            }
        }
    }

    fn launch(&mut self) -> Result<libc::pid_t, String> {
        prepare_profile(&self.paths.userdata).map_err(|error| format!("profile: {error}"))?;
        let data = &self.paths.data;
        let read = |name: &str| fs::read_to_string(data.join(name)).ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty());
        let url = DashboardUrl::parse(&read("url").unwrap_or_else(|| DEFAULT_URL.into())).map_err(|reason| format!("the dashboard URL {reason}"))?;
        let extra = if development(&self.paths.os_release) { read("chromium-args").map(|text| text.split_whitespace().map(String::from).collect()).unwrap_or_default() } else { Vec::new() };
        let mut environment = flags::environment(Display::Wayland, read("language").as_deref());
        if let Some(zone) = read("timezone").filter(|zone| valid_time_zone(zone)) {
            environment.push(format!("TZ={zone}"));
        }
        let static_policies = fs::read(&self.paths.policies).map_err(|error| format!("{}: {error}", self.paths.policies.display()))?;
        let (commands_read, commands_write) = pipe().map_err(|error| error.to_string())?;
        let (events_read, events_write) = pipe().map_err(|error| error.to_string())?;
        let launch = Launch {
            tree: self.tree.clone(),
            profile: self.profile.clone(),
            wayland_socket: Some(cage::socket(&self.paths.cage)),
            render_node: self.paths.render_node.clone(),
            resolv_conf: self.paths.resolv_conf.clone(),
            policies: policies::files(&static_policies, &url)?,
            arguments: flags::arguments(Display::Wayland, &url, &extra),
            environment,
            devtools: DevTools { commands: commands_read, events: events_write },
            fresh_profile: false,
        };
        let pid = namespace::spawn(launch).map_err(|error| error.to_string())?;
        let monitor = Monitor::new(&url, self.paths.render_node.is_some(), Instant::now());
        self.devtools = Some((Pipe::new(commands_write, events_read), monitor));
        self.restarting = None;
        self.handle_effects();
        Ok(pid)
    }

    fn reap(&mut self) {
        loop {
            let mut status = 0;
            let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
            if pid <= 0 {
                break;
            }
            if Some(pid) == self.cage {
                log(format!("cage {pid} exited ({})", describe(status)));
                self.cage = None;
                self.cage_ready = false;
                self.cage_failed();
                if let Some(browser) = self.browser {
                    unsafe { libc::kill(browser, libc::SIGTERM) };
                }
            } else if Some(pid) == self.browser {
                log(format!("browser namespace {pid} exited ({})", describe(status)));
                self.browser = None;
                self.devtools = None;
                self.restarting = None;
                self.browser_next = Instant::now() + RESTART_DELAY;
                self.write_status();
            }
        }
        if let (Some(pid), Some(deadline)) = (self.browser, self.restarting) {
            if Instant::now() >= deadline {
                log(format!("browser namespace {pid} still running after {STOP_SECONDS} s, killing"));
                unsafe { libc::kill(pid, libc::SIGKILL) };
                self.restarting = Some(deadline + Duration::from_secs(STOP_SECONDS));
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
        let timeout = match &self.devtools {
            Some((pipe, monitor)) if !pipe.is_closed() => timeout.min(monitor.next_deadline().saturating_duration_since(now)),
            _ => timeout,
        };
        let mut fds = vec![libc::pollfd { fd: self.wake.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
        if let Some((pipe, _)) = &self.devtools {
            if let Some(fd) = pipe.events_fd() {
                fds.push(libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
            }
            if let Some(fd) = pipe.commands_fd() {
                fds.push(libc::pollfd { fd, events: libc::POLLOUT, revents: 0 });
            }
        }
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout.as_micros().div_ceil(1000) as libc::c_int) };
        let mut buffer = [0u8; 4096];
        while unsafe { libc::read(self.wake.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
        let mut closed = false;
        if let Some((pipe, monitor)) = &mut self.devtools {
            pipe.flush();
            let now = Instant::now();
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
            self.reap();
            if self.devtools.is_some() {
                self.restart("the DevTools pipe closed");
            }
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
                    if let Err(error) = write_atomic(&self.paths.run.join(HEARTBEAT), &format!("{} {}\n", boot_seconds(), std::process::id())) {
                        log(format!("heartbeat: {error}"));
                    }
                    status = true;
                }
                Effect::StatusChanged => status = true,
                Effect::KillRenderers => {
                    if let Some(init) = self.browser {
                        let killed = kill_renderers(init);
                        log(format!("the page does not answer, killing {killed} renderer processes"));
                        if killed == 0 {
                            self.restart("no renderer process to kill");
                        }
                    }
                }
                Effect::Restart(reason) => self.restart(reason),
                Effect::Incident(detail) => {
                    if self.incidents.due(detail, Instant::now()) {
                        report(&self.paths.event, detail);
                    } else {
                        log(format!("{detail}, incident not reported again within {} s", INCIDENT_INTERVAL.as_secs()));
                    }
                }
                Effect::Log(message) => log(message),
            }
        }
        if status {
            self.write_status();
        }
    }

    fn restart(&mut self, reason: &str) {
        if STOP.load(Ordering::SeqCst) || self.restarting.is_some() {
            return;
        }
        if let Some(init) = self.browser {
            log(format!("{reason}, restarting the browser"));
            unsafe { libc::kill(init, libc::SIGTERM) };
            self.restarting = Some(Instant::now() + Duration::from_secs(STOP_SECONDS));
        }
    }

    fn write_status(&self) {
        let (state, page, compositing) = match (&self.devtools, self.browser) {
            (Some((_, monitor)), Some(_)) => ("running", monitor.page().name(), monitor.compositing().name()),
            _ => ("stopped", "starting", "unknown"),
        };
        let text = format!("engine=chromium\nstate={state}\npage={page}\ncompositing={compositing}\ntime={}\n", boot_seconds());
        if let Err(error) = write_atomic(&self.paths.run.join(STATUS), &text) {
            log(format!("status: {error}"));
        }
    }

    fn stop(&mut self) {
        log("stopping");
        if let Some(pid) = self.browser {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        self.signal_cage(libc::SIGTERM);
        let deadline = Instant::now() + Duration::from_secs(STOP_SECONDS);
        while self.browser.is_some() || self.cage.is_some() {
            if Instant::now() >= deadline {
                log(format!("still running after {STOP_SECONDS} s, killing"));
                for pid in self.browser.iter().chain(self.cage.iter()) {
                    unsafe { libc::kill(*pid, libc::SIGKILL) };
                }
                let mut status = 0;
                for pid in self.browser.take().into_iter().chain(self.cage.take()) {
                    unsafe { libc::waitpid(pid, &mut status, 0) };
                }
                break;
            }
            self.reap();
            self.sleep(Duration::from_millis(100));
        }
    }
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

fn boot_seconds() -> i64 {
    let mut now: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) };
    now.tv_sec as i64
}

fn report(event: &Path, detail: &str) {
    let spawned = Command::new(event).args(["browser_recovery", "warning", detail]).stdin(Stdio::null()).stdout(Stdio::null()).spawn();
    if let Err(error) = spawned {
        log(format!("{}: {error}", event.display()));
    }
}

fn kill_renderers(init: libc::pid_t) -> usize {
    let parents = process_parents();
    let below_init = |mut pid: libc::pid_t| {
        for _ in 0..64 {
            match parents.get(&pid) {
                Some(&parent) if parent == init => return true,
                Some(&parent) if parent > 1 => pid = parent,
                _ => return false,
            }
        }
        false
    };
    let mut killed = 0;
    for &pid in parents.keys() {
        if !below_init(pid) {
            continue;
        }
        let renderer = fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|cmdline| cmdline.split(|byte| *byte == 0 || *byte == b' ').any(|argument| argument == b"--type=renderer"));
        if renderer && unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
            killed += 1;
        }
    }
    killed
}

fn process_parents() -> std::collections::HashMap<libc::pid_t, libc::pid_t> {
    let mut parents = std::collections::HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else { return parents };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<libc::pid_t>().ok()) else { continue };
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let parent = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1)).and_then(|field| field.parse().ok());
        if let Some(parent) = parent {
            parents.insert(pid, parent);
        }
    }
    parents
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

fn find_tree(paths: &Paths) -> io::Result<Option<PathBuf>> {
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
        Err(error) => return Err(error),
    };
    if !status.file_type().is_file() || status.uid() != 0 || status.mode() & 0o022 != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is not a root-owned file writable only by root", file.display())));
    }
    let target = paths.run.join(OVERRIDE_MOUNT);
    if !mounted(&target)? {
        fs::create_dir_all(&target)?;
        let output = Command::new("mount").args(["-t", "erofs", "-o", "ro,nosuid,nodev,loop"]).arg(&file).arg(&target).output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!("mount {}: {}", file.display(), String::from_utf8_lossy(&output.stderr).trim())));
        }
        log(format!("development override {} mounted", file.display()));
    }
    Ok(has_chromium(&target).then_some(target))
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
