use std::collections::VecDeque;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::clock;
use crate::device::Device;
use crate::esphome::{self, KeyStore};
use crate::storage;
use crate::wifi;

const SOCKET: &str = "/run/wallview/ui.sock";
const PASSWD: &str = "/etc/passwd";
const GROUP: &str = "/etc/group";
const UI_USER: &str = "wallview-ui";
const TICK: Duration = Duration::from_secs(1);
const POLL_MS: i32 = 1000;
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_BACKOFF: Duration = Duration::from_secs(1);
const MAX_CLIENTS: usize = 4;
const MAX_LINE: usize = 64 * 1024;
const MAX_LINES_PER_SECOND: u32 = 20;
const MAX_ORIGIN: usize = 255;
const HEAT_HOLD: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Latest {
    line: Mutex<String>,
    version: AtomicU64,
}

impl Latest {
    fn publish(&self, line: String) {
        let mut current = self.line.lock().unwrap();
        if *current != line {
            *current = line;
            self.version.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn get(&self) -> (u64, String) {
        let current = self.line.lock().unwrap();
        (self.version.load(Ordering::SeqCst), current.clone())
    }
}

type Clients = Arc<Mutex<VecDeque<(u64, UnixStream)>>>;

pub fn run(device: Device, keys: KeyStore) {
    let listener = match bind() {
        Ok(listener) => listener,
        Err(error) => {
            crate::log_warning!("ui: cannot listen on {SOCKET}: {error}");
            return;
        }
    };
    let latest = Arc::new(Latest::default());
    let clients: Clients = Arc::default();
    let (publisher, watched) = (latest.clone(), clients.clone());
    thread::spawn(move || {
        let mut heat = Heat::default();
        let mut watch = wifi::Watch::start();
        loop {
            let overheating = heat.update(device.frequency_at_minimum(), Instant::now());
            let line = if watched.lock().unwrap().is_empty() { String::new() } else { state(&device, &keys, overheating, &mut watch).to_string() };
            publisher.publish(line);
            thread::sleep(TICK);
        }
    });
    let mut next_id = 0u64;
    loop {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) => {
                crate::log_notice!("ui: accept: {error}");
                thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
        };
        match peer_uid(&stream) {
            Ok(uid) if allowed(uid, ui_user().map(|(uid, _)| uid)) => {}
            Ok(uid) => {
                crate::log_notice!("ui: refused uid {uid}");
                continue;
            }
            Err(error) => {
                crate::log_notice!("ui: peer credentials: {error}");
                continue;
            }
        }
        next_id += 1;
        let id = next_id;
        if !register(&clients, id, &stream) {
            continue;
        }
        let (latest, clients_for_thread) = (latest.clone(), clients.clone());
        let spawned = thread::Builder::new().name("ui-client".into()).spawn(move || {
            if let Err(error) = serve(&stream, &latest) {
                crate::log_notice!("ui: {error}");
            }
            unregister(&clients_for_thread, id);
        });
        if let Err(error) = spawned {
            crate::log_warning!("ui: cannot start a client thread: {error}");
            unregister(&clients, id);
        }
    }
}

fn register(clients: &Clients, id: u64, stream: &UnixStream) -> bool {
    let Ok(handle) = stream.try_clone() else {
        return false;
    };
    let mut clients = clients.lock().unwrap();
    while clients.len() >= MAX_CLIENTS {
        if let Some((_, oldest)) = clients.pop_front() {
            let _ = oldest.shutdown(std::net::Shutdown::Both);
        }
    }
    clients.push_back((id, handle));
    true
}

fn unregister(clients: &Clients, id: u64) {
    let mut clients = clients.lock().unwrap();
    if let Some(index) = clients.iter().position(|(client, _)| *client == id) {
        if let Some((_, stream)) = clients.remove(index) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

fn bind() -> io::Result<UnixListener> {
    if let Some(directory) = Path::new(SOCKET).parent() {
        fs::create_dir_all(directory)?;
    }
    if UnixStream::connect(SOCKET).is_ok() {
        return Err(io::Error::new(io::ErrorKind::AddrInUse, "another agent serves the socket"));
    }
    match fs::remove_file(SOCKET) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(SOCKET)?;
    let group = fs::read_to_string(PASSWD).ok().zip(fs::read_to_string(GROUP).ok()).and_then(|(passwd, group)| socket_group(&passwd, &group));
    let mode = match group {
        Some(group) => {
            std::os::unix::fs::chown(SOCKET, None, Some(group))?;
            0o660
        }
        None => 0o600,
    };
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(mode))?;
    Ok(listener)
}

fn ui_user() -> Option<(u32, u32)> {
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

fn socket_group(passwd: &str, group: &str) -> Option<u32> {
    let (gid, members) = group.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 4 || fields[0] != UI_USER {
            return None;
        }
        Some((fields[2].parse::<u32>().ok()?, fields[3].to_string()))
    })?;
    let others_are_members = members.split(',').any(|member| !member.is_empty() && member != UI_USER);
    let others_have_it_as_primary = passwd.lines().any(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        fields.len() >= 4 && fields[0] != UI_USER && fields[3].parse::<u32>().ok() == Some(gid)
    });
    (!others_are_members && !others_have_it_as_primary).then_some(gid)
}

