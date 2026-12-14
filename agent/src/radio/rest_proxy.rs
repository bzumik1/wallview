use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::storage;

pub const LISTEN_PORT: u16 = 8081;
pub const SOCKET_DIRECTORY: &str = "/run/wallview/otbr-rest";
pub const SOCKET: &str = "/run/wallview/otbr-rest/rest.sock";
const CLIENT_FILE: &str = "/data/wallview/thread-rest-client";
const MAX_CONNECTIONS: usize = 8;
const READ_SLICE: Duration = Duration::from_secs(1);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const ACCEPT_POLL: Duration = Duration::from_millis(50);
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(500);
const LOG_INTERVAL: Duration = Duration::from_secs(60);
const LOG_ENTRIES: usize = 64;
const BUFFER: usize = 8192;

#[derive(Default)]
struct Clients {
    last: Option<IpAddr>,
    open: HashMap<IpAddr, usize>,
}

pub struct AllowedClient {
    path: PathBuf,
    clients: Mutex<Clients>,
}

impl AllowedClient {
    fn load(path: &Path) -> AllowedClient {
        let last = fs::read_to_string(path).ok().and_then(|text| text.trim().parse::<IpAddr>().ok()).map(|address| address.to_canonical());
        AllowedClient { path: path.to_path_buf(), clients: Mutex::new(Clients { last, open: HashMap::new() }) }
    }

    fn last(&self) -> Option<IpAddr> {
        self.clients.lock().unwrap().last
    }

    fn permits(&self, peer: IpAddr) -> bool {
        let peer = peer.to_canonical();
        let clients = self.clients.lock().unwrap();
        clients.last == Some(peer) || clients.open.contains_key(&peer)
    }

    fn open(self: &Arc<Self>, address: IpAddr) -> ClientSession {
        let address = address.to_canonical();
        let mut clients = self.clients.lock().unwrap();
        *clients.open.entry(address).or_insert(0) += 1;
        if clients.last != Some(address) {
            match storage::write_private_durably(&self.path, format!("{address}\n").as_bytes()) {
                Ok(()) => {
                    clients.last = Some(address);
                    crate::log_notice!("radio: the Thread REST API now answers {address} as the last Home Assistant on the encrypted API");
                }
                Err(error) => crate::log_warning!("radio: cannot store the Thread REST client in {}: {error}", self.path.display()),
            }
        }
        ClientSession(Some((self.clone(), address)))
    }

    fn forget(&self) {
        let mut clients = self.clients.lock().unwrap();
        clients.last = None;
        clients.open.clear();
        match fs::remove_file(&self.path) {
            Ok(()) => crate::log_notice!("radio: the Thread REST API answers nobody until Home Assistant connects over the encrypted API again"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => crate::log_warning!("radio: cannot remove the Thread REST client {}: {error}", self.path.display()),
        }
    }

    fn close(&self, address: IpAddr) {
        let mut clients = self.clients.lock().unwrap();
        if let Some(count) = clients.open.get_mut(&address) {
            *count -= 1;
            if *count == 0 {
                clients.open.remove(&address);
            }
        }
    }
}

pub struct ClientSession(Option<(Arc<AllowedClient>, IpAddr)>);

impl Drop for ClientSession {
    fn drop(&mut self) {
        if let Some((client, address)) = self.0.take() {
            client.close(address);
        }
    }
}

fn allowed_client() -> &'static Arc<AllowedClient> {
    static CLIENT: OnceLock<Arc<AllowedClient>> = OnceLock::new();
    CLIENT.get_or_init(|| Arc::new(AllowedClient::load(Path::new(CLIENT_FILE))))
}

pub fn open_client(address: IpAddr) -> Option<ClientSession> {
    (!address.is_unspecified()).then(|| allowed_client().open(address))
}

pub fn forget_client() {
    allowed_client().forget();
}

#[derive(Default)]
struct RateLimitedLog {
    last: HashMap<String, Instant>,
}

