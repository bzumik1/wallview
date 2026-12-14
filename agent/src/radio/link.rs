use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

const SERIAL: &str = "/dev/ttyS5";
const SERIAL_ENV: &str = "WALLVIEW_RADIO_SERIAL";
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

pub trait Link {
    fn send(&mut self, data: &[u8]) -> io::Result<()>;
    fn receive(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize>;
    fn discard_input(&mut self);
}

pub fn serial_path() -> String {
    std::env::var(SERIAL_ENV).unwrap_or_else(|_| SERIAL.to_string())
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn set_hardware_flow(file: &File, hardware_flow: bool) -> io::Result<()> {
    let fd = file.as_raw_fd();
    unsafe {
        let mut termios: libc::termios = std::mem::zeroed();
        check(libc::tcgetattr(fd, &mut termios))?;
        if hardware_flow {
            termios.c_cflag |= libc::CRTSCTS;
        } else {
            termios.c_cflag &= !libc::CRTSCTS;
        }
        check(libc::tcsetattr(fd, libc::TCSANOW, &termios))
    }
}

pub fn modem_lines(file: &File) -> io::Result<libc::c_int> {
    let mut lines: libc::c_int = 0;
    check(unsafe { libc::ioctl(file.as_raw_fd(), libc::TIOCMGET, &mut lines) })?;
    Ok(lines)
}

pub fn clear_to_send(file: &File) -> io::Result<bool> {
    Ok(modem_lines(file)? & libc::TIOCM_CTS != 0)
}

pub fn open_raw(path: &str, hardware_flow: bool) -> io::Result<File> {
    let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK).open(path)?;
    let fd = file.as_raw_fd();
    unsafe {
        if libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) < 0 {
            let error = io::Error::last_os_error();
            return Err(if error.kind() == io::ErrorKind::WouldBlock {
                io::Error::new(io::ErrorKind::WouldBlock, format!("{path} is in use by another program, such as otbr-agent"))
            } else {
                error
            });
        }
        check(libc::ioctl(fd, libc::TIOCEXCL))?;
        let mut termios: libc::termios = std::mem::zeroed();
        check(libc::tcgetattr(fd, &mut termios))?;
        libc::cfmakeraw(&mut termios);
        termios.c_cflag &= !(libc::CRTSCTS | libc::CSTOPB | libc::PARENB);
        if hardware_flow {
            termios.c_cflag |= libc::CRTSCTS;
        }
        termios.c_cflag |= libc::CLOCAL | libc::CREAD;
        termios.c_iflag &= !(libc::IXON | libc::IXOFF | libc::IXANY);
        termios.c_cc[libc::VMIN] = 0;
        termios.c_cc[libc::VTIME] = 2;
        check(libc::cfsetispeed(&mut termios, libc::B115200))?;
        check(libc::cfsetospeed(&mut termios, libc::B115200))?;
        check(libc::tcsetattr(fd, libc::TCSANOW, &termios))?;
        let rts: libc::c_int = libc::TIOCM_RTS;
        if libc::ioctl(fd, libc::TIOCMBIS, &rts) < 0 {
            crate::log_warning!("radio: cannot raise RTS: {}", io::Error::last_os_error());
        }
    }
    Ok(file)
}

pub struct Serial {
    file: File,
}

impl Serial {
    pub fn open() -> io::Result<Serial> {
        Ok(Serial { file: open_raw(&serial_path(), false)? })
    }

    pub fn from_file(file: File) -> Serial {
        Serial { file }
    }

    pub fn file(&self) -> &File {
        &self.file
    }

    fn wait(&self, events: libc::c_short, timeout: Duration) -> io::Result<bool> {
        let mut descriptor = libc::pollfd { fd: self.file.as_raw_fd(), events, revents: 0 };
        let milliseconds = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
        let ready = unsafe { libc::poll(&mut descriptor, 1, milliseconds) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(error) };
        }
        Ok(ready > 0)
    }
}

impl Link for Serial {
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        let deadline = Instant::now() + WRITE_TIMEOUT;
        let mut written = 0;
        while written < data.len() {
            match self.file.write(&data[written..]) {
                Ok(count) => written += count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "serial write timed out"));
                    }
                    self.wait(libc::POLLOUT, left)?;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn receive(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        if !self.wait(libc::POLLIN, timeout)? {
            return Ok(0);
        }
        match self.file.read(buffer) {
            Ok(count) => Ok(count),
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => Ok(0),
            Err(error) => Err(error),
        }
    }

    fn discard_input(&mut self) {
        unsafe {
            libc::tcflush(self.file.as_raw_fd(), libc::TCIFLUSH);
        }
    }
}

pub fn wait_for(link: &mut dyn Link, received: &mut Vec<u8>, timeout: Duration, done: impl Fn(&[u8]) -> bool) -> io::Result<bool> {
    let deadline = Instant::now() + timeout;
    let mut buffer = [0u8; 256];
    loop {
        if done(received) {
            return Ok(true);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        let count = link.receive(&mut buffer, left.min(Duration::from_millis(100)))?;
        received.extend_from_slice(&buffer[..count]);
    }
}

pub fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}
