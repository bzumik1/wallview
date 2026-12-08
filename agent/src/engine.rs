use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::kiosk::{self, Restart};
use crate::ui;

const DIRECTORY: &str = "/run/wallview/agent";
const SOCKET_NAME: &str = "agent.sock";
const MAX_LINE: usize = 16 * 1024;
const MAX_LINES_PER_SECOND: u32 = 50;
const MAX_ENGINE_NAME: usize = 16;
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_BACKOFF: Duration = Duration::from_secs(1);
const STALL: Duration = Duration::from_secs(90);
const ERROR_RELOAD: Duration = Duration::from_secs(30);
const MAX_ERROR_RELOAD: Duration = Duration::from_secs(300);
const RELOAD_GUARD: Duration = Duration::from_secs(300);
const FROZEN_PAUSE: Duration = Duration::from_secs(120);
const WATCH_TICK: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageClass {
    Dashboard,
    Authorize,
    HandOver,
    CertificateError,
    Error,
    Local,
}

impl PageClass {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "dashboard" => Self::Dashboard,
            "authorize" => Self::Authorize,
            "hand-over" => Self::HandOver,
            "certificate-error" => Self::CertificateError,
            "error" => Self::Error,
            "local" => Self::Local,
            _ => return None,
        })
    }

    pub fn is_error(self) -> bool {
        matches!(self, Self::Error | Self::CertificateError)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Dashboard => "dashboard",
            Self::Authorize => "authorize",
            Self::HandOver => "hand-over",
            Self::CertificateError => "certificate-error",
            Self::Error => "error",
            Self::Local => "local",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub class: PageClass,
    pub origin: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Connected { engine: String, page: Option<Page> },
    NavigationStarted,
    PageLoaded(Page),
    AuthorizeSeen { origin: String },
    Crashed,
    Pong(u64),
    DashboardReady,
    GpuSoftware,
    Held,
    Frozen,
    StartFailing,
    StartOk,
    BrowserExited,
    Disconnected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Navigate(String),
    Reload,
    Ping(u64),
    RestartBrowser { fresh: bool },
}

impl Command {
    fn line(&self) -> Option<String> {
        match self {
            Self::Navigate(url) => navigable(url).then(|| format!("navigate {url}\n")),
            Self::Reload => Some("reload\n".into()),
            Self::Ping(id) => Some(format!("ping {id}\n")),
            Self::RestartBrowser { fresh: false } => Some("restart-browser\n".into()),
            Self::RestartBrowser { fresh: true } => Some("restart-browser fresh\n".into()),
        }
    }
}

fn navigable(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://"))
        && url.len() + 16 <= MAX_LINE
        && url.bytes().all(|byte| byte > b' ' && byte != 0x7f)
}

fn parse_origin(text: &str) -> Option<Option<String>> {
    if text == "-" {
        return Some(None);
    }
    (ui::origin(text).as_deref() == Some(text)).then(|| Some(text.to_string()))
}

fn parse_page(class: &str, origin: &str) -> Option<Page> {
    Some(Page { class: PageClass::parse(class)?, origin: parse_origin(origin)? })
}

fn parse_line(line: &str) -> Option<Event> {
    let words: Vec<&str> = line.split(' ').collect();
    match words.as_slice() {
        ["hello", engine] if valid_engine(engine) => Some(Event::Connected { engine: engine.to_string(), page: None }),
        ["hello", engine, class, origin] if valid_engine(engine) => {
            Some(Event::Connected { engine: engine.to_string(), page: Some(parse_page(class, origin)?) })
        }
        ["navigation-started"] => Some(Event::NavigationStarted),
        ["page-loaded", class, origin] => Some(Event::PageLoaded(parse_page(class, origin)?)),
        ["authorize-seen", origin] => Some(Event::AuthorizeSeen { origin: parse_origin(origin)?? }),
        ["crashed"] => Some(Event::Crashed),
        ["pong", id] => Some(Event::Pong(id.parse().ok()?)),
        ["dashboard-ready"] => Some(Event::DashboardReady),
        ["gpu-software"] => Some(Event::GpuSoftware),
        ["held"] => Some(Event::Held),
        ["frozen"] => Some(Event::Frozen),
        ["start-failing"] => Some(Event::StartFailing),
        ["start-ok"] => Some(Event::StartOk),
        ["browser-exited"] => Some(Event::BrowserExited),
        _ => None,
    }
}