impl RateLimitedLog {
    fn due(&mut self, key: &str, now: Instant) -> bool {
        if self.last.len() >= LOG_ENTRIES {
            self.last.retain(|_, logged| now.duration_since(*logged) < LOG_INTERVAL);
        }
        if self.last.get(key).is_some_and(|logged| now.duration_since(*logged) < LOG_INTERVAL) {
            return false;
        }
        if self.last.len() >= LOG_ENTRIES {
            return false;
        }
        self.last.insert(key.to_string(), now);
        true
    }
}

struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(active: &Arc<AtomicUsize>) -> Option<Slot> {
        if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            active.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Slot(active.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn prepare_socket_directory(directory: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(directory)?;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    check_private(directory, true)
}

fn check_private(path: &Path, directory: bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let kind = if directory { metadata.is_dir() } else { metadata.file_type().is_socket() };
    let owner = unsafe { libc::geteuid() };
    if !kind || metadata.uid() != owner || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::other(format!("{} is not a private {} of the agent", path.display(), if directory { "directory" } else { "socket" })));
    }
    Ok(())
}

fn connect_backend(socket: &Path) -> io::Result<UnixStream> {
    if let Some(directory) = socket.parent() {
        check_private(directory, true)?;
    }
    check_private(socket, false)?;
    UnixStream::connect(socket)
}

pub struct RestProxy {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl RestProxy {
    pub fn start() -> io::Result<RestProxy> {
        prepare_socket_directory(Path::new(SOCKET_DIRECTORY))
            .map_err(|error| io::Error::new(error.kind(), format!("cannot prepare {SOCKET_DIRECTORY}: {error}")))?;
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, LISTEN_PORT))
            .map_err(|error| io::Error::new(error.kind(), format!("cannot listen on port {LISTEN_PORT}: {error}")))?;
        let client = allowed_client().clone();
        match client.last() {
            Some(address) => crate::log_notice!("radio: the Thread REST API on port {LISTEN_PORT} answers {address} until another Home Assistant connects"),
            None => crate::log_notice!("radio: the Thread REST API on port {LISTEN_PORT} answers nobody until Home Assistant connects over the encrypted API"),
        }
        RestProxy::start_with(listener, PathBuf::from(SOCKET), client)
    }

    fn start_with(listener: TcpListener, backend: PathBuf, client: Arc<AllowedClient>) -> io::Result<RestProxy> {
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let stop = stop.clone();
            thread::Builder::new().name("rest-proxy".into()).spawn(move || accept_loop(listener, backend, client, stop))?
        };
        Ok(RestProxy { stop, thread: Some(thread) })
    }
}

impl Drop for RestProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn accept_loop(listener: TcpListener, backend: PathBuf, client: Arc<AllowedClient>, stop: Arc<AtomicBool>) {
    let active = Arc::new(AtomicUsize::new(0));
    let mut logged = RateLimitedLog::default();
    while !stop.load(Ordering::SeqCst) {
        let (stream, peer) = match listener.accept() {
            Ok(accepted) => accepted,
            Err(error) => {
                if error.kind() == io::ErrorKind::WouldBlock {
                    thread::sleep(ACCEPT_POLL);
                } else {
                    if logged.due("accept", Instant::now()) {
                        crate::log_warning!("radio: the Thread REST proxy cannot accept: {error}");
                    }
                    thread::sleep(ACCEPT_ERROR_BACKOFF);
                }
                continue;
            }
        };
        let address = peer.ip().to_canonical();
        if !client.permits(address) {
            if logged.due(&address.to_string(), Instant::now()) {
                let reason = if client.last().is_some() { "it is not the Home Assistant address" } else { "no Home Assistant address is known yet" };
                crate::log_notice!("radio: the Thread REST API refused {address}: {reason}");
            }
            continue;
        }
        let Some(slot) = Slot::take(&active) else {
            if logged.due(&address.to_string(), Instant::now()) {
                crate::log_notice!("radio: the Thread REST API refused {address}: {MAX_CONNECTIONS} connections are open");
            }
            continue;
        };
        let (stop, backend) = (stop.clone(), backend.clone());
        let spawned = thread::Builder::new().name("rest-forward".into()).spawn(move || {
            let _slot = slot;
            if let Err(error) = forward(stream, &backend, &stop) {
                crate::log_info!("radio: the Thread REST API cannot reach otbr-agent: {error}");
            }
        });
        if let Err(error) = spawned {
            crate::log_warning!("radio: the Thread REST proxy cannot start a thread: {error}");
        }
    }
}

