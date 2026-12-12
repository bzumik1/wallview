use std::collections::VecDeque;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::brightness::Facts;
use crate::clock;
use crate::control_centre::{self, Event};
use crate::device::Device;
use crate::esphome::{self, KeyStore};
use crate::push;
use crate::screensaver::Sleep;
use crate::storage;
use crate::voice::Mode;
use crate::wifi;

const SOCKET: &str = "/run/wallview/ui.sock";
const PASSWD: &str = "/etc/passwd";
const GROUP: &str = "/etc/group";
const UI_USER: &str = "wallview-ui";
const TICK: Duration = Duration::from_secs(1);
const PUSH_GAP: Duration = Duration::from_millis(100);
const POLL_MS: i32 = 1000;
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_BACKOFF: Duration = Duration::from_secs(1);
const MAX_CLIENTS: usize = 4;
const MAX_LINE: usize = 64 * 1024;
const MAX_LINES_PER_SECOND: u32 = 60;
const MAX_ORIGIN: usize = 255;
const HEAT_HOLD: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Latest {
    line: Mutex<String>,
    version: AtomicU64,
}

impl Latest {
    fn publish(&self, line: String) -> bool {
        let mut current = self.line.lock().unwrap();
        if *current == line {
            return false;
        }
        *current = line;
        self.version.fetch_add(1, Ordering::SeqCst);
        true
    }

    fn get(&self) -> (u64, String) {
        let current = self.line.lock().unwrap();
        (self.version.load(Ordering::SeqCst), current.clone())
    }
}

struct Wake(OwnedFd);

impl Wake {
    fn new() -> io::Result<Wake> {
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Wake(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn signal(&self) {
        let one = 1u64;
        unsafe { libc::write(self.0.as_raw_fd(), &one as *const u64 as *const libc::c_void, 8) };
    }

    fn clear(&self) {
        let mut count = 0u64;
        unsafe { libc::read(self.0.as_raw_fd(), &mut count as *mut u64 as *mut libc::c_void, 8) };
    }
}

struct Client {
    id: u64,
    stream: UnixStream,
    wake: Arc<Wake>,
}

type Clients = Arc<Mutex<VecDeque<Client>>>;

fn publish(latest: &Latest, clients: &Clients, line: String) {
    if latest.publish(line) {
        for client in clients.lock().unwrap().iter() {
            client.wake.signal();
        }
    }
}

fn publisher(device: Device, keys: KeyStore, latest: Arc<Latest>, clients: Clients) {
    let mut heat = Heat::default();
    let mut watch = wifi::Watch::start();
    let mut general: Option<(Instant, Value)> = None;
    let mut seen = push::current();
    loop {
        let now = Instant::now();
        if clients.lock().unwrap().is_empty() {
            general = None;
            latest.publish(String::new());
            seen = push::wait(seen, now + TICK);
            continue;
        }
        if general.as_ref().is_none_or(|(at, _)| now.duration_since(*at) >= TICK) {
            let overheating = heat.update(device.frequency_at_minimum(), now);
            general = Some((now, state(&device, &keys, overheating, &mut watch)));
        }
        let Some((built_at, general_state)) = &general else {
            continue;
        };
        let mut line = general_state.clone();
        line["display"] = display(device.backlight_on(), device.screensaver.sleep(), device.dark_room.get(), device.brightness_control.facts(&device.backlight()));
        line["voice"] = voice(&device);
        publish(&latest, &clients, line.to_string());
        let published_at = Instant::now();
        let current = push::wait(seen, *built_at + TICK);
        if current != seen {
            seen = current;
            thread::sleep((published_at + PUSH_GAP).saturating_duration_since(Instant::now()));
        }
    }
}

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
    let (events, received) = mpsc::channel();
    let (centre_device, centre_keys) = (device.clone(), keys.clone());
    let (published, watched) = (latest.clone(), clients.clone());
    let started = thread::Builder::new()
        .name("ui-settings".into())
        .spawn(move || control_centre::run(centre_device, centre_keys, received))
        .and_then(|_| thread::Builder::new().name("ui-state".into()).spawn(move || publisher(device, keys, published, watched)));
    if let Err(error) = started {
        crate::log_warning!("ui: cannot start a thread: {error}");
        return;
    }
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
        let Some(wake) = register(&clients, id, &stream) else {
            continue;
        };
        let _ = events.send(Event::Joined(id));
        let (latest, clients_for_thread, events) = (latest.clone(), clients.clone(), events.clone());
        let spawned = thread::Builder::new().name("ui-client".into()).spawn(move || {
            if let Err(error) = serve(&stream, &latest, &wake, |message| {
                let _ = events.send(Event::Message(id, message));
            }) {
                crate::log_notice!("ui: {error}");
            }
            unregister(&clients_for_thread, id);
            let _ = events.send(Event::Left(id));
        });
        if let Err(error) = spawned {
            crate::log_warning!("ui: cannot start a client thread: {error}");
            unregister(&clients, id);
        }
    }
}

fn register(clients: &Clients, id: u64, stream: &UnixStream) -> Option<Arc<Wake>> {
    let stream = stream.try_clone().ok()?;
    let wake = match Wake::new() {
        Ok(wake) => Arc::new(wake),
        Err(error) => {
            crate::log_warning!("ui: cannot make a wake: {error}");
            return None;
        }
    };
    let mut clients = clients.lock().unwrap();
    while clients.len() >= MAX_CLIENTS {
        if let Some(oldest) = clients.pop_front() {
            let _ = oldest.stream.shutdown(std::net::Shutdown::Both);
        }
    }
    clients.push_back(Client { id, stream, wake: wake.clone() });
    drop(clients);
    push::notify();
    Some(wake)
}