fn valid_engine(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_ENGINE_NAME && name.bytes().all(|byte| byte.is_ascii_lowercase())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Health {
    waiting_since: Option<Instant>,
    failing: bool,
    error_pages: u32,
    next_reload: Option<Instant>,
    probed: bool,
    certificate: Option<String>,
    not_before: Option<Instant>,
}

impl Health {
    fn apply(&mut self, event: &Event, now: Instant) {
        match event {
            Event::Connected { page, .. } => {
                *self = Self { waiting_since: page.is_none().then(|| self.waiting_since.unwrap_or(now)), ..Self::default() };
                if let Some(page) = page {
                    self.loaded(page, now);
                }
            }
            Event::NavigationStarted => {
                self.waiting_since.get_or_insert(now);
                self.navigating(now);
            }
            Event::PageLoaded(page) => {
                let certificate = self.certificate.take().filter(|origin| page.class == PageClass::Error && page.origin.as_ref() == Some(origin));
                let (error_pages, not_before) = (self.error_pages, self.not_before);
                *self = Self { failing: self.failing, error_pages, certificate, not_before, ..Self::default() };
                self.loaded(page, now);
            }
            Event::BrowserExited => {
                *self = Self { waiting_since: Some(self.waiting_since.unwrap_or(now)), failing: self.failing, ..Self::default() };
            }
            Event::Held => {
                *self = Self { failing: self.failing, ..Self::default() };
            }
            Event::Frozen => {
                for at in [&mut self.waiting_since, &mut self.next_reload].into_iter().flatten() {
                    *at = (*at).max(now + FROZEN_PAUSE);
                }
                self.hold_off(now + FROZEN_PAUSE);
            }
            Event::Crashed => {
                self.waiting_since.get_or_insert(now);
            }
            Event::StartFailing => self.failing = true,
            Event::StartOk => self.failing = false,
            Event::Disconnected => *self = Self { waiting_since: Some(self.waiting_since.unwrap_or(now)), ..Self::default() },
            Event::DashboardReady => self.waiting_since = None,
            Event::AuthorizeSeen { .. } | Event::Pong(_) | Event::GpuSoftware => {}
        }
    }

    fn loaded(&mut self, page: &Page, now: Instant) {
        if !page.class.is_error() {
            self.error_pages = 0;
            return;
        }
        self.error_pages += 1;
        self.next_reload = Some(now + reload_delay(self.error_pages));
    }

    fn stalled(&self, now: Instant) -> bool {
        self.waiting_since.is_some_and(|since| now.saturating_duration_since(since) >= STALL)
    }

    fn navigating(&mut self, now: Instant) {
        if let Some(at) = &mut self.next_reload {
            *at = (*at).max(now + ERROR_RELOAD);
        }
        self.hold_off(now + ERROR_RELOAD);
    }

    fn hold_off(&mut self, until: Instant) {
        self.not_before = Some(self.not_before.map_or(until, |at| at.max(until)));
    }

    fn retry_now(&mut self, now: Instant) {
        if self.waiting_since.is_some() || self.next_reload.is_none() {
            return;
        }
        self.error_pages = 0;
        self.next_reload = Some(self.not_before.map_or(now, |at| at.max(now)));
    }

    fn reload_due(&mut self, now: Instant) -> bool {
        let due = self.next_reload.is_some_and(|at| now >= at);
        if due {
            self.next_reload = Some(now + RELOAD_GUARD);
            self.hold_off(now + ERROR_RELOAD);
        }
        due
    }
}

fn reload_delay(error_pages: u32) -> Duration {
    ERROR_RELOAD.saturating_mul(1 << error_pages.saturating_sub(1).min(5)).min(MAX_ERROR_RELOAD)
}

struct Client {
    id: u64,
    stream: UnixStream,
    engine: Option<String>,
}

impl Client {
    fn write(&mut self, command: &Command) -> bool {
        let Some(line) = command.line() else {
            return false;
        };
        if self.stream.write_all(line.as_bytes()).is_ok() {
            return true;
        }
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        false
    }
}

#[derive(Default)]
struct Connection {
    client: Option<Client>,
    restart: Option<Restart>,
}

fn restart_on_hello(restart: Option<Restart>, engine: &str, supervisor: Option<u32>) -> Option<Command> {
    let restart = restart?;
    (engine == kiosk::CHROMIUM && restart.due(supervisor)).then_some(Command::RestartBrowser { fresh: restart.fresh })
}

#[derive(Default)]
struct Inner {
    connection: Mutex<Connection>,
    page: Mutex<Option<Page>>,
    health: Mutex<Health>,
    subscriber: Mutex<Option<Sender<Event>>>,
}

#[derive(Clone, Default)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    pub fn send(&self, command: &Command) -> bool {
        let mut connection = self.inner.connection.lock().unwrap();
        let Some(client) = connection.client.as_mut() else {
            return false;
        };
        if !client.write(command) {
            return false;
        }
        if matches!(command, Command::Navigate(_)) {
            self.inner.health.lock().unwrap().navigating(Instant::now());
        }
        true
    }

    pub fn restart_browser(&self, restart: Restart) {
        let mut connection = self.inner.connection.lock().unwrap();
        let restart = connection.restart.take().map_or(restart, |pending| pending.merge(restart));
        let command = Command::RestartBrowser { fresh: restart.fresh };
        let chromium = connection.client.as_mut().filter(|client| client.engine.as_deref() == Some(kiosk::CHROMIUM));
        if chromium.is_some_and(|client| client.write(&command)) {
            crate::log_info!("engine: {}", command.line().unwrap_or_default().trim_end());
            return;
        }
        connection.restart = Some(restart);
        crate::log_info!("engine: browser restart{} pending until the kiosk connects", if restart.fresh { " with a fresh profile" } else { "" });
    }

    pub fn forget_restart(&self) {
        if self.inner.connection.lock().unwrap().restart.take().is_some() {
            crate::log_info!("engine: a pending browser restart is dropped, WebKit runs");
        }
    }

    pub fn connected(&self) -> bool {
        self.inner.connection.lock().unwrap().client.is_some()
    }

    pub fn name(&self) -> Option<String> {
        self.inner.connection.lock().unwrap().client.as_ref()?.engine.clone()
    }

    pub fn page(&self) -> Option<Page> {
        self.inner.page.lock().unwrap().clone()
    }

    pub fn failing(&self) -> bool {
        self.inner.health.lock().unwrap().failing
    }

    pub fn stalled(&self) -> bool {
        self.inner.health.lock().unwrap().stalled(Instant::now())
    }

    pub fn certificate_error(&self) -> bool {
        let page = self.inner.page.lock().unwrap();
        match page.as_ref().map(|page| (page.class, &page.origin)) {
            Some((PageClass::CertificateError, _)) => true,
            Some((PageClass::Error, Some(origin))) => self.inner.health.lock().unwrap().certificate.as_ref() == Some(origin),
            _ => false,
        }
    }

    pub fn api_connection_opened(&self) {
        let page = self.inner.page.lock().unwrap();
        if page.as_ref().is_some_and(|page| page.class.is_error()) {
            self.inner.health.lock().unwrap().retry_now(Instant::now());
        }
    }

    fn reload_due(&self, now: Instant) -> bool {
        self.inner.health.lock().unwrap().reload_due(now)
    }

    fn probe_due(&self) -> Option<String> {
        let page = self.inner.page.lock().unwrap();
        let origin = page.as_ref().filter(|page| page.class == PageClass::Error)?.origin.as_ref().filter(|origin| origin.starts_with("https://"))?;
        (!self.inner.health.lock().unwrap().probed).then(|| origin.clone())
    }

    fn probed(&self, origin: &str, refused: bool) -> bool {
        let page = self.inner.page.lock().unwrap();
        if !page.as_ref().is_some_and(|page| page.class == PageClass::Error && page.origin.as_deref() == Some(origin)) {
            return false;
        }
        let mut health = self.inner.health.lock().unwrap();
        health.probed = true;
        let certificate = refused.then(|| origin.to_string());
        std::mem::replace(&mut health.certificate, certificate.clone()) != certificate
    }

    pub fn subscribe(&self) -> Receiver<Event> {
        let (sender, receiver) = mpsc::channel();
        *self.inner.subscriber.lock().unwrap() = Some(sender);
        receiver
    }

    fn attach(&self, id: u64, stream: &UnixStream) -> io::Result<()> {
        let handle = stream.try_clone()?;
        handle.set_write_timeout(Some(WRITE_TIMEOUT))?;
        if let Some(previous) = self.inner.connection.lock().unwrap().client.replace(Client { id, stream: handle, engine: None }) {
            let _ = previous.stream.shutdown(std::net::Shutdown::Both);
        }
        Ok(())
    }

    fn detach(&self, id: u64) {
        let mut connection = self.inner.connection.lock().unwrap();
        if connection.client.as_ref().is_some_and(|client| client.id == id) {
            connection.client = None;
            drop(connection);
            self.publish(Event::Disconnected);
        }
    }

    fn publish_from(&self, id: u64, event: Event) {
        let mut connection = self.inner.connection.lock().unwrap();
        let Connection { client, restart } = &mut *connection;
        let Some(client) = client.as_mut().filter(|client| client.id == id) else {
            return;
        };
        let hello = match &event {
            Event::Connected { engine, .. } => Some(engine.clone()),
            _ => None,
        };
        if hello.is_some() {
            client.engine.clone_from(&hello);
        }
        self.publish(event);
        let Some(engine) = hello else {
            return;
        };
        let pending = restart.take();
        let Some(command) = restart_on_hello(pending, &engine, kiosk::supervisor()) else {
            if pending.is_some() {
                crate::log_info!("engine: a pending browser restart is dropped, the {engine} kiosk started after it was asked for");
            }
            return;
        };
        if client.write(&command) {
            crate::log_info!("engine: pending {}", command.line().unwrap_or_default().trim_end());
        } else {
            *restart = pending;
        }
    }

    fn publish(&self, event: Event) {
        {
            let mut page = self.inner.page.lock().unwrap();
            self.inner.health.lock().unwrap().apply(&event, Instant::now());
            match &event {
                Event::Connected { page: current, .. } => *page = current.clone(),
                Event::PageLoaded(current) => *page = Some(current.clone()),
                Event::AuthorizeSeen { origin } => *page = Some(Page { class: PageClass::Authorize, origin: Some(origin.clone()) }),
                Event::Disconnected | Event::BrowserExited | Event::Crashed => *page = None,
                _ => {}
            }
        }
        match &event {
            Event::Connected { engine, page } => {
                crate::log_notice!("engine: {engine} connected, page {}", page.as_ref().map_or("unknown", |page| page.class.name()));
            }
            Event::PageLoaded(page) => crate::log_info!("engine: page loaded, {}", page.class.name()),
            Event::AuthorizeSeen { .. } => crate::log_notice!("engine: Home Assistant login page"),
            Event::Crashed => crate::log_notice!("engine: web process crashed"),
            Event::Disconnected => crate::log_notice!("engine: disconnected"),
            Event::GpuSoftware => crate::log_notice!("engine: software compositing"),
            Event::Held => crate::log_info!("engine: browser held"),
            Event::Frozen => crate::log_info!("engine: browser frozen"),
            Event::StartFailing => crate::log_notice!("engine: the browser failed to start 3 times in 10 minutes"),
            Event::StartOk => crate::log_info!("engine: the browser starts again"),
            Event::BrowserExited => crate::log_info!("engine: browser exited"),
            Event::NavigationStarted | Event::Pong(_) | Event::DashboardReady => {}
        }
        let mut subscriber = self.inner.subscriber.lock().unwrap();
        if subscriber.as_ref().is_some_and(|sender| sender.send(event).is_err()) {
            *subscriber = None;
        }
    }
}