trait Endpoint {
    fn shutdown_side(&self, how: Shutdown);
}

impl Endpoint for TcpStream {
    fn shutdown_side(&self, how: Shutdown) {
        let _ = self.shutdown(how);
    }
}

impl Endpoint for UnixStream {
    fn shutdown_side(&self, how: Shutdown) {
        let _ = self.shutdown(how);
    }
}

fn forward(client: TcpStream, backend: &Path, stop: &AtomicBool) -> io::Result<()> {
    client.set_nonblocking(false)?;
    let backend = connect_backend(backend)?;
    client.set_read_timeout(Some(READ_SLICE))?;
    client.set_write_timeout(Some(WRITE_TIMEOUT))?;
    client.set_nodelay(true)?;
    backend.set_read_timeout(Some(READ_SLICE))?;
    backend.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let activity = Mutex::new(Instant::now());
    thread::scope(|scope| {
        scope.spawn(|| pump(&backend, &client, &activity, stop));
        pump(&client, &backend, &activity, stop);
    });
    Ok(())
}

fn pump<F, T>(from: &F, to: &T, activity: &Mutex<Instant>, stop: &AtomicBool)
where
    F: Endpoint,
    T: Endpoint,
    for<'a> &'a F: Read,
    for<'a> &'a T: Write,
{
    let (mut source, mut sink) = (from, to);
    let mut buffer = [0u8; BUFFER];
    loop {
        if stop.load(Ordering::SeqCst) || activity.lock().unwrap().elapsed() > IDLE_TIMEOUT {
            break;
        }
        match source.read(&mut buffer) {
            Ok(0) => {
                to.shutdown_side(Shutdown::Write);
                return;
            }
            Ok(length) => {
                if sink.write_all(&buffer[..length]).is_err() {
                    break;
                }
                *activity.lock().unwrap() = Instant::now();
            }
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(_) => break,
        }
    }
    from.shutdown_side(Shutdown::Both);
    to.shutdown_side(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use std::os::unix::net::UnixListener;

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-rest-proxy-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        directory
    }

    fn address(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn client(path: &Path) -> Arc<AllowedClient> {
        Arc::new(AllowedClient::load(path))
    }

    #[test]
    fn nobody_is_allowed_until_a_session_opens() {
        let directory = scratch("nobody");
        let client = client(&directory.join("client"));
        assert!(!client.permits(address("192.0.2.10")));
        assert!(!client.permits(address("127.0.0.1")));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_last_client_and_every_open_session_are_allowed_in_either_notation() {
        let directory = scratch("permits");
        let client = client(&directory.join("client"));
        let first = client.open(address("192.0.2.10"));
        assert!(client.permits(address("192.0.2.10")));
        assert!(client.permits(address("::ffff:192.0.2.10")));
        assert!(!client.permits(address("192.0.2.11")));
        assert!(!client.permits(address("2001:db8::10")));
        let second = client.open(address("::ffff:192.0.2.12"));
        assert!(client.permits(address("192.0.2.10")));
        assert!(client.permits(address("192.0.2.12")));
        assert_eq!(client.last(), Some(address("192.0.2.12")));
        drop(first);
        assert!(!client.permits(address("192.0.2.10")));
        assert!(client.permits(address("192.0.2.12")));
        drop(second);
        assert!(client.permits(address("192.0.2.12")));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_session_stays_allowed_while_another_one_from_the_same_address_ends() {
        let directory = scratch("counted");
        let client = client(&directory.join("client"));
        let first = client.open(address("192.0.2.10"));
        let second = client.open(address("192.0.2.10"));
        client.open(address("192.0.2.11"));
        drop(first);
        assert!(client.permits(address("192.0.2.10")));
        drop(second);
        assert!(!client.permits(address("192.0.2.10")));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_last_address_is_stored_privately_only_when_it_changes_and_survives_a_restart() {
        let directory = scratch("stored");
        let path = directory.join("client");
        let client = client(&path);
        let _session = client.open(address("192.0.2.10"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "192.0.2.10\n");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        fs::remove_file(&path).unwrap();
        let _again = client.open(address("192.0.2.10"));
        assert!(!path.exists());
        let _other = client.open(address("192.0.2.11"));
        let restarted = AllowedClient::load(&path);
        assert!(restarted.permits(address("192.0.2.11")));
        assert!(!restarted.permits(address("192.0.2.10")));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_failed_write_keeps_the_stored_address_and_is_retried_by_the_next_session() {
        let directory = scratch("unwritable");
        let path = directory.join("missing").join("client");
        let client = client(&path);
        let session = client.open(address("192.0.2.10"));
        assert_eq!(client.last(), None);
        assert!(client.permits(address("192.0.2.10")));
        fs::create_dir(directory.join("missing")).unwrap();
        let _next = client.open(address("192.0.2.10"));
        assert_eq!(client.last(), Some(address("192.0.2.10")));
        assert_eq!(fs::read_to_string(&path).unwrap(), "192.0.2.10\n");
        drop(session);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn forgetting_the_client_allows_nobody_and_removes_the_stored_address() {
        let directory = scratch("forget");
        let path = directory.join("client");
        let client = client(&path);
        let first = client.open(address("192.0.2.10"));
        let _second = client.open(address("192.0.2.11"));
        assert!(path.exists());
        client.forget();
        assert_eq!(client.last(), None);
        assert!(!client.permits(address("192.0.2.10")));
        assert!(!client.permits(address("192.0.2.11")));
        assert!(!path.exists());
        assert!(!AllowedClient::load(&path).permits(address("192.0.2.11")));
        drop(first);
        client.forget();
        let _again = client.open(address("192.0.2.12"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "192.0.2.12\n");
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn an_unspecified_peer_opens_no_session() {
        assert!(open_client(address("0.0.0.0")).is_none());
        assert!(open_client(address("::")).is_none());
    }

    #[test]
    fn a_damaged_file_allows_nobody() {
        let directory = scratch("damaged");
        let path = directory.join("client");
        for text in ["", "\n", "not an address\n", "192.0.2.10 192.0.2.11\n", "192.0.2.10/24\n"] {
            fs::write(&path, text).unwrap();
            assert!(!AllowedClient::load(&path).permits(address("192.0.2.10")), "{text:?}");
        }
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_log_line_is_due_once_per_key_and_minute() {
        let mut log = RateLimitedLog::default();
        let start = Instant::now();
        assert!(log.due("192.0.2.1", start));
        assert!(!log.due("192.0.2.1", start + Duration::from_secs(59)));
        assert!(log.due("accept", start + Duration::from_secs(1)));
        assert!(!log.due("accept", start + Duration::from_secs(2)));
        assert!(log.due("192.0.2.1", start + Duration::from_secs(61)));
    }

    #[test]
    fn the_log_memory_stays_bounded() {
        let mut log = RateLimitedLog::default();
        let start = Instant::now();
        for index in 0..LOG_ENTRIES {
            assert!(log.due(&format!("10.0.0.{index}"), start));
        }
        assert!(!log.due("10.0.1.1", start + Duration::from_secs(1)));
        assert_eq!(log.last.len(), LOG_ENTRIES);
        assert!(log.due("10.0.1.1", start + LOG_INTERVAL));
        assert_eq!(log.last.len(), 1);
    }

    fn echo_backend(directory: &Path) -> PathBuf {
        let path = directory.join("rest.sock");
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                thread::spawn(move || {
                    let (mut reader, mut writer) = (&stream, &stream);
                    let mut buffer = [0u8; 256];
                    while let Ok(length) = reader.read(&mut buffer) {
                        if length == 0 || writer.write_all(&buffer[..length]).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        path
    }

    fn proxy(client: Arc<AllowedClient>, directory: &Path) -> (RestProxy, SocketAddr) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        (RestProxy::start_with(listener, echo_backend(directory), client).unwrap(), address)
    }

    fn connect(address: SocketAddr) -> TcpStream {
        let stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream
    }

    fn echoes(stream: &mut TcpStream) -> bool {
        let mut reply = [0u8; 4];
        stream.write_all(b"ping").is_ok() && stream.read_exact(&mut reply).is_ok() && &reply == b"ping"
    }

    fn closed_without_data(stream: &mut TcpStream) -> bool {
        let _ = stream.write_all(b"ping");
        let mut reply = [0u8; 4];
        matches!(stream.read(&mut reply), Ok(0) | Err(_))
    }

    #[test]
    fn the_allowed_peer_is_forwarded_and_every_other_peer_is_closed_at_once() {
        let directory = scratch("forward");
        let client = client(&directory.join("client"));
        let (proxy, listening) = proxy(client.clone(), &directory);
        assert!(closed_without_data(&mut connect(listening)));
        let other = client.open(address("127.0.0.2"));
        assert!(closed_without_data(&mut connect(listening)));
        let session = client.open(address("127.0.0.1"));
        assert!(echoes(&mut connect(listening)));
        drop(other);
        assert!(echoes(&mut connect(listening)));
        drop(session);
        assert!(echoes(&mut connect(listening)));
        let _later = client.open(address("127.0.0.2"));
        assert!(closed_without_data(&mut connect(listening)));
        drop(proxy);
        assert!(TcpStream::connect(listening).is_err());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_backend_socket_that_others_can_use_is_not_trusted() {
        let directory = scratch("open-socket");
        let client = client(&directory.join("client"));
        let _session = client.open(address("127.0.0.1"));
        let (proxy, listening) = proxy(client, &directory);
        assert!(echoes(&mut connect(listening)));
        fs::set_permissions(directory.join("rest.sock"), fs::Permissions::from_mode(0o666)).unwrap();
        assert!(closed_without_data(&mut connect(listening)));
        fs::set_permissions(directory.join("rest.sock"), fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(closed_without_data(&mut connect(listening)));
        drop(proxy);
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_socket_directory_is_made_private() {
        let directory = scratch("directory");
        let private = directory.join("otbr-rest");
        fs::create_dir(&private).unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o755)).unwrap();
        prepare_socket_directory(&private).unwrap();
        assert_eq!(fs::metadata(&private).unwrap().permissions().mode() & 0o777, 0o700);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_number_of_open_connections_is_bounded() {
        let directory = scratch("bounded");
        let client = client(&directory.join("client"));
        let _session = client.open(address("127.0.0.1"));
        let (proxy, listening) = proxy(client, &directory);
        let mut open: Vec<TcpStream> = (0..MAX_CONNECTIONS).map(|_| connect(listening)).collect();
        assert!(open.iter_mut().all(echoes));
        assert!(closed_without_data(&mut connect(listening)));
        drop(open.pop());
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut again = loop {
            let mut stream = connect(listening);
            if echoes(&mut stream) || Instant::now() > deadline {
                break stream;
            }
        };
        assert!(echoes(&mut again));
        drop(proxy);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_closing_proxy_ends_open_connections() {
        let directory = scratch("closing");
        let client = client(&directory.join("client"));
        let _session = client.open(address("127.0.0.1"));
        let (proxy, listening) = proxy(client, &directory);
        let mut open = connect(listening);
        assert!(echoes(&mut open));
        drop(proxy);
        assert!(closed_without_data(&mut open));
        fs::remove_dir_all(&directory).unwrap();
    }
}