pub(crate) fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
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

fn serve(stream: &UnixStream, latest: &Latest) -> io::Result<()> {
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let mut writer = stream;
    let mut reader = stream;
    let mut incoming = Incoming::default();
    let mut sent = None;
    let mut buffer = [0u8; 8192];
    loop {
        let (version, line) = latest.get();
        if sent != Some(version) && !line.is_empty() {
            writer.write_all(line.as_bytes())?;
            writer.write_all(b"\n")?;
            sent = Some(version);
        }
        let mut poll = libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLIN | libc::POLLRDHUP, revents: 0 };
        let ready = unsafe { libc::poll(&mut poll, 1, POLL_MS) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if poll.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            return Ok(());
        }
        if poll.revents & (libc::POLLIN | libc::POLLRDHUP) != 0 {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                return Ok(());
            }
            incoming.push(&buffer[..count], Instant::now())?;
        }
    }
}

#[derive(Default)]
struct Incoming {
    partial: Vec<u8>,
    window: Option<Instant>,
    lines: u32,
}

impl Incoming {
    fn push(&mut self, bytes: &[u8], now: Instant) -> io::Result<Vec<Value>> {
        let mut messages = Vec::new();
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
                self.lines = 0;
            }
            self.lines += 1;
            if self.lines > MAX_LINES_PER_SECOND {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "too many lines"));
            }
            let message = serde_json::from_slice::<Value>(&self.partial)
                .ok()
                .filter(|value| value.get("type").is_some_and(Value::is_string))
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a message"))?;
            messages.push(message);
            self.partial.clear();
        }
        Ok(messages)
    }
}

#[derive(Default)]
struct Heat {
    hot: bool,
    changing_since: Option<Instant>,
}

impl Heat {
    fn update(&mut self, at_minimum: bool, now: Instant) -> bool {
        if at_minimum == self.hot {
            self.changing_since = None;
        } else {
            let since = *self.changing_since.get_or_insert(now);
            if now.duration_since(since) >= HEAT_HOLD {
                self.hot = at_minimum;
                self.changing_since = None;
            }
        }
        self.hot
    }
}

pub(crate) fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let origin = format!("{scheme}://{host}");
    (!host.is_empty() && origin.len() <= MAX_ORIGIN).then_some(origin)
}

fn display(on: bool, dark_room: Option<bool>) -> Value {
    json!({"on": on, "dark_room": dark_room})
}