pub fn run(engine: Engine) {
    let listener = match bind(Path::new(DIRECTORY), unsafe { libc::geteuid() }) {
        Ok(listener) => listener,
        Err(error) => {
            crate::log_warning!("engine: cannot listen in {DIRECTORY}: {error}");
            return;
        }
    };
    serve(&listener, &engine, 0);
}

pub fn watch(engine: Engine, probe: impl Fn(&str) -> Option<bool>) {
    loop {
        thread::sleep(WATCH_TICK);
        if engine.reload_due(Instant::now()) {
            crate::log_info!("engine: still on an error page, reloading");
            engine.send(&Command::Reload);
        }
        if let Some((origin, refused)) = engine.probe_due().and_then(|origin| probe(&origin).map(|refused| (origin, refused))) {
            if engine.probed(&origin, refused) && refused {
                crate::log_notice!("engine: the error page comes from a certificate that is not trusted");
            }
        }
    }
}

fn serve(listener: &UnixListener, engine: &Engine, allowed_uid: u32) {
    let mut next_id = 0u64;
    loop {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) => {
                crate::log_notice!("engine: accept: {error}");
                thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
        };
        match ui::peer_uid(&stream) {
            Ok(uid) if uid == allowed_uid => {}
            Ok(uid) => {
                crate::log_notice!("engine: refused uid {uid}");
                continue;
            }
            Err(error) => {
                crate::log_notice!("engine: peer credentials: {error}");
                continue;
            }
        }
        next_id += 1;
        let id = next_id;
        if let Err(error) = engine.attach(id, &stream) {
            crate::log_notice!("engine: {error}");
            continue;
        }
        let engine_for_thread = engine.clone();
        let spawned = thread::Builder::new().name("engine-client".into()).spawn(move || {
            if let Err(error) = read_events(id, &stream, &engine_for_thread) {
                crate::log_notice!("engine: {error}");
            }
            let _ = stream.shutdown(std::net::Shutdown::Both);
            engine_for_thread.detach(id);
        });
        if let Err(error) = spawned {
            crate::log_warning!("engine: cannot start a client thread: {error}");
            engine.detach(id);
        }
    }
}

