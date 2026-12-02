use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

const SOCKET: &str = "/dev/log";
const TAG: &str = "wallview-agent";
const FACILITY_USER: u8 = 1;
const MAX_MESSAGE: usize = 900;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Err = 3,
    Warning = 4,
    Notice = 5,
    Info = 6,
}

struct Writer {
    socket: Option<UnixDatagram>,
    address: libc::sockaddr_un,
    address_length: libc::socklen_t,
    dropped: AtomicU64,
    unreported: AtomicU64,
}

static WRITER: OnceLock<Writer> = OnceLock::new();

fn socket_address(path: &str) -> (libc::sockaddr_un, libc::socklen_t) {
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (target, byte) in address.sun_path.iter_mut().zip(path.bytes()) {
        *target = byte as libc::c_char;
    }
    let length = std::mem::size_of::<libc::sa_family_t>() + path.len() + 1;
    (address, length as libc::socklen_t)
}

fn writer() -> &'static Writer {
    WRITER.get_or_init(|| {
        let (address, address_length) = socket_address(SOCKET);
        Writer {
            socket: UnixDatagram::unbound().ok(),
            address,
            address_length,
            dropped: AtomicU64::new(0),
            unreported: AtomicU64::new(0),
        }
    })
}

pub fn clean(message: &str, limit: usize) -> String {
    let mut cleaned = String::with_capacity(message.len().min(limit));
    for character in message.chars() {
        let character = if character.is_control() { ' ' } else { character };
        if cleaned.len() + character.len_utf8() > limit {
            break;
        }
        cleaned.push(character);
    }
    cleaned
}

pub fn format_record(priority: Priority, pid: u32, message: &str) -> String {
    let value = FACILITY_USER * 8 + priority as u8;
    format!("<{value}>{TAG}[{pid}]: {}", clean(message, MAX_MESSAGE))
}

enum Outcome {
    Sent,
    Dropped,
    Unavailable,
}

impl Writer {
    fn send(&self, record: &str) -> Outcome {
        let Some(socket) = &self.socket else {
            return Outcome::Unavailable;
        };
        let result = unsafe {
            libc::sendto(
                socket.as_raw_fd(),
                record.as_ptr() as *const libc::c_void,
                record.len(),
                libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                &self.address as *const libc::sockaddr_un as *const libc::sockaddr,
                self.address_length,
            )
        };
        if result >= 0 {
            return Outcome::Sent;
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ENOENT | libc::ECONNREFUSED | libc::ENOTSOCK | libc::EPROTOTYPE | libc::EACCES | libc::ENOTDIR) => Outcome::Unavailable,
            _ => Outcome::Dropped,
        }
    }

    fn write(&self, priority: Priority, message: &str) {
        let pid = std::process::id();
        match self.send(&format_record(priority, pid, message)) {
            Outcome::Sent => {
                let unreported = self.unreported.swap(0, Ordering::Relaxed);
                if unreported > 0 {
                    let total = self.dropped.load(Ordering::Relaxed);
                    let note = format!("{unreported} log lines dropped while the system log was busy, {total} since the start");
                    if !matches!(self.send(&format_record(Priority::Notice, pid, &note)), Outcome::Sent) {
                        self.unreported.fetch_add(unreported, Ordering::Relaxed);
                    }
                }
            }
            Outcome::Dropped => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                self.unreported.fetch_add(1, Ordering::Relaxed);
            }
            Outcome::Unavailable => {
                let _ = writeln!(std::io::stderr(), "{}", clean(message, MAX_MESSAGE));
            }
        }
    }
}

pub fn write(priority: Priority, message: &str) {
    if cfg!(test) {
        return;
    }
    writer().write(priority, message);
}

#[macro_export]
macro_rules! log_err {
    ($($argument:tt)*) => { $crate::log::write($crate::log::Priority::Err, &format!($($argument)*)) };
}

#[macro_export]
macro_rules! log_warning {
    ($($argument:tt)*) => { $crate::log::write($crate::log::Priority::Warning, &format!($($argument)*)) };
}

#[macro_export]
macro_rules! log_notice {
    ($($argument:tt)*) => { $crate::log::write($crate::log::Priority::Notice, &format!($($argument)*)) };
}

#[macro_export]
macro_rules! log_info {
    ($($argument:tt)*) => { $crate::log::write($crate::log::Priority::Info, &format!($($argument)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_a_user_facility_record_without_a_timestamp() {
        assert_eq!(format_record(Priority::Warning, 42, "radio: retrying"), "<12>wallview-agent[42]: radio: retrying");
        assert_eq!(format_record(Priority::Err, 1, "x"), "<11>wallview-agent[1]: x");
        assert_eq!(format_record(Priority::Notice, 1, "x"), "<13>wallview-agent[1]: x");
        assert_eq!(format_record(Priority::Info, 1, "x"), "<14>wallview-agent[1]: x");
    }

    #[test]
    fn keeps_one_line_and_cuts_on_a_character_boundary() {
        assert_eq!(clean("first\nsecond\tthird\u{1b}", 100), "first second third ");
        assert_eq!(clean("aé", 2), "a");
        assert_eq!(clean("aé", 3), "aé");
        let record = format_record(Priority::Info, 7, &"ž".repeat(1000));
        assert!(record.len() <= MAX_MESSAGE + 32);
        assert!(record.is_char_boundary(record.len()));
    }

    #[test]
    fn counts_drops_and_reports_a_missing_socket() {
        let directory = std::env::temp_dir().join(format!("wallview-log-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&directory);
        let path = directory.join("dev-log");
        let _ = std::fs::remove_file(&path);
        let (address, address_length) = socket_address(path.to_str().unwrap());
        let writer = Writer {
            socket: UnixDatagram::unbound().ok(),
            address,
            address_length,
            dropped: AtomicU64::new(0),
            unreported: AtomicU64::new(0),
        };
        assert!(matches!(writer.send("x"), Outcome::Unavailable));
        let receiver = UnixDatagram::bind(&path).unwrap();
        writer.write(Priority::Notice, "hello");
        let mut buffer = [0u8; 256];
        let length = receiver.recv(&mut buffer).unwrap();
        assert!(std::str::from_utf8(&buffer[..length]).unwrap().ends_with(": hello"));
        let mut sent = 0;
        while matches!(writer.send("filler"), Outcome::Sent) {
            sent += 1;
            assert!(sent < 1_000_000);
        }
        writer.write(Priority::Notice, "lost");
        assert_eq!(writer.dropped.load(Ordering::Relaxed), 1);
        assert_eq!(writer.unreported.load(Ordering::Relaxed), 1);
        receiver.set_nonblocking(true).unwrap();
        while receiver.recv(&mut buffer).is_ok() {}
        writer.write(Priority::Notice, "back");
        assert_eq!(writer.unreported.load(Ordering::Relaxed), 0);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
