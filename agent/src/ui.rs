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
use crate::screensaver::{ClockStyle, Sleep};
use crate::storage;
use crate::voice::commands::{Command, Input};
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
const MAX_QUEUED: usize = 64;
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

struct Queued {
    line: String,
    level: bool,
}

#[derive(Default)]
struct Queue(Mutex<VecDeque<Queued>>);

impl Queue {
    fn push(&self, line: String, level: bool) {
        let mut queued = self.0.lock().unwrap();
        if queued.len() >= MAX_QUEUED {
            match queued.iter().position(|queued| queued.level) {
                Some(oldest) => {
                    queued.remove(oldest);
                }
                None if level => return,
                None => {
                    queued.pop_front();
                }
            }
        }
        queued.push_back(Queued { line, level });
    }

    fn take(&self) -> Vec<String> {
        self.0.lock().unwrap().drain(..).map(|queued| queued.line).collect()
    }
}

struct Mailbox {
    wake: Wake,
    queue: Queue,
}

impl Mailbox {
    fn new() -> io::Result<Mailbox> {
        Ok(Mailbox { wake: Wake::new()?, queue: Queue::default() })
    }
}

struct Client {
    id: u64,
    ui: bool,
    stream: UnixStream,
    mailbox: Arc<Mailbox>,
}

type Clients = Arc<Mutex<VecDeque<Client>>>;

#[derive(Default)]
struct Hub {
    state: Latest,
    voice: Latest,
    clients: Clients,
}

#[derive(Clone, Default)]
pub struct Link(Arc<Hub>);

impl Link {
    fn publish_state(&self, line: String) {
        if self.0.state.publish(line) {
            self.signal_all();
        }
    }

    pub fn publish_voice(&self, line: String) {
        if self.0.voice.publish(line) {
            self.signal_all();
        }
    }

    pub fn push_event(&self, line: String, level: bool) {
        for client in self.0.clients.lock().unwrap().iter() {
            client.mailbox.queue.push(line.clone(), level);
            client.mailbox.wake.signal();
        }
    }

    fn signal_all(&self) {
        for client in self.0.clients.lock().unwrap().iter() {
            client.mailbox.wake.signal();
        }
    }
}