fn bind(directory: &Path, owner: u32) -> io::Result<UnixListener> {
    if let Some(parent) = directory.parent() {
        fs::create_dir_all(parent)?;
    }
    match DirBuilder::new().mode(0o700).create(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || metadata.uid() != owner {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "not a directory of the agent"));
    }
    fs::set_permissions(directory, Permissions::from_mode(0o700))?;
    let socket: PathBuf = directory.join(SOCKET_NAME);
    match fs::symlink_metadata(&socket) {
        Ok(metadata) if metadata.file_type().is_socket() => fs::remove_file(&socket)?,
        Ok(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, "the socket path is not a socket")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn read_events(id: u64, stream: &UnixStream, engine: &Engine) -> io::Result<()> {
    let mut reader = stream;
    let mut lines = Lines::default();
    let mut buffer = [0u8; 4096];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        for line in lines.push(&buffer[..count], Instant::now())? {
            match parse_line(&line) {
                Some(Event::Held) => {
                    engine.publish_from(id, Event::Held);
                    crate::browser_grant::ensure();
                }
                Some(event) => engine.publish_from(id, event),
                None => crate::log_notice!("engine: ignored a line it does not know"),
            }
        }
    }
}

#[derive(Default)]
struct Lines {
    partial: Vec<u8>,
    window: Option<Instant>,
    count: u32,
}