fn unregister(clients: &Clients, id: u64) {
    let mut clients = clients.lock().unwrap();
    if let Some(index) = clients.iter().position(|client| client.id == id) {
        if let Some(client) = clients.remove(index) {
            let _ = client.stream.shutdown(std::net::Shutdown::Both);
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

fn serve(stream: &UnixStream, latest: &Latest, wake: &Wake, mut received: impl FnMut(Value)) -> io::Result<()> {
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
        let mut polls = [
            libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLIN | libc::POLLRDHUP, revents: 0 },
            libc::pollfd { fd: wake.0.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        let ready = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, POLL_MS) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if polls[1].revents & libc::POLLIN != 0 {
            wake.clear();
        }
        let socket = polls[0].revents;
        if socket & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            return Ok(());
        }
        if socket & (libc::POLLIN | libc::POLLRDHUP) != 0 {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                return Ok(());
            }
            incoming.push(&buffer[..count], Instant::now())?.into_iter().for_each(&mut received);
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

fn display(on: bool, sleep: Sleep, dark_room: Option<bool>, facts: Facts) -> Value {
    json!({
        "on": on,
        "sleep": sleep.key(),
        "dark_room": dark_room,
        "brightness": facts.brightness,
        "auto": facts.auto,
        "auto_level": facts.auto_level,
        "adjustment": facts.adjustment.key(),
        "minimum": facts.minimum,
        "maximum": facts.maximum,
        "curve": facts.curve.key(),
    })
}

fn voice(device: &Device) -> Value {
    let voice = &device.voice;
    json!({
        "streaming": voice.streaming(),
        "mode": voice.mode().key(),
        "wake_word_mode": voice.wake_word_mode().map(Mode::key),
        "muted": voice.muted(),
        "status": voice.status(),
        "volume": voice.volume(),
        "media_muted": device.media.muted(),
    })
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

    const FACTS: Facts = Facts {
        brightness: 42,
        auto: true,
        auto_level: Some(35),
        adjustment: crate::brightness::Adjustment::Up,
        minimum: 10,
        maximum: 70,
        curve: crate::brightness::Curve::Perceptual,
    };

    #[test]
    fn sends_the_dark_room_as_true_false_or_null() {
        assert_eq!(display(true, Sleep::None, Some(true), FACTS)["dark_room"], json!(true));
        assert_eq!(display(true, Sleep::None, Some(false), FACTS)["dark_room"], json!(false));
        assert_eq!(display(false, Sleep::Off, None, FACTS)["dark_room"], Value::Null);
    }

    #[test]
    fn sends_the_brightness_facts_the_control_centre_needs() {
        assert_eq!(
            display(true, Sleep::None, None, FACTS).to_string(),
            r#"{"adjustment":"up","auto":true,"auto_level":35,"brightness":42,"curve":"perceptual","dark_room":null,"maximum":70,"minimum":10,"on":true,"sleep":"none"}"#
        );
        let before_a_reading = Facts { auto_level: None, adjustment: crate::brightness::Adjustment::None, curve: crate::brightness::Curve::Linear, ..FACTS };
        assert_eq!(
            display(true, Sleep::Clock, Some(false), before_a_reading).to_string(),
            r#"{"adjustment":"none","auto":true,"auto_level":null,"brightness":42,"curve":"linear","dark_room":false,"maximum":70,"minimum":10,"on":true,"sleep":"clock"}"#
        );
    }

    #[test]
    fn sends_every_sleep_state() {
        for sleep in [Sleep::None, Sleep::Clock, Sleep::Black, Sleep::Off] {
            assert_eq!(display(sleep != Sleep::Black && sleep != Sleep::Off, sleep, None, FACTS)["sleep"], json!(sleep.key()));
        }
    }

    #[test]
    fn a_client_gets_each_new_state_at_once_and_its_thread_ends_when_it_leaves() {
        let (server, client) = UnixStream::pair().unwrap();
        let latest = Arc::new(Latest::default());
        let wake = Arc::new(Wake::new().unwrap());
        let clients: Clients = Arc::default();
        clients.lock().unwrap().push_back(Client { id: 1, stream: server.try_clone().unwrap(), wake: wake.clone() });
        latest.publish("{\"type\":\"state\"}".into());
        let (sent, received) = mpsc::channel();
        let worker = {
            let latest = latest.clone();
            thread::spawn(move || serve(&server, &latest, &wake, |message| sent.send(message).unwrap()))
        };
        let mut reader = std::io::BufReader::new(&client);
        let mut line = String::new();
        std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
        assert_eq!(line, "{\"type\":\"state\"}\n");
        let start = Instant::now();
        publish(&latest, &clients, "{\"type\":\"state\",\"n\":2}".into());
        line.clear();
        std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
        assert_eq!(line, "{\"type\":\"state\",\"n\":2}\n");
        assert!(start.elapsed() < Duration::from_millis(500));
        (&client).write_all(b"{\"type\":\"screen\",\"name\":\"control-centre\"}\n").unwrap();
        assert_eq!(received.recv_timeout(Duration::from_secs(3)).unwrap()["name"], "control-centre");
        drop(reader);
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