fn state(device: &Device, keys: &KeyStore, overheating: bool, watch: &mut wifi::Watch) -> Value {
    let link = device.wifi_link();
    let address = device.ip_address();
    let connected = link.associated && !address.is_empty();
    let report = watch.report(link.associated, !address.is_empty(), Instant::now());
    let in_range: Vec<Value> = report.in_range.iter().map(|network| json!({"ssid": network.ssid, "signal_dbm": network.signal_dbm})).collect();
    let time_source = clock::source();
    let update = device.update.last_update();
    json!({
        "type": "state",
        "panel": {
            "name": device.name,
            "node": device.node_name(),
            "version": crate::os_release::version_or_unknown(),
        },
        "wifi": {
            "configured": wifi::configured(),
            "connected": connected,
            "network": report.network,
            "state": report.state,
            "error": report.error,
            "ssid": link.ssid,
            "signal_dbm": link.signal_dbm,
            "address": address,
            "in_range": in_range,
        },
        "home_assistant": {
            "origin": device.url_configured().then(|| origin(&device.url())).flatten(),
            "api_key": keys.current().is_some(),
            "connected": esphome::home_assistant_connected(),
            "signed_in": device.tokens.signed_in(),
        },
        "time": {
            "synchronized": time_source.is_some(),
            "source": time_source,
            "boot_epoch": (time_source == Some("home_assistant")).then(clock::boot_epoch).flatten(),
            "zone": clock::zone(),
        },
        "display": display(device.backlight_on(), device.dark_room.get()),
        "voice": {
            "streaming": device.voice.streaming(),
        },
        "update": {
            "state": update.phase.text(),
            "version": update.version,
            "progress": update.progress,
            "detail": update.detail,
            "result_id": update.result_id,
        },
        "problems": {
            "temperature_sensor": device.cpu_temperature().is_none(),
            "overheating": overheating,
            "storage": !storage::ready(),
        },
        "browser": {
            "connected": device.engine.connected(),
            "page": device.engine.page().map(|page| page.class.name()),
            "failing": device.engine.failing(),
            "stalled": device.engine.stalled(),
            "certificate": device.engine.certificate_error(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWD_TEXT: &str = "root:x:0:0:root:/root:/bin/sh\nkiosk:x:1100:1100::/home/kiosk:/bin/false\ncompositor:x:1102:1101::/nonexistent:/bin/false\nwallview-ui:x:1104:1104::/nonexistent:/bin/false\n";

    #[test]
    fn finds_the_ui_user_in_passwd() {
        assert_eq!(passwd_entry(PASSWD_TEXT, "wallview-ui"), Some((1104, 1104)));
        assert_eq!(passwd_entry(PASSWD_TEXT, "wallview"), None);
        assert_eq!(passwd_entry("wallview-ui:x:abc:1\n", "wallview-ui"), None);
    }

    #[test]
    fn uses_only_a_group_of_the_ui_user_alone() {
        assert_eq!(socket_group(PASSWD_TEXT, "wayland:x:1101:kiosk,wallview-ui\nwallview-ui:x:1104:\n"), Some(1104));
        assert_eq!(socket_group(PASSWD_TEXT, "wallview-ui:x:1104:wallview-ui\n"), Some(1104));
        assert_eq!(socket_group(PASSWD_TEXT, "wallview-ui:x:1104:kiosk\n"), None);
        assert_eq!(socket_group(PASSWD_TEXT, "wallview-ui:x:1101:\n"), None);
        assert_eq!(socket_group(PASSWD_TEXT, "wayland:x:1101:\n"), None);
    }

    #[test]
    fn accepts_only_root_and_the_ui_user() {
        assert!(allowed(0, None));
        assert!(allowed(1104, Some(1104)));
        assert!(!allowed(1100, Some(1104)));
        assert!(!allowed(1100, None));
    }

    #[test]
    fn reads_messages_and_rejects_long_untyped_or_flooding_lines() {
        let start = Instant::now();
        let mut incoming = Incoming::default();
        let messages = incoming.push(b"{\"type\":\"screen\",\"name\":\"setup\"}\n{\"type\":\"he", start).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["name"], "setup");
        assert_eq!(incoming.push(b"artbeat\"}\n", start).unwrap()[0]["type"], "heartbeat");
        assert!(Incoming::default().push(b"{\"name\":1}\n", start).is_err());
        assert!(Incoming::default().push(&vec![b'x'; MAX_LINE + 1], start).is_err());
        let flood = b"{\"type\":\"x\"}\n".repeat(MAX_LINES_PER_SECOND as usize + 1);
        assert!(Incoming::default().push(&flood, start).is_err());
        let mut paced = Incoming::default();
        for second in 0..3 {
            let now = start + Duration::from_secs(second);
            assert!(paced.push(&b"{\"type\":\"x\"}\n".repeat(MAX_LINES_PER_SECOND as usize), now).is_ok());
        }
    }

    #[test]
    fn overheating_changes_only_after_a_minute() {
        let start = Instant::now();
        let mut heat = Heat::default();
        assert!(!heat.update(true, start));
        assert!(!heat.update(true, start + Duration::from_secs(59)));
        assert!(heat.update(true, start + Duration::from_secs(60)));
        assert!(heat.update(false, start + Duration::from_secs(61)));
        assert!(heat.update(true, start + Duration::from_secs(62)));
        assert!(heat.update(false, start + Duration::from_secs(63)));
        assert!(!heat.update(false, start + Duration::from_secs(123)));
    }

    #[test]
    fn sends_the_dark_room_as_true_false_or_null() {
        assert_eq!(display(true, Some(true)).to_string(), r#"{"dark_room":true,"on":true}"#);
        assert_eq!(display(true, Some(false)).to_string(), r#"{"dark_room":false,"on":true}"#);
        assert_eq!(display(false, None).to_string(), r#"{"dark_room":null,"on":false}"#);
    }

    #[test]
    fn a_client_thread_ends_when_the_client_leaves() {
        let (server, client) = UnixStream::pair().unwrap();
        let latest = Arc::new(Latest::default());
        latest.publish("{\"type\":\"state\"}".into());
        let worker = {
            let latest = latest.clone();
            thread::spawn(move || serve(&server, &latest))
        };
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(&client), &mut line).unwrap();
        assert_eq!(line, "{\"type\":\"state\"}\n");
        drop(client);
        let start = Instant::now();
        while !worker.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn passes_only_the_origin_of_the_dashboard() {
        assert_eq!(origin("https://user:secret@ha.example:8123/lovelace/0?token=x#y"), Some("https://ha.example:8123".into()));
        assert_eq!(origin("http://homeassistant.local:8123"), Some("http://homeassistant.local:8123".into()));
        assert_eq!(origin("file:///etc/passwd"), None);
        assert_eq!(origin("https:///path"), None);
        assert_eq!(origin(&format!("https://{}", "a".repeat(300))), None);
    }
}