impl Lines {
    fn push(&mut self, bytes: &[u8], now: Instant) -> io::Result<Vec<String>> {
        let mut lines = Vec::new();
        for byte in bytes {
            if *byte != b'\n' {
                self.partial.push(*byte);
                if self.partial.len() > MAX_LINE {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
                }
                continue;
            }
            if self.window.is_none_or(|window| now.duration_since(window) >= Duration::from_secs(1)) {
                self.window = Some(now);
                self.count = 0;
            }
            self.count += 1;
            if self.count > MAX_LINES_PER_SECOND {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "too many lines"));
            }
            lines.push(String::from_utf8_lossy(&self.partial).into_owned());
            self.partial.clear();
        }
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    fn directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("wallview-engine-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        path
    }

    fn uid() -> u32 {
        unsafe { libc::geteuid() }
    }

    fn page(class: PageClass, origin: Option<&str>) -> Page {
        Page { class, origin: origin.map(str::to_string) }
    }

    #[test]
    fn parses_the_engine_lines() {
        assert_eq!(parse_line("hello webkit"), Some(Event::Connected { engine: "webkit".into(), page: None }));
        assert_eq!(
            parse_line("hello webkit authorize http://ha.local:8123"),
            Some(Event::Connected { engine: "webkit".into(), page: Some(page(PageClass::Authorize, Some("http://ha.local:8123"))) })
        );
        assert_eq!(parse_line("page-loaded local -"), Some(Event::PageLoaded(page(PageClass::Local, None))));
        assert_eq!(parse_line("page-loaded dashboard https://[fd00::1]:8123"), Some(Event::PageLoaded(page(PageClass::Dashboard, Some("https://[fd00::1]:8123")))));
        assert_eq!(parse_line("authorize-seen http://ha.local:8123"), Some(Event::AuthorizeSeen { origin: "http://ha.local:8123".into() }));
        assert_eq!(parse_line("navigation-started"), Some(Event::NavigationStarted));
        assert_eq!(parse_line("crashed"), Some(Event::Crashed));
        assert_eq!(parse_line("dashboard-ready"), Some(Event::DashboardReady));
        assert_eq!(parse_line("gpu-software"), Some(Event::GpuSoftware));
        assert_eq!(parse_line("held"), Some(Event::Held));
        assert_eq!(parse_line("frozen"), Some(Event::Frozen));
        assert_eq!(parse_line("pong 42"), Some(Event::Pong(42)));
        assert_eq!(parse_line("start-failing"), Some(Event::StartFailing));
        assert_eq!(parse_line("start-ok"), Some(Event::StartOk));
        assert_eq!(parse_line("browser-exited"), Some(Event::BrowserExited));
    }

    #[test]
    fn a_browser_without_a_page_for_ninety_seconds_is_stalled() {
        let start = Instant::now();
        let mut health = Health::default();
        health.apply(&Event::Connected { engine: "chromium".into(), page: None }, start);
        assert!(!health.stalled(start + Duration::from_secs(89)));
        assert!(health.stalled(start + STALL));
        health.apply(&Event::PageLoaded(page(PageClass::Dashboard, Some("http://ha.local:8123"))), start + STALL);
        assert!(!health.stalled(start + STALL * 3));
        health.apply(&Event::NavigationStarted, start + STALL * 3);
        health.apply(&Event::NavigationStarted, start + STALL * 4);
        assert!(health.stalled(start + STALL * 4));
        health.apply(&Event::Connected { engine: "chromium".into(), page: Some(page(PageClass::Dashboard, Some("http://ha.local:8123"))) }, start + STALL * 4);
        assert!(!health.stalled(start + STALL * 6));
    }

    #[test]
    fn an_exited_browser_waits_for_its_next_page_and_a_hold_does_not() {
        let start = Instant::now();
        let mut health = Health::default();
        health.apply(&Event::PageLoaded(page(PageClass::Error, Some("https://ha.local:8123"))), start);
        health.apply(&Event::StartFailing, start);
        health.apply(&Event::BrowserExited, start);
        assert!(health.failing);
        assert_eq!(health.next_reload, None);
        assert!(health.stalled(start + STALL));
        health.apply(&Event::NavigationStarted, start + Duration::from_secs(60));
        assert!(health.stalled(start + STALL));
        health.apply(&Event::Held, start + STALL);
        assert!(health.failing);
        assert!(!health.stalled(start + STALL * 2));
        health.apply(&Event::StartOk, start + STALL * 2);
        assert!(!health.failing);
        health.apply(&Event::StartFailing, start + STALL * 2);
        health.apply(&Event::Disconnected, start + STALL * 2);
        assert_eq!(health, Health { waiting_since: Some(start + STALL * 2), ..Health::default() });
    }

    #[test]
    fn a_lost_engine_keeps_waiting_until_a_page_or_a_hold() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut health = Health::default();
        health.apply(&Event::PageLoaded(page(PageClass::Dashboard, Some("http://ha.local:8123"))), start);
        health.apply(&Event::Disconnected, at(10));
        health.apply(&Event::Connected { engine: "webkit".into(), page: None }, at(60));
        health.apply(&Event::Disconnected, at(70));
        health.apply(&Event::Connected { engine: "webkit".into(), page: None }, at(80));
        assert!(!health.stalled(at(99)));
        assert!(health.stalled(at(100)));
        health.apply(&Event::Held, at(100));
        health.apply(&Event::Connected { engine: "chromium".into(), page: None }, at(110));
        health.apply(&Event::Held, at(110));
        assert!(!health.stalled(at(1000)));
        health.apply(&Event::NavigationStarted, at(1000));
        assert!(!health.stalled(at(1089)));
        assert!(health.stalled(at(1090)));
    }

    #[test]
    fn an_error_page_reloads_after_thirty_seconds_and_backs_off_to_five_minutes() {
        assert_eq!((1..=7).map(reload_delay).map(|delay| delay.as_secs()).collect::<Vec<_>>(), vec![30, 60, 120, 240, 300, 300, 300]);
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let error = |class| Event::PageLoaded(page(class, Some("https://ha.local:8123")));
        let mut health = Health::default();
        health.apply(&error(PageClass::CertificateError), start);
        assert!(!health.reload_due(at(29)));
        assert!(health.reload_due(at(30)));
        assert!(!health.reload_due(at(329)));
        health.apply(&Event::NavigationStarted, at(40));
        health.apply(&error(PageClass::Error), at(167));
        assert!(!health.reload_due(at(226)));
        assert!(health.reload_due(at(227)));
        health.apply(&error(PageClass::Error), at(240));
        assert!(!health.reload_due(at(359)));
        assert!(health.reload_due(at(360)));
        health.apply(&Event::PageLoaded(page(PageClass::Dashboard, Some("https://ha.local:8123"))), at(400));
        assert!(!health.reload_due(at(10_000)));
        health.apply(&error(PageClass::Error), at(10_000));
        health.apply(&Event::Frozen, at(10_010));
        assert!(!health.reload_due(at(10_129)));
        assert!(health.reload_due(at(10_130)));
        health.apply(&Event::Connected { engine: "webkit".into(), page: Some(page(PageClass::Error, Some("https://ha.local:8123"))) }, start);
        assert!(health.reload_due(at(30)));
    }

    #[test]
    fn home_assistant_coming_back_reloads_an_error_page_at_once_and_restarts_the_backoff() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let error = || Event::PageLoaded(page(PageClass::Error, Some("https://ha.local:8123")));
        let mut health = Health::default();
        health.retry_now(start);
        assert!(!health.reload_due(at(10_000)));
        health.apply(&Event::PageLoaded(page(PageClass::Dashboard, Some("https://ha.local:8123"))), start);
        health.retry_now(start);
        assert!(!health.reload_due(at(10_000)));
        for loaded in [0, 30, 90, 210, 450] {
            health.apply(&error(), at(loaded));
        }
        assert!(!health.reload_due(at(500)));
        health.retry_now(at(500));
        assert!(health.reload_due(at(500)));
        health.apply(&error(), at(510));
        assert!(!health.reload_due(at(539)));
        assert!(health.reload_due(at(540)));
        health.apply(&Event::NavigationStarted, at(541));
        health.retry_now(at(542));
        assert!(!health.reload_due(at(570)));
        health.apply(&error(), at(600));
        health.apply(&Event::Frozen, at(610));
        health.retry_now(at(620));
        assert!(!health.reload_due(at(729)));
        assert!(health.reload_due(at(730)));
        health.retry_now(at(732));
        assert!(!health.reload_due(at(759)));
        assert!(health.reload_due(at(760)));
        health.apply(&error(), at(800));
        health.navigating(at(801));
        health.retry_now(at(802));
        assert!(!health.reload_due(at(830)));
        assert!(health.reload_due(at(831)));
        health.apply(&error(), at(900));
        health.retry_now(at(900));
        assert!(health.reload_due(at(900)));
        health.apply(&error(), at(901));
        health.retry_now(at(902));
        assert!(!health.reload_due(at(929)));
        assert!(health.reload_due(at(930)));
    }

    #[test]
    fn an_api_connection_retries_only_an_error_page() {
        let engine = Engine::default();
        let now = Instant::now();
        for (class, due) in [(None, false), (Some(PageClass::Dashboard), false), (Some(PageClass::Error), true), (Some(PageClass::CertificateError), true)] {
            let mut health = Health::default();
            health.apply(&Event::PageLoaded(page(PageClass::Error, Some("https://ha.local:8123"))), now);
            *engine.inner.health.lock().unwrap() = health;
            *engine.inner.page.lock().unwrap() = class.map(|class| page(class, Some("https://ha.local:8123")));
            engine.api_connection_opened();
            assert_eq!(engine.reload_due(Instant::now()), due, "{class:?}");
        }
    }

    #[test]
    fn a_ready_dashboard_or_a_freeze_holds_back_the_stall_and_a_navigation_the_reload() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut health = Health::default();
        health.apply(&Event::PageLoaded(page(PageClass::Dashboard, Some("http://ha.local:8123"))), start);
        health.apply(&Event::NavigationStarted, at(10));
        health.apply(&Event::DashboardReady, at(20));
        assert!(!health.stalled(at(200)));
        health.apply(&Event::NavigationStarted, at(200));
        health.apply(&Event::Frozen, at(250));
        health.apply(&Event::BrowserExited, at(260));
        assert!(!health.stalled(at(459)));
        assert!(health.stalled(at(460)));
        health.apply(&Event::PageLoaded(page(PageClass::Error, Some("http://ha.local:8123"))), at(400));
        health.apply(&Event::NavigationStarted, at(429));
        assert!(!health.reload_due(at(458)));
        assert!(health.reload_due(at(459)));
    }

    #[test]
    fn a_crash_drops_the_page_and_waits_for_the_next_one() {
        let start = Instant::now();
        let mut health = Health::default();
        health.apply(&Event::PageLoaded(page(PageClass::Dashboard, Some("http://ha.local:8123"))), start);
        health.apply(&Event::Crashed, start + STALL);
        assert!(!health.stalled(start + STALL * 2 - Duration::from_secs(1)));
        assert!(health.stalled(start + STALL * 2));
        health.apply(&Event::PageLoaded(page(PageClass::Dashboard, Some("http://ha.local:8123"))), start + STALL * 2);
        assert!(!health.stalled(start + STALL * 4));
        let engine = Engine::default();
        engine.publish(Event::PageLoaded(page(PageClass::Dashboard, Some("http://ha.local:8123"))));
        engine.publish(Event::Crashed);
        assert_eq!(engine.page(), None);
    }

    #[test]
    fn the_login_page_shows_from_its_commit() {
        let origin = "http://ha.local:8123";
        let engine = Engine::default();
        engine.publish(Event::NavigationStarted);
        engine.publish(Event::PageLoaded(page(PageClass::Dashboard, Some(origin))));
        let waiting = engine.inner.health.lock().unwrap().clone();
        engine.publish(Event::AuthorizeSeen { origin: origin.into() });
        assert_eq!(engine.page(), Some(page(PageClass::Authorize, Some(origin))));
        assert_eq!(*engine.inner.health.lock().unwrap(), waiting);
        engine.publish(Event::NavigationStarted);
        assert_eq!(engine.page(), Some(page(PageClass::Authorize, Some(origin))));
        assert!(!engine.certificate_error());
        engine.publish(Event::PageLoaded(page(PageClass::HandOver, Some(origin))));
        assert_eq!(engine.page(), Some(page(PageClass::HandOver, Some(origin))));
        engine.publish(Event::PageLoaded(page(PageClass::Authorize, Some(origin))));
        engine.publish(Event::AuthorizeSeen { origin: origin.into() });
        assert_eq!(engine.page(), Some(page(PageClass::Authorize, Some(origin))));
        engine.publish(Event::Crashed);
        assert_eq!(engine.page(), None);
    }

    #[test]
    fn a_login_page_after_an_error_page_is_not_reloaded_when_home_assistant_connects() {
        let origin = "https://ha.local:8123";
        let engine = Engine::default();
        engine.publish(Event::PageLoaded(page(PageClass::Error, Some(origin))));
        engine.publish(Event::AuthorizeSeen { origin: origin.into() });
        let before = engine.inner.health.lock().unwrap().next_reload;
        engine.api_connection_opened();
        assert_eq!(engine.inner.health.lock().unwrap().next_reload, before);
        engine.publish(Event::PageLoaded(page(PageClass::Error, Some(origin))));
        engine.api_connection_opened();
        assert!(engine.reload_due(Instant::now()));
    }

    #[test]
    fn a_navigation_sent_by_the_agent_pushes_a_due_reload() {
        let engine = Engine::default();
        let (ours, _theirs) = UnixStream::pair().unwrap();
        engine.inner.connection.lock().unwrap().client = Some(Client { id: 0, stream: ours, engine: None });
        let before = Instant::now();
        engine.inner.health.lock().unwrap().next_reload = Some(before);
        assert!(engine.send(&Command::Navigate("http://ha.local:8123/lovelace/0".into())));
        assert!(engine.inner.health.lock().unwrap().next_reload.unwrap() >= before + ERROR_RELOAD);
    }

    #[test]
    fn an_https_error_page_is_probed_once_for_its_certificate() {
        let engine = Engine::default();
        let origin = "https://ha.local:8123";
        engine.publish(Event::PageLoaded(page(PageClass::Error, Some("http://ha.local:8123"))));
        assert_eq!(engine.probe_due(), None);
        engine.publish(Event::PageLoaded(page(PageClass::Error, Some(origin))));
        assert_eq!(engine.probe_due().as_deref(), Some(origin));
        assert_eq!(engine.probe_due().as_deref(), Some(origin));
        assert!(!engine.certificate_error());
        assert!(!engine.probed("https://other.local:8123", true));
        assert!(!engine.certificate_error());
        assert_eq!(engine.probe_due().as_deref(), Some(origin));
        assert!(engine.probed(origin, true));
        assert!(engine.certificate_error());
        assert_eq!(engine.probe_due(), None);
        engine.publish(Event::PageLoaded(page(PageClass::Error, Some(origin))));
        assert!(engine.certificate_error());
        assert_eq!(engine.probe_due().as_deref(), Some(origin));
        assert!(!engine.probed(origin, true));
        assert!(engine.probed(origin, false));
        assert!(!engine.certificate_error());
        assert!(engine.probed(origin, true));
        engine.publish(Event::PageLoaded(page(PageClass::Error, Some("https://other.local:8123"))));
        assert!(!engine.certificate_error());
        engine.publish(Event::PageLoaded(page(PageClass::CertificateError, Some(origin))));
        assert!(engine.certificate_error());
        assert_eq!(engine.probe_due(), None);
        engine.publish(Event::BrowserExited);
        assert_eq!(engine.page(), None);
        assert!(!engine.certificate_error());
    }

    #[test]
    fn rejects_unknown_or_malformed_lines() {
        for line in [
            "",
            "hello",
            "hello WebKit",
            "hello webkit dashboard",
            "hello webkit dashboard http://ha.local:8123/lovelace",
            "page-loaded dashboard http://ha.local:8123/#tokens=x",
            "page-loaded dashboard http://ha.local:8123?x",
            "page-loaded somewhere -",
            "page-loaded dashboard",
            "authorize-seen -",
            "authorize-seen file:///usr/share/wallview/launcher.html",
            "pong x",
            "crashed now",
            "navigate http://ha.local:8123/",
        ] {
            assert_eq!(parse_line(line), None, "{line}");
        }
    }

    #[test]
    fn navigates_only_to_single_word_web_urls() {
        assert_eq!(Command::Navigate("http://ha.local:8123/lovelace/0".into()).line().as_deref(), Some("navigate http://ha.local:8123/lovelace/0\n"));
        assert_eq!(Command::Reload.line().as_deref(), Some("reload\n"));
        assert_eq!(Command::Ping(7).line().as_deref(), Some("ping 7\n"));
        for url in ["file:///etc/passwd", "http://ha.local/ x", "http://ha.local/\nreload", "http://ha.local/\u{7f}", "javascript:alert(1)"] {
            assert_eq!(Command::Navigate(url.into()).line(), None, "{url}");
        }
        assert_eq!(Command::Navigate(format!("http://ha.local/{}", "a".repeat(MAX_LINE))).line(), None);
    }

    #[test]
    fn splits_lines_and_refuses_long_lines_or_floods() {
        let now = Instant::now();
        let mut lines = Lines::default();
        assert_eq!(lines.push(b"crashed\npong", now).unwrap(), vec!["crashed".to_string()]);
        assert_eq!(lines.push(b" 1\n", now).unwrap(), vec!["pong 1".to_string()]);
        assert!(Lines::default().push(&vec![b'a'; MAX_LINE + 1], now).is_err());
        let flood = "crashed\n".repeat(MAX_LINES_PER_SECOND as usize + 1);
        assert!(Lines::default().push(flood.as_bytes(), now).is_err());
    }

    #[test]
    fn binds_a_private_socket_in_a_private_directory() {
        let directory = directory("bind");
        DirBuilder::new().mode(0o755).create(&directory).unwrap();
        let socket = directory.join(SOCKET_NAME);
        let _stale = UnixListener::bind(&socket).unwrap();
        let _listener = bind(&directory, uid()).unwrap();
        assert_eq!(fs::metadata(&directory).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&socket).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(bind(&directory, uid() + 1).is_err());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn refuses_a_file_or_link_in_place_of_the_socket_or_directory() {
        let directory = directory("file");
        DirBuilder::new().mode(0o700).create(&directory).unwrap();
        fs::write(directory.join(SOCKET_NAME), b"").unwrap();
        assert!(bind(&directory, uid()).is_err());
        let link = directory.with_extension("link");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(&directory, &link).unwrap();
        assert!(bind(&link, uid()).is_err());
        fs::remove_file(&link).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    fn start(name: &str, allowed_uid: u32) -> (Engine, Receiver<Event>, PathBuf) {
        let directory = directory(name);
        let listener = bind(&directory, uid()).unwrap();
        let engine = Engine::default();
        let events = engine.subscribe();
        let served = engine.clone();
        thread::spawn(move || serve(&listener, &served, allowed_uid));
        (engine, events, directory)
    }

    fn next(events: &Receiver<Event>) -> Event {
        events.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    fn wait_until(condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn passes_events_and_commands_between_agent_and_engine() {
        let (engine, events, directory) = start("serve", uid());
        let mut client = UnixStream::connect(directory.join(SOCKET_NAME)).unwrap();
        client.write_all(b"hello webkit local -\n").unwrap();
        assert_eq!(next(&events), Event::Connected { engine: "webkit".into(), page: Some(page(PageClass::Local, None)) });
        assert!(engine.connected());
        client.write_all(b"bogus\npage-loaded authorize http://ha.local:8123\nauthorize-seen http://ha.local:8123\n").unwrap();
        assert_eq!(next(&events), Event::PageLoaded(page(PageClass::Authorize, Some("http://ha.local:8123"))));
        assert_eq!(next(&events), Event::AuthorizeSeen { origin: "http://ha.local:8123".into() });
        assert_eq!(engine.page(), Some(page(PageClass::Authorize, Some("http://ha.local:8123"))));
        assert!(engine.send(&Command::Navigate("http://ha.local:8123/api/wallview/pair#tokens=x".into())));
        assert!(engine.send(&Command::Ping(3)));
        assert!(!engine.send(&Command::Navigate("http://ha.local:8123/ x".into())));
        let mut reader = BufReader::new(client.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "navigate http://ha.local:8123/api/wallview/pair#tokens=x\n");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "ping 3\n");
        drop(reader);
        drop(client);
        assert_eq!(next(&events), Event::Disconnected);
        assert!(!engine.connected());
        assert_eq!(engine.page(), None);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn drops_events_of_a_replaced_connection() {
        let engine = Engine::default();
        let events = engine.subscribe();
        let (old, _old_peer) = UnixStream::pair().unwrap();
        let (new, _new_peer) = UnixStream::pair().unwrap();
        engine.attach(1, &old).unwrap();
        engine.attach(2, &new).unwrap();
        engine.publish_from(1, Event::Crashed);
        assert!(events.try_recv().is_err());
        engine.publish_from(2, Event::Crashed);
        assert_eq!(events.try_recv(), Ok(Event::Crashed));
    }

    #[test]
    fn a_new_engine_connection_replaces_the_old_one() {
        let (engine, events, directory) = start("replace", uid());
        let mut first = UnixStream::connect(directory.join(SOCKET_NAME)).unwrap();
        first.write_all(b"hello webkit\n").unwrap();
        next(&events);
        let mut second = UnixStream::connect(directory.join(SOCKET_NAME)).unwrap();
        second.write_all(b"hello chromium\n").unwrap();
        assert_eq!(next(&events), Event::Connected { engine: "chromium".into(), page: None });
        let mut buffer = [0u8; 1];
        assert_eq!(first.read(&mut buffer).unwrap(), 0);
        assert!(engine.send(&Command::Reload));
        let mut line = String::new();
        BufReader::new(&second).read_line(&mut line).unwrap();
        assert_eq!(line, "reload\n");
        assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_pending_restart_goes_only_to_chromium_and_a_plain_one_only_to_the_same_supervisor() {
        let plain = |supervisor| Some(Restart { fresh: false, supervisor });
        let fresh = |supervisor| Some(Restart { fresh: true, supervisor });
        assert_eq!(Command::RestartBrowser { fresh: false }.line().as_deref(), Some("restart-browser\n"));
        assert_eq!(Command::RestartBrowser { fresh: true }.line().as_deref(), Some("restart-browser fresh\n"));
        assert_eq!(restart_on_hello(None, "chromium", Some(5)), None);
        assert_eq!(restart_on_hello(plain(Some(5)), "chromium", Some(5)), Some(Command::RestartBrowser { fresh: false }));
        assert_eq!(restart_on_hello(plain(Some(5)), "chromium", Some(6)), None);
        assert_eq!(restart_on_hello(plain(None), "chromium", Some(6)), None);
        assert_eq!(restart_on_hello(fresh(Some(5)), "chromium", Some(6)), Some(Command::RestartBrowser { fresh: true }));
        assert_eq!(restart_on_hello(fresh(None), "webkit", None), None);
        assert_eq!(restart_on_hello(plain(None), "webkit", None), None);
    }

    fn read_line(reader: &mut BufReader<UnixStream>) -> String {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        line
    }

    #[test]
    fn a_restart_waits_for_the_hello_of_chromium_and_is_sent_once() {
        let (engine, events, directory) = start("restart", uid());
        engine.restart_browser(Restart { fresh: false, supervisor: kiosk::supervisor() });
        engine.restart_browser(Restart { fresh: true, supervisor: kiosk::supervisor() });
        engine.restart_browser(Restart { fresh: false, supervisor: kiosk::supervisor() });
        let client = UnixStream::connect(directory.join(SOCKET_NAME)).unwrap();
        wait_until(|| engine.connected());
        assert_eq!(engine.name(), None);
        engine.restart_browser(Restart { fresh: false, supervisor: kiosk::supervisor() });
        (&client).write_all(b"hello chromium\n").unwrap();
        next(&events);
        assert_eq!(engine.name().as_deref(), Some("chromium"));
        let mut reader = BufReader::new(client.try_clone().unwrap());
        assert_eq!(read_line(&mut reader), "restart-browser fresh\n");
        engine.restart_browser(Restart { fresh: false, supervisor: kiosk::supervisor() });
        assert_eq!(read_line(&mut reader), "restart-browser\n");
        (&client).write_all(b"hello chromium\n").unwrap();
        next(&events);
        assert!(engine.send(&Command::Ping(9)));
        assert_eq!(read_line(&mut reader), "ping 9\n", "nothing else was pending");
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_restart_forgotten_for_webkit_is_not_sent_to_a_later_chromium() {
        let (engine, events, directory) = start("restart-forget", uid());
        engine.restart_browser(Restart { fresh: true, supervisor: kiosk::supervisor() });
        engine.forget_restart();
        let chromium = UnixStream::connect(directory.join(SOCKET_NAME)).unwrap();
        (&chromium).write_all(b"hello chromium\n").unwrap();
        next(&events);
        assert!(engine.send(&Command::Ping(5)));
        let mut reader = BufReader::new(chromium.try_clone().unwrap());
        assert_eq!(read_line(&mut reader), "ping 5\n");
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn webkit_or_a_new_supervisor_drops_a_pending_plain_restart() {
        let (engine, events, directory) = start("restart-webkit", uid());
        engine.restart_browser(Restart { fresh: true, supervisor: None });
        let webkit = UnixStream::connect(directory.join(SOCKET_NAME)).unwrap();
        (&webkit).write_all(b"hello webkit\n").unwrap();
        next(&events);
        assert_eq!(engine.name().as_deref(), Some("webkit"));
        engine.restart_browser(Restart { fresh: false, supervisor: Some(u32::MAX) });
        let chromium = UnixStream::connect(directory.join(SOCKET_NAME)).unwrap();
        (&chromium).write_all(b"hello chromium\n").unwrap();
        assert_eq!(next(&events), Event::Connected { engine: "chromium".into(), page: None });
        assert!(engine.send(&Command::Ping(4)));
        let mut reader = BufReader::new(chromium.try_clone().unwrap());
        assert_eq!(read_line(&mut reader), "ping 4\n");
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn refuses_other_users_and_floods() {
        let (engine, events, directory) = start("refuse", uid() + 1);
        let mut client = UnixStream::connect(directory.join(SOCKET_NAME)).unwrap();
        let _ = client.write_all(b"hello webkit\n");
        let mut buffer = [0u8; 1];
        assert_eq!(client.read(&mut buffer).unwrap_or(0), 0);
        assert!(!engine.connected());
        assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
        fs::remove_dir_all(&directory).unwrap();

        let (engine, events, directory) = start("flood", uid());
        let mut client = UnixStream::connect(directory.join(SOCKET_NAME)).unwrap();
        wait_until(|| engine.connected());
        let _ = client.write_all(vec![b'a'; MAX_LINE + 1].as_slice());
        assert_eq!(next(&events), Event::Disconnected);
        fs::remove_dir_all(&directory).unwrap();
    }
}
