use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use serde_json::Value;

const INPUT_LIMIT: usize = 16 << 20;
const OUTPUT_LIMIT: usize = 1 << 20;

pub struct Pipe {
    commands: Option<OwnedFd>,
    events: Option<OwnedFd>,
    input: Vec<u8>,
    output: Vec<u8>,
}

impl Pipe {
    pub fn new(commands: OwnedFd, events: OwnedFd) -> Self {
        for fd in [&commands, &events] {
            unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
        }
        Self { commands: Some(commands), events: Some(events), input: Vec::new(), output: Vec::new() }
    }

    pub fn events_fd(&self) -> Option<RawFd> {
        self.events.as_ref().map(AsRawFd::as_raw_fd)
    }

    pub fn commands_fd(&self) -> Option<RawFd> {
        self.commands.as_ref().filter(|_| !self.output.is_empty()).map(AsRawFd::as_raw_fd)
    }

    pub fn is_closed(&self) -> bool {
        self.events.is_none() || self.commands.is_none()
    }

    pub fn send(&mut self, message: &Value) {
        if self.commands.is_none() {
            return;
        }
        let mut bytes = serde_json::to_vec(message).unwrap_or_default();
        if self.output.len() + bytes.len() + 1 > OUTPUT_LIMIT {
            self.close("the browser does not read its commands");
            return;
        }
        bytes.push(0);
        self.output.extend_from_slice(&bytes);
        self.flush();
    }

    pub fn flush(&mut self) {
        while !self.output.is_empty() {
            let Some(commands) = &self.commands else { return };
            let written = unsafe { libc::write(commands.as_raw_fd(), self.output.as_ptr().cast(), self.output.len()) };
            if written > 0 {
                self.output.drain(..written as usize);
                continue;
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::WouldBlock => return,
                io::ErrorKind::Interrupted => continue,
                _ => self.close(&format!("commands: {error}")),
            }
        }
    }

    pub fn read(&mut self) -> Vec<Value> {
        let mut buffer = [0u8; 65536];
        while let Some(events) = &self.events {
            let count = unsafe { libc::read(events.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
            if count > 0 {
                self.input.extend_from_slice(&buffer[..count as usize]);
                if self.input.len() > INPUT_LIMIT && !self.input.contains(&0) {
                    self.close("a DevTools message is too long");
                }
                continue;
            }
            if count == 0 {
                self.events = None;
                break;
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::WouldBlock => break,
                io::ErrorKind::Interrupted => continue,
                _ => self.close(&format!("events: {error}")),
            }
        }
        let mut messages = Vec::new();
        while let Some(end) = self.input.iter().position(|byte| *byte == 0) {
            let frame: Vec<u8> = self.input.drain(..=end).collect();
            match serde_json::from_slice(&frame[..end]) {
                Ok(message) => messages.push(message),
                Err(error) => eprintln!("wallview-kiosk: DevTools message dropped: {error}"),
            }
        }
        messages
    }

    fn close(&mut self, reason: &str) {
        eprintln!("wallview-kiosk: DevTools pipe closed: {reason}");
        self.commands = None;
        self.events = None;
        self.input.clear();
        self.output.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::fd::FromRawFd;

    fn pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    fn write(fd: &OwnedFd, bytes: &[u8]) {
        assert_eq!(unsafe { libc::write(fd.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) }, bytes.len() as isize);
    }

    #[test]
    fn frames_split_and_join() {
        let (commands_read, commands_write) = pipe();
        let (events_read, events_write) = pipe();
        let mut client = Pipe::new(commands_write, events_read);
        write(&events_write, b"{\"id\":1,\"result\":{}}\0{\"method\":\"Target.tar");
        let first = client.read();
        assert_eq!(first, vec![json!({"id": 1, "result": {}})]);
        write(&events_write, b"getCrashed\",\"params\":{}}\0not json\0");
        assert_eq!(client.read(), vec![json!({"method": "Target.targetCrashed", "params": {}})]);
        client.send(&json!({"id": 2, "method": "Browser.getVersion"}));
        let mut buffer = [0u8; 256];
        let count = unsafe { libc::read(commands_read.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
        assert_eq!(&buffer[..count as usize], b"{\"id\":2,\"method\":\"Browser.getVersion\"}\0");
        drop(events_write);
        assert!(client.read().is_empty());
        assert!(client.is_closed());
    }

    #[test]
    fn closed_reader_closes_the_client() {
        let (commands_read, commands_write) = pipe();
        let (events_read, _events_write) = pipe();
        let mut client = Pipe::new(commands_write, events_read);
        drop(commands_read);
        client.send(&json!({"id": 1, "method": "Browser.getVersion"}));
        assert!(client.is_closed());
    }
}
