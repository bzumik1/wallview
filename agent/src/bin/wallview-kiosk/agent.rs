use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const MAX_LINE: usize = 16 * 1024;
const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const STABLE: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Navigate(String),
    Reload,
    Ping(u64),
    Freeze,
    Thaw,
    StopBrowser,
    StartBrowser,
    RestartBrowser { fresh: bool },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Connected,
    Command(Command),
    Lost,
}

pub fn parse(line: &str) -> Option<Command> {
    let words: Vec<&str> = line.split(' ').collect();
    Some(match words.as_slice() {
        ["navigate", url] if url.starts_with("http://") || url.starts_with("https://") => Command::Navigate(url.to_string()),
        ["reload"] => Command::Reload,
        ["ping", id] => Command::Ping(id.parse().ok()?),
        ["freeze"] => Command::Freeze,
        ["thaw"] => Command::Thaw,
        ["stop-browser"] => Command::StopBrowser,
        ["start-browser"] => Command::StartBrowser,
        ["restart-browser"] => Command::RestartBrowser { fresh: false },
        ["restart-browser", "fresh"] => Command::RestartBrowser { fresh: true },
        _ => return None,
    })
}

pub struct Link {
    path: PathBuf,
    stream: Option<UnixStream>,
    input: Vec<u8>,
    next_connect: Instant,
    backoff: Duration,
    connected_at: Option<Instant>,
}

impl Link {
    pub fn new(path: PathBuf, now: Instant) -> Self {
        Self { path, stream: None, input: Vec::new(), next_connect: now, backoff: MIN_BACKOFF, connected_at: None }
    }

    pub fn fd(&self) -> Option<RawFd> {
        self.stream.as_ref().map(AsRawFd::as_raw_fd)
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.stream.is_none().then_some(self.next_connect)
    }

    pub fn connect(&mut self, now: Instant) -> Vec<Event> {
        if self.stream.is_some() || now < self.next_connect {
            return Vec::new();
        }
        match connect_nonblocking(&self.path) {
            Ok(stream) => {
                self.stream = Some(stream);
                self.connected_at = Some(now);
                self.input.clear();
                vec![Event::Connected]
            }
            Err(_) => {
                self.schedule(now);
                Vec::new()
            }
        }
    }

    fn schedule(&mut self, now: Instant) {
        self.next_connect = now + self.backoff;
        self.backoff = (self.backoff * 2).min(MAX_BACKOFF);
    }

    fn drop_connection(&mut self, now: Instant) -> Event {
        self.stream = None;
        self.input.clear();
        if self.connected_at.take().is_some_and(|at| now.saturating_duration_since(at) >= STABLE) {
            self.backoff = MIN_BACKOFF;
        }
        self.schedule(now);
        Event::Lost
    }

    pub fn send(&mut self, line: &str, now: Instant) -> Option<Event> {
        let stream = self.stream.as_ref()?;
        let bytes = format!("{line}\n");
        let written = unsafe { libc::send(stream.as_raw_fd(), bytes.as_ptr().cast(), bytes.len(), libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT) };
        if written == bytes.len() as isize {
            return None;
        }
        Some(self.drop_connection(now))
    }

    pub fn read(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        let mut buffer = [0u8; 4096];
        while let Some(mut stream) = self.stream.as_ref() {
            match stream.read(&mut buffer) {
                Ok(0) => {
                    events.push(self.drop_connection(now));
                    return events;
                }
                Ok(count) => self.input.extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    events.push(self.drop_connection(now));
                    return events;
                }
            }
            self.split_lines(&mut events);
            if self.input.len() > MAX_LINE {
                events.push(self.drop_connection(now));
                return events;
            }
        }
        events
    }

    fn split_lines(&mut self, events: &mut Vec<Event>) {
        while let Some(end) = self.input.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.input.drain(..=end).collect();
            if end > MAX_LINE {
                continue;
            }
            let text = String::from_utf8_lossy(&line[..end]);
            if let Some(command) = parse(&text) {
                events.push(Event::Command(command));
            }
        }
    }
}

fn connect_nonblocking(path: &std::path::Path) -> io::Result<UnixStream> {
    let bytes = path.as_os_str().as_bytes();
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= address.sun_path.len() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (target, byte) in address.sun_path.iter_mut().zip(bytes) {
        *target = *byte as libc::c_char;
    }
    let raw = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = unsafe { OwnedFd::from_raw_fd(raw) };
    let length = (std::mem::size_of::<libc::sa_family_t>() + bytes.len() + 1) as libc::socklen_t;
    if unsafe { libc::connect(socket.as_raw_fd(), (&address as *const libc::sockaddr_un).cast(), length) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(UnixStream::from(socket))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    #[test]
    fn commands() {
        assert_eq!(parse("navigate https://ha.example/x"), Some(Command::Navigate("https://ha.example/x".into())));
        assert_eq!(parse("navigate file:///etc/passwd"), None);
        assert_eq!(parse("ping 7"), Some(Command::Ping(7)));
        assert_eq!(parse("ping x"), None);
        assert_eq!(parse("restart-browser fresh"), Some(Command::RestartBrowser { fresh: true }));
        assert_eq!(parse("restart-browser"), Some(Command::RestartBrowser { fresh: false }));
        assert_eq!(parse("restart-browser stale"), None);
        assert_eq!(parse("freeze"), Some(Command::Freeze));
        assert_eq!(parse("unknown"), None);
    }

    #[test]
    fn connects_reads_sends_and_backs_off() {
        let directory = std::env::temp_dir().join(format!("wallview-kiosk-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("agent.sock");
        let start = Instant::now();
        let mut link = Link::new(path.clone(), start);
        assert!(link.connect(start).is_empty());
        assert_eq!(link.next_deadline(), Some(start + MIN_BACKOFF));
        assert!(link.connect(start).is_empty());
        let listener = UnixListener::bind(&path).unwrap();
        let later = start + MIN_BACKOFF;
        assert_eq!(link.connect(later), vec![Event::Connected]);
        let (mut peer, _) = listener.accept().unwrap();
        assert_eq!(link.send("hello chromium", later), None);
        let mut reader = BufReader::new(peer.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "hello chromium\n");
        peer.write_all(b"ping 3\nbogus\nfreeze\nnavig").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(link.read(later), vec![Event::Command(Command::Ping(3)), Event::Command(Command::Freeze)]);
        peer.write_all(b"ate https://ha.example/\n").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(link.read(later), vec![Event::Command(Command::Navigate("https://ha.example/".into()))]);
        drop(peer);
        drop(reader);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(link.read(later), vec![Event::Lost]);
        assert!(link.fd().is_none());
        assert_eq!(link.next_deadline(), Some(later + MIN_BACKOFF * 2));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn an_overlong_line_drops_the_connection() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let now = Instant::now();
        let mut link = Link::new(PathBuf::from("/nonexistent"), now);
        link.stream = Some(ours);
        theirs.write_all(&vec![b'x'; MAX_LINE + 10]).unwrap();
        assert_eq!(link.read(now), vec![Event::Lost]);
    }

    #[test]
    fn an_overlong_tail_after_a_line_drops_the_connection() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let now = Instant::now();
        let mut link = Link::new(PathBuf::from("/nonexistent"), now);
        link.stream = Some(ours);
        let mut bytes = b"ping 1\n".to_vec();
        bytes.extend(vec![b'x'; MAX_LINE + 10]);
        theirs.write_all(&bytes).unwrap();
        assert_eq!(link.read(now), vec![Event::Command(Command::Ping(1)), Event::Lost]);
    }
}
