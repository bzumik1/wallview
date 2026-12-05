use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::ui;

const DIRECTORY: &str = "/run/wallview/agent";
const SOCKET_NAME: &str = "agent.sock";
const MAX_LINE: usize = 16 * 1024;
const MAX_LINES_PER_SECOND: u32 = 50;
const MAX_ENGINE_NAME: usize = 16;
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_BACKOFF: Duration = Duration::from_secs(1);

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
    Disconnected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Navigate(String),
    Reload,
    Ping(u64),
}

impl Command {
    fn line(&self) -> Option<String> {
        match self {
            Self::Navigate(url) => navigable(url).then(|| format!("navigate {url}\n")),
            Self::Reload => Some("reload\n".into()),
            Self::Ping(id) => Some(format!("ping {id}\n")),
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
        _ => None,
    }
}

fn valid_engine(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_ENGINE_NAME && name.bytes().all(|byte| byte.is_ascii_lowercase())
}

#[derive(Default)]
struct Inner {
    connection: Mutex<Option<(u64, UnixStream)>>,
    page: Mutex<Option<Page>>,
    subscriber: Mutex<Option<Sender<Event>>>,
}

#[derive(Clone, Default)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    pub fn send(&self, command: &Command) -> bool {
        let Some(line) = command.line() else {
            return false;
        };
        let mut connection = self.inner.connection.lock().unwrap();
        let Some((_, stream)) = connection.as_mut() else {
            return false;
        };
        if stream.write_all(line.as_bytes()).is_ok() {
            return true;
        }
        let _ = stream.shutdown(std::net::Shutdown::Both);
        false
    }

    pub fn connected(&self) -> bool {
        self.inner.connection.lock().unwrap().is_some()
    }

    pub fn page(&self) -> Option<Page> {
        self.inner.page.lock().unwrap().clone()
    }

    pub fn subscribe(&self) -> Receiver<Event> {
        let (sender, receiver) = mpsc::channel();
        *self.inner.subscriber.lock().unwrap() = Some(sender);
        receiver
    }

    fn attach(&self, id: u64, stream: &UnixStream) -> io::Result<()> {
        let handle = stream.try_clone()?;
        handle.set_write_timeout(Some(WRITE_TIMEOUT))?;
        if let Some((_, previous)) = self.inner.connection.lock().unwrap().replace((id, handle)) {
            let _ = previous.shutdown(std::net::Shutdown::Both);
        }
        Ok(())
    }

    fn detach(&self, id: u64) {
        let mut connection = self.inner.connection.lock().unwrap();
        if connection.as_ref().is_some_and(|(current, _)| *current == id) {
            *connection = None;
            drop(connection);
            self.publish(Event::Disconnected);
        }
    }

    fn publish_from(&self, id: u64, event: Event) {
        let connection = self.inner.connection.lock().unwrap();
        if connection.as_ref().is_some_and(|(current, _)| *current == id) {
            self.publish(event);
        }
    }

    fn publish(&self, event: Event) {
        match &event {
            Event::Connected { engine, page } => {
                crate::log_notice!("engine: {engine} connected, page {}", page.as_ref().map_or("unknown", |page| page.class.name()));
                *self.inner.page.lock().unwrap() = page.clone();
            }
            Event::PageLoaded(page) => {
                crate::log_info!("engine: page loaded, {}", page.class.name());
                *self.inner.page.lock().unwrap() = Some(page.clone());
            }
            Event::AuthorizeSeen { .. } => crate::log_notice!("engine: Home Assistant login page"),
            Event::Crashed => crate::log_notice!("engine: web process crashed"),
            Event::Disconnected => {
                crate::log_notice!("engine: disconnected");
                *self.inner.page.lock().unwrap() = None;
            }
            Event::GpuSoftware => crate::log_notice!("engine: software compositing"),
            Event::Held => crate::log_info!("engine: browser held"),
            Event::Frozen => crate::log_info!("engine: browser frozen"),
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
