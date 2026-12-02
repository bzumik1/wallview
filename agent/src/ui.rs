use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::device::Device;
use crate::esphome::{self, KeyStore};
use crate::storage;
use crate::wifi;

const SOCKET: &str = "/run/wallview/ui.sock";
const PASSWD: &str = "/etc/passwd";
const UI_USER: &str = "wallview-ui";
const TIME_SYNCED: &str = "/run/wallview/time-synced";
const TICK: Duration = Duration::from_secs(1);
const MAX_LINE: usize = 64 * 1024;
const MAX_LINES_PER_SECOND: u32 = 20;

pub fn run(device: Device, keys: KeyStore) {
    let listener = match bind() {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("wallview-agent: ui: cannot listen on {SOCKET}: {error}");
            return;
        }
    };
    for stream in listener.incoming().flatten() {
        let (device, keys) = (device.clone(), keys.clone());
        thread::spawn(move || {
            if let Err(error) = serve(stream, &device, &keys) {
                eprintln!("wallview-agent: ui: {error}");
            }
        });
    }
}

fn bind() -> io::Result<UnixListener> {
    if let Some(directory) = Path::new(SOCKET).parent() {
        fs::create_dir_all(directory)?;
    }
    match fs::remove_file(SOCKET) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(SOCKET)?;
    let mode = match ui_identity() {
        Some((_, group)) => {
            std::os::unix::fs::chown(SOCKET, None, Some(group))?;
            0o660
        }
        None => 0o600,
    };
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(mode))?;
    Ok(listener)
}

fn ui_identity() -> Option<(u32, u32)> {
    passwd_entry(&fs::read_to_string(PASSWD).ok()?, UI_USER)
}

fn passwd_entry(passwd: &str, user: &str) -> Option<(u32, u32)> {
    passwd.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 4 || fields[0] != user {
            return None;
        }
        Some((fields[2].parse().ok()?, fields[3].parse().ok()?))
    })
}

fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let mut credentials = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut credentials as *mut libc::ucred as *mut libc::c_void,
            &mut length,
        )
    };
    if result == 0 {
        Ok(credentials.uid)
    } else {
        Err(io::Error::last_os_error())
    }
}

fn allowed(uid: u32, ui_uid: Option<u32>) -> bool {
    uid == 0 || Some(uid) == ui_uid
}

fn serve(stream: UnixStream, device: &Device, keys: &KeyStore) -> io::Result<()> {
    let uid = peer_uid(&stream)?;
    if !allowed(uid, ui_identity().map(|(uid, _)| uid)) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("refused uid {uid}")));
    }
    let reader = stream.try_clone()?;
    thread::spawn(move || drain(reader));
    let mut writer = stream;
    let mut last = String::new();
    loop {
        let line = state(device, keys).to_string();
        if line != last {
            writer.write_all(line.as_bytes())?;
            writer.write_all(b"\n")?;
            last = line;
        }
        thread::sleep(TICK);
    }
}

fn drain(stream: UnixStream) {
    let mut reader = BufReader::new(&stream);
    let mut window = Instant::now();
    let mut lines = 0;
    while let Ok(Some(_)) = read_line(&mut reader) {
        if window.elapsed() >= Duration::from_secs(1) {
            window = Instant::now();
            lines = 0;
        }
        lines += 1;
        if lines > MAX_LINES_PER_SECOND {
            break;
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn read_line(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(None);
        }
        let (taken, done) = match available.iter().position(|byte| *byte == b'\n') {
            Some(end) => (end + 1, true),
            None => (available.len(), false),
        };
        line.extend_from_slice(&available[..taken]);
        reader.consume(taken);
        if line.len() > MAX_LINE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
        }
        if done {
            break;
        }
    }
    serde_json::from_slice::<Value>(&line)
        .ok()
        .filter(|value| value.get("type").is_some_and(Value::is_string))
        .map(Some)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a message"))
}

fn state(device: &Device, keys: &KeyStore) -> Value {
    let link = device.wifi_link();
    let address = device.ip_address();
    json!({
        "type": "state",
        "panel": {
            "name": device.name,
            "node": device.node_name(),
            "version": env!("CARGO_PKG_VERSION"),
        },
        "wifi": {
            "configured": wifi::configured(),
            "connected": !address.is_empty(),
            "ssid": link.ssid,
            "signal_dbm": link.signal_dbm,
            "address": address,
        },
        "home_assistant": {
            "url": device.url(),
            "url_configured": device.url_configured(),
            "api_key": keys.current().is_some(),
            "connected": esphome::keyed_connections() > 0,
        },
        "time": {
            "synchronized": Path::new(TIME_SYNCED).exists(),
        },
        "display": {
            "on": device.backlight_on(),
        },
        "problems": {
            "temperature_sensor": device.cpu_temperature().is_none(),
            "throttled": device.throttled(),
            "storage": !storage::ready(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_ui_user_in_passwd() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\nwallview-ui:x:1103:1103::/nonexistent:/bin/false\n";
        assert_eq!(passwd_entry(passwd, "wallview-ui"), Some((1103, 1103)));
        assert_eq!(passwd_entry(passwd, "wallview"), None);
        assert_eq!(passwd_entry("wallview-ui:x:abc:1\n", "wallview-ui"), None);
    }

    #[test]
    fn accepts_only_root_and_the_ui_user() {
        assert!(allowed(0, None));
        assert!(allowed(1103, Some(1103)));
        assert!(!allowed(1100, Some(1103)));
        assert!(!allowed(1100, None));
    }

    #[test]
    fn reads_messages_and_rejects_long_or_untyped_lines() {
        let mut input = BufReader::new(&b"{\"type\":\"screen\",\"name\":\"setup\"}\n{\"name\":1}\n"[..]);
        assert_eq!(read_line(&mut input).unwrap().unwrap()["name"], "setup");
        assert!(read_line(&mut input).is_err());
        assert!(read_line(&mut input).unwrap().is_none());
        let long = format!("{{\"type\":\"{}\"}}\n", "x".repeat(MAX_LINE));
        let mut input = BufReader::new(long.as_bytes());
        assert!(read_line(&mut input).is_err());
    }
}