fn publisher(device: Device, keys: KeyStore, link: Link) {
    let mut heat = Heat::default();
    let mut watch = wifi::Watch::start();
    let mut general: Option<(Instant, Value)> = None;
    let mut seen = push::current();
    loop {
        let now = Instant::now();
        if link.0.clients.lock().unwrap().is_empty() {
            general = None;
            link.0.state.publish(String::new());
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
        line["display"] = display(device.backlight_on(), device.screensaver.sleep(), device.screensaver.settings().style, device.dark_room.get(), device.brightness_control.facts(&device.backlight()));
        line["voice"] = voice(&device);
        link.publish_state(line.to_string());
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
    let link = Link::default();
    device.voice.attach(link.clone());
    let voice = device.voice.clone();
    let (events, received) = mpsc::channel();
    let (centre_device, centre_keys) = (device.clone(), keys.clone());
    let published = link.clone();
    let started = thread::Builder::new()
        .name("ui-settings".into())
        .spawn(move || control_centre::run(centre_device, centre_keys, received))
        .and_then(|_| thread::Builder::new().name("ui-state".into()).spawn(move || publisher(device, keys, published)));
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
        let ui_uid = ui_user().map(|(uid, _)| uid);
        let uid = match peer_uid(&stream) {
            Ok(uid) if allowed(uid, ui_uid) => uid,
            Ok(uid) => {
                crate::log_notice!("ui: refused uid {uid}");
                continue;
            }
            Err(error) => {
                crate::log_notice!("ui: peer credentials: {error}");
                continue;
            }
        };
        let ui = is_ui(uid, ui_uid);
        next_id += 1;
        let id = next_id;
        let Some(mailbox) = register(&link.0.clients, id, ui, &stream) else {
            continue;
        };
        let (link_for_thread, events, voice) = (link.clone(), events.clone(), voice.clone());
        let spawned = thread::Builder::new().name("ui-client".into()).spawn(move || {
            let served = serve(&stream, &link_for_thread, &mailbox, |message| {
                if is_voice_message(&message) {
                    if let Some(input) = voice_input(&message, id, ui) {
                        voice.command(input);
                    }
                } else {
                    if let Some(input) = ui.then(|| Command::screen(&message)).flatten().map(|command| Input::Command(id, command)) {
                        voice.command(input);
                    }
                    let _ = events.send(Event::Message(id, message));
                }
            });
            if let Err(error) = served {
                crate::log_notice!("ui: {error}");
            }
            unregister(&link_for_thread.0.clients, id);
            if ui {
                voice.command(Input::Closed(id));
            }
            let _ = events.send(Event::Left(id));
        });
        if let Err(error) = spawned {
            crate::log_warning!("ui: cannot start a client thread: {error}");
            unregister(&link.0.clients, id);
        }
    }
}

fn is_ui(uid: u32, ui_uid: Option<u32>) -> bool {
    Some(uid) == ui_uid
}

fn is_voice_message(message: &Value) -> bool {
    message.get("type").and_then(Value::as_str).is_some_and(|kind| kind.starts_with("voice_"))
}

fn voice_input(message: &Value, connection: u64, ui: bool) -> Option<Input> {
    ui.then(|| Command::parse(message)).flatten().map(|command| Input::Command(connection, command))
}

fn eviction(mut ui_clients: impl Iterator<Item = bool>, newcomer_ui: bool) -> Option<usize> {
    ui_clients.position(|ui| !ui).or(newcomer_ui.then_some(0))
}

fn register(clients: &Clients, id: u64, ui: bool, stream: &UnixStream) -> Option<Arc<Mailbox>> {
    let stream = stream.try_clone().ok()?;
    let mailbox = match Mailbox::new() {
        Ok(mailbox) => Arc::new(mailbox),
        Err(error) => {
            crate::log_warning!("ui: cannot make a mailbox: {error}");
            return None;
        }
    };
    let mut clients = clients.lock().unwrap();
    while clients.len() >= MAX_CLIENTS {
        let index = eviction(clients.iter().map(|client| client.ui), ui)?;
        if let Some(dropped) = clients.remove(index) {
            let _ = dropped.stream.shutdown(std::net::Shutdown::Both);
        }
    }
    clients.push_back(Client { id, ui, stream, mailbox: mailbox.clone() });
    drop(clients);
    push::notify();
    Some(mailbox)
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

fn serve(stream: &UnixStream, link: &Link, mailbox: &Mailbox, mut received: impl FnMut(Value)) -> io::Result<()> {
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let mut writer = stream;
    let mut reader = stream;
    let mut incoming = Incoming::default();
    let mut sent_state = None;
    let mut sent_voice = None;
    let mut buffer = [0u8; 8192];
    loop {
        let mut lines = String::new();
        let (version, line) = link.0.state.get();
        if sent_state != Some(version) && !line.is_empty() {
            lines.push_str(&line);
            lines.push('\n');
            sent_state = Some(version);
        }
        let events = if sent_state.is_some() { mailbox.queue.take() } else { Vec::new() };
        let (version, line) = link.0.voice.get();
        if sent_state.is_some() && sent_voice != Some(version) && !line.is_empty() {
            lines.push_str(&line);
            lines.push('\n');
            sent_voice = Some(version);
        }
        for line in events {
            lines.push_str(&line);
            lines.push('\n');
        }
        if !lines.is_empty() {
            writer.write_all(lines.as_bytes())?;
        }
        let mut polls = [
            libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLIN | libc::POLLRDHUP, revents: 0 },
            libc::pollfd { fd: mailbox.wake.0.as_raw_fd(), events: libc::POLLIN, revents: 0 },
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
            mailbox.wake.clear();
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

fn display(on: bool, sleep: Sleep, clock_style: ClockStyle, dark_room: Option<bool>, facts: Facts) -> Value {
    json!({
        "on": on,
        "sleep": sleep.key(),
        "clock_style": clock_style.key(),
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
    let pairing = keys.pairing();
    json!({
        "type": "state",
        "panel": {
            "name": device.name,
            "node": device.node_name(),
            "version": crate::os_release::version_or_unknown(),
            "language": device.language.code(),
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
            "api_key": pairing == esphome::Pairing::Paired,
            "pairing": pairing.name(),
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
    use crate::voice::Voice;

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
        assert_eq!(display(true, Sleep::None, ClockStyle::Digits, Some(true), FACTS)["dark_room"], json!(true));
        assert_eq!(display(true, Sleep::None, ClockStyle::Digits, Some(false), FACTS)["dark_room"], json!(false));
        assert_eq!(display(false, Sleep::Off, ClockStyle::Digits, None, FACTS)["dark_room"], Value::Null);
    }

    #[test]
    fn sends_the_brightness_facts_the_control_centre_needs() {
        assert_eq!(
            display(true, Sleep::None, ClockStyle::Digits, None, FACTS).to_string(),
            r#"{"adjustment":"up","auto":true,"auto_level":35,"brightness":42,"clock_style":"digits","curve":"perceptual","dark_room":null,"maximum":70,"minimum":10,"on":true,"sleep":"none"}"#
        );
        let before_a_reading = Facts { auto_level: None, adjustment: crate::brightness::Adjustment::None, curve: crate::brightness::Curve::Linear, ..FACTS };
        assert_eq!(
            display(true, Sleep::Clock, ClockStyle::Analog, Some(false), before_a_reading).to_string(),
            r#"{"adjustment":"none","auto":true,"auto_level":null,"brightness":42,"clock_style":"analog","curve":"linear","dark_room":false,"maximum":70,"minimum":10,"on":true,"sleep":"clock"}"#
        );
    }

    #[test]
    fn sends_every_sleep_state() {
        for sleep in [Sleep::None, Sleep::Clock, Sleep::Black, Sleep::Off] {
            assert_eq!(display(sleep != Sleep::Black && sleep != Sleep::Off, sleep, ClockStyle::Digits, None, FACTS)["sleep"], json!(sleep.key()));
        }
    }

    struct Connected {
        client: UnixStream,
        reader: std::io::BufReader<UnixStream>,
        messages: mpsc::Receiver<Value>,
        worker: thread::JoinHandle<io::Result<()>>,
    }

    fn connect(link: &Link, id: u64, ui: bool) -> Connected {
        let (server, client) = UnixStream::pair().unwrap();
        let mailbox = register(&link.0.clients, id, ui, &server).unwrap();
        let (sent, messages) = mpsc::channel();
        let worker = {
            let link = link.clone();
            thread::spawn(move || serve(&server, &link, &mailbox, |message| sent.send(message).unwrap()))
        };
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let reader = std::io::BufReader::new(client.try_clone().unwrap());
        Connected { client, reader, messages, worker }
    }

    impl Connected {
        fn line(&mut self) -> String {
            let mut line = String::new();
            std::io::BufRead::read_line(&mut self.reader, &mut line).unwrap();
            line
        }
    }

    #[test]
    fn a_client_gets_each_new_state_at_once_and_its_thread_ends_when_it_leaves() {
        let link = Link::default();
        link.0.state.publish("{\"type\":\"state\"}".into());
        let mut connected = connect(&link, 1, false);
        assert_eq!(connected.line(), "{\"type\":\"state\"}\n");
        let start = Instant::now();
        link.publish_state("{\"type\":\"state\",\"n\":2}".into());
        assert_eq!(connected.line(), "{\"type\":\"state\",\"n\":2}\n");
        assert!(start.elapsed() < Duration::from_millis(500));
        (&connected.client).write_all(b"{\"type\":\"screen\",\"name\":\"control-centre\"}\n").unwrap();
        assert_eq!(connected.messages.recv_timeout(Duration::from_secs(3)).unwrap()["name"], "control-centre");
        let Connected { reader, client, worker, .. } = connected;
        drop(reader);
        drop(client);
        let start = Instant::now();
        while !worker.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_new_client_gets_the_state_and_then_the_voice_line_and_later_changes_of_either() {
        let link = Link::default();
        link.0.state.publish("{\"type\":\"state\"}".into());
        link.publish_voice("{\"type\":\"voice\",\"phase\":\"idle\"}".into());
        let mut connected = connect(&link, 1, false);
        assert_eq!(connected.line(), "{\"type\":\"state\"}\n");
        assert_eq!(connected.line(), "{\"type\":\"voice\",\"phase\":\"idle\"}\n");
        link.publish_voice("{\"type\":\"voice\",\"phase\":\"waking\"}".into());
        assert_eq!(connected.line(), "{\"type\":\"voice\",\"phase\":\"waking\"}\n");
        link.publish_state("{\"type\":\"state\",\"n\":2}".into());
        assert_eq!(connected.line(), "{\"type\":\"state\",\"n\":2}\n");
    }

    #[test]
    fn the_voice_line_never_comes_before_the_first_state_line() {
        let link = Link::default();
        link.publish_voice("{\"type\":\"voice\"}".into());
        let mut connected = connect(&link, 1, false);
        thread::sleep(Duration::from_millis(50));
        link.publish_state("{\"type\":\"state\"}".into());
        assert_eq!(connected.line(), "{\"type\":\"state\"}\n");
        assert_eq!(connected.line(), "{\"type\":\"voice\"}\n");
    }

    fn signalled(mailbox: &Mailbox) -> bool {
        let mut ready = libc::pollfd { fd: mailbox.wake.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let signalled = unsafe { libc::poll(&mut ready, 1, 0) } == 1;
        mailbox.wake.clear();
        signalled
    }

    #[test]
    fn the_voice_line_is_deduplicated_and_signals_every_client_at_once() {
        let link = Link::default();
        let (first, _first_peer) = UnixStream::pair().unwrap();
        let (second, _second_peer) = UnixStream::pair().unwrap();
        let mailboxes = [register(&link.0.clients, 1, false, &first).unwrap(), register(&link.0.clients, 2, true, &second).unwrap()];
        assert!(mailboxes.iter().all(|mailbox| !signalled(mailbox)));
        link.publish_voice("a".into());
        assert!(mailboxes.iter().all(|mailbox| signalled(mailbox)));
        link.publish_voice("a".into());
        assert!(mailboxes.iter().all(|mailbox| !signalled(mailbox)));
        link.publish_voice("b".into());
        assert!(mailboxes.iter().all(|mailbox| signalled(mailbox)));
        link.publish_state("state".into());
        assert!(mailboxes.iter().all(|mailbox| signalled(mailbox)));
        link.push_event("event".into(), false);
        assert!(mailboxes.iter().all(|mailbox| signalled(mailbox)));
    }

    #[test]
    fn the_voice_line_reaches_the_socket_within_ten_milliseconds_of_the_first_answer_block_being_written() {
        use crate::voice::audio::FirstWritten;
        use crate::voice::facts::Phase;
        let link = Link::default();
        let voice = Voice::unmuted();
        voice.attach(link.clone());
        link.publish_state("{\"type\":\"state\"}".into());
        let mut connected = connect(&link, 1, true);
        assert_eq!(connected.line(), "{\"type\":\"state\"}\n");
        assert!(connected.line().contains("\"phase\":\"idle\""));
        let (turns, worker_turns) = mpsc::channel::<Phase>();
        let worker_voice = voice.clone();
        let worker = thread::spawn(move || {
            for phase in worker_turns {
                worker_voice.update_facts(|facts| facts.phase = phase);
            }
        });
        let mut delays = Vec::new();
        for round in 0..100 {
            let phase = if round % 2 == 0 { Phase::Speaking } else { Phase::Idle };
            let turns = turns.clone();
            let first = FirstWritten::new(move || turns.send(phase).unwrap());
            let start = Instant::now();
            first.set(start);
            let line = connected.line();
            delays.push(start.elapsed());
            assert!(line.contains(&format!("\"phase\":\"{}\"", phase.key())), "{line}");
        }
        drop(turns);
        worker.join().unwrap();
        delays.sort();
        eprintln!("first answer block written to the socket: median {:?}, 95th percentile {:?}, slowest {:?}", delays[49], delays[94], delays[99]);
        assert!(delays[94] <= Duration::from_millis(10), "{:?}", delays[94]);
        assert!(delays[99] <= Duration::from_millis(50), "{:?}", delays[99]);
    }

    #[test]
    fn a_burst_of_audio_trouble_reaches_the_socket_as_a_few_voice_lines_ending_with_the_full_count() {
        let link = Link::default();
        let voice = Voice::unmuted();
        voice.attach(link.clone());
        link.publish_state("{\"type\":\"state\"}".into());
        let mut connected = connect(&link, 1, true);
        assert_eq!(connected.line(), "{\"type\":\"state\"}\n");
        assert!(connected.line().contains("\"audio_trouble\":0"));
        let notify = voice.trouble();
        for _ in 0..200 {
            notify();
        }
        let mut lines = 0;
        loop {
            let line = connected.line();
            lines += 1;
            if line.contains("\"audio_trouble\":200") {
                break;
            }
            assert!(lines < 10, "{line}");
        }
        assert!(lines <= 3, "{lines}");
        assert_eq!(voice.facts().audio_trouble, 200);
    }

    #[test]
    fn events_wait_for_the_first_state_line_and_come_after_the_voice_line_that_has_their_outcome() {
        let link = Link::default();
        let voice = Voice::unmuted();
        voice.attach(link.clone());
        let mut connected = connect(&link, 1, true);
        voice.report_outcome(crate::voice::facts::Outcome::ended(9, crate::voice::facts::Finish::Ok));
        thread::sleep(Duration::from_millis(50));
        link.publish_state("{\"type\":\"state\"}".into());
        assert_eq!(connected.line(), "{\"type\":\"state\"}\n");
        assert!(connected.line().contains("\"result\":\"ok\""));
        assert!(connected.line().contains("voice_outcome"));
    }

    #[test]
    fn events_follow_the_latest_lines_in_order_and_only_reach_clients_connected_when_pushed() {
        let link = Link::default();
        link.push_event("{\"type\":\"voice_outcome\",\"n\":0}".into(), false);
        let mut connected = connect(&link, 1, true);
        link.push_event("{\"type\":\"voice_outcome\",\"n\":1}".into(), false);
        link.push_event("{\"type\":\"voice_refused\",\"n\":2}".into(), false);
        link.publish_state("{\"type\":\"state\"}".into());
        assert_eq!(connected.line(), "{\"type\":\"state\"}\n");
        assert_eq!(connected.line(), "{\"type\":\"voice_outcome\",\"n\":1}\n");
        assert_eq!(connected.line(), "{\"type\":\"voice_refused\",\"n\":2}\n");
    }

    #[test]
    fn a_full_queue_drops_its_oldest_level_and_never_an_outcome() {
        let queue = Queue::default();
        queue.push("outcome-0".into(), false);
        for index in 0..MAX_QUEUED - 1 {
            queue.push(format!("level-{index}"), true);
        }
        queue.push("outcome-1".into(), false);
        queue.push("level-new".into(), true);
        let taken = queue.take();
        assert_eq!(taken.len(), MAX_QUEUED);
        assert_eq!(taken[0], "outcome-0");
        assert!(!taken.contains(&"level-0".to_string()) && !taken.contains(&"level-1".to_string()));
        assert!(taken.contains(&"level-2".to_string()));
        assert_eq!(taken[MAX_QUEUED - 2], "outcome-1");
        assert_eq!(taken[MAX_QUEUED - 1], "level-new");
        assert!(queue.take().is_empty());
    }

    #[test]
    fn a_queue_without_levels_stays_bounded_and_drops_the_new_level_or_the_oldest_event() {
        let queue = Queue::default();
        for index in 0..MAX_QUEUED {
            queue.push(format!("outcome-{index}"), false);
        }
        queue.push("level".into(), true);
        assert_eq!(queue.take().len(), MAX_QUEUED);
        for index in 0..MAX_QUEUED + 1 {
            queue.push(format!("outcome-{index}"), false);
        }
        let taken = queue.take();
        assert_eq!((taken.len(), taken[0].as_str(), taken[MAX_QUEUED - 1].as_str()), (MAX_QUEUED, "outcome-1", "outcome-64"));
    }

    #[test]
    fn only_the_ui_user_may_send_voice_commands() {
        let levels = json!({"type": "voice_levels", "on": true});
        assert!(is_ui(1104, Some(1104)));
        assert!(!is_ui(0, Some(1104)));
        assert!(!is_ui(1104, None));
        assert!(!is_ui(0, None));
        assert_eq!(voice_input(&levels, 7, is_ui(1104, Some(1104))), Some(Input::Command(7, Command::Levels(true))));
        assert_eq!(voice_input(&levels, 7, is_ui(0, Some(1104))), None);
        assert_eq!(voice_input(&json!({"type": "voice_levels"}), 7, true), None);
        assert!(is_voice_message(&levels));
        assert!(!is_voice_message(&json!({"type": "screen"})));
        assert!(!is_voice_message(&json!({"type": 4})));
    }

    #[test]
    fn a_fifth_client_replaces_the_oldest_that_is_not_the_ui_and_never_a_ui_for_a_plain_one() {
        assert_eq!(eviction([false, false, false, false].into_iter(), false), Some(0));
        assert_eq!(eviction([true, false, false, false].into_iter(), true), Some(1));
        assert_eq!(eviction([true, true, false, true].into_iter(), false), Some(2));
        assert_eq!(eviction([true, true, true, true].into_iter(), true), Some(0));
        assert_eq!(eviction([true, true, true, true].into_iter(), false), None);
        let link = Link::default();
        let connections: Vec<Connected> = [(1, true), (2, false), (3, false), (4, true)].into_iter().map(|(id, ui)| connect(&link, id, ui)).collect();
        let (server, _client) = UnixStream::pair().unwrap();
        register(&link.0.clients, 5, false, &server).unwrap();
        let ids: Vec<u64> = link.0.clients.lock().unwrap().iter().map(|client| client.id).collect();
        assert_eq!(ids, [1, 3, 4, 5]);
        drop(connections);
        let full = Link::default();
        let kept: Vec<Connected> = (1..=4).map(|id| connect(&full, id, true)).collect();
        assert!(register(&full.0.clients, 5, false, &server).is_none());
        assert_eq!(full.0.clients.lock().unwrap().len(), 4);
        drop(kept);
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
