use std::io;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use super::flasher::{guard_line, GUARD_PREFIX};
use super::link::{find, wait_for, Link};
use super::{Mode, Radio};

const PROMPT_TIMEOUT: Duration = Duration::from_secs(2);
const VERSION_TIMEOUT: Duration = Duration::from_secs(2);
const REBOOT_TIMEOUT: Duration = Duration::from_secs(5);
const VERSION_START: &[u8] = b"stack ver. [";
const POLL: Duration = Duration::from_millis(100);
const INFO_INTERVAL: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(60) };
const INFO_WINDOW: Duration = if cfg!(test) { Duration::from_millis(400) } else { Duration::from_secs(2) };
const JOIN_TIMEOUT: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_secs(180) };
const LEAVE_ANSWER: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(3) };
const LEAVE_TIMEOUT: Duration = if cfg!(test) { Duration::from_secs(1) } else { Duration::from_secs(15) };
const LEAVE_POLL: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(1) };
const PENDING_LIMIT: usize = 4096;
const STEERING_RESULT: &str = "Network Steering Completed: ";
static LAST_GUARD: Mutex<String> = Mutex::new(String::new());

fn version_in(text: &[u8]) -> Option<String> {
    let start = find(text, VERSION_START)? + VERSION_START.len();
    let length = find(&text[start..], b"]\r\n")?;
    Some(String::from_utf8_lossy(&text[start..start + length]).into_owned())
}

fn prompt(link: &mut dyn Link) -> io::Result<bool> {
    link.discard_input();
    thread::sleep(Duration::from_millis(500));
    link.send(b"\r\n")?;
    let mut received = Vec::new();
    let answered = wait_for(link, &mut received, PROMPT_TIMEOUT, |text| text.contains(&b'>'))?;
    note_guard_in(&String::from_utf8_lossy(&received));
    Ok(answered)
}

pub fn probe(link: &mut dyn Link) -> io::Result<Option<String>> {
    if !prompt(link)? {
        return Ok(None);
    }
    link.send(b"version\r\n")?;
    let mut received = Vec::new();
    wait_for(link, &mut received, VERSION_TIMEOUT, |text| version_in(text).is_some())?;
    note_guard_in(&String::from_utf8_lossy(&received));
    Ok(version_in(&received))
}

pub fn enter_bootloader(link: &mut dyn Link) -> io::Result<bool> {
    if !prompt(link)? {
        return Ok(false);
    }
    link.send(b"bootloader reboot\r\n")?;
    let mut received = Vec::new();
    wait_for(link, &mut received, REBOOT_TIMEOUT, |text| find(text, b"Gecko Bootloader").is_some())
}

pub fn guard_in(text: &str) -> Option<String> {
    let start = text.find(GUARD_PREFIX)?;
    guard_line(&text.as_bytes()[start..])
}

pub fn note_guard(line: &str) -> bool {
    note_guard_after(&LAST_GUARD, line)
}

fn note_guard_after(last: &Mutex<String>, line: &str) -> bool {
    let mut last = last.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if *last == line {
        return false;
    }
    *last = line.to_string();
    crate::log_info!("radio: the router firmware printed: {line}");
    true
}

fn note_guard_in(text: &str) {
    if let Some(line) = guard_in(text) {
        note_guard(&line);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    Join,
    Leave(Option<Mode>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    NoNetwork,
    Joining,
    Joined,
    NoParent,
    Leaving,
}

impl Status {
    fn from_code(code: u8) -> Option<Status> {
        match code {
            0x00 => Some(Status::NoNetwork),
            0x01 => Some(Status::Joining),
            0x02 | 0x04 | 0x05 => Some(Status::Joined),
            0x03 => Some(Status::NoParent),
            0x06 => Some(Status::Leaving),
            _ => None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub enum Activity {
    #[default]
    Idle,
    Joining,
    Leaving,
    Failed(String),
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Network {
    channel: Option<u8>,
    pan: Option<u16>,
    node: Option<u16>,
    node_type: Option<u8>,
    status: Option<Status>,
    pub activity: Activity,
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Channel(u8),
    Pan(u16),
    Node(u16),
    NodeType(u8),
    State(u8),
    Steering(Result<(), String>),
    Left(u8),
}

impl Network {
    fn apply(&mut self, event: &Event) {
        match event {
            Event::Channel(channel) => self.channel = Some(*channel),
            Event::Pan(pan) => self.pan = Some(*pan),
            Event::Node(node) => self.node = Some(*node),
            Event::NodeType(node_type) => self.node_type = Some(*node_type),
            Event::State(code) => {
                self.status = Status::from_code(*code);
                match self.status {
                    Some(Status::NoNetwork) => {
                        self.channel = None;
                        self.pan = None;
                        self.node = None;
                    }
                    Some(Status::Joined | Status::NoParent) if matches!(self.activity, Activity::Failed(_)) => self.activity = Activity::Idle,
                    _ => {}
                }
            }
            Event::Steering(_) | Event::Left(_) => {}
        }
    }

    pub fn joined(&self) -> bool {
        matches!(self.status, Some(Status::Joined | Status::NoParent))
    }

    pub fn known(&self) -> bool {
        self.status.is_some()
    }

    pub fn busy(&self) -> bool {
        matches!(self.activity, Activity::Joining | Activity::Leaving)
    }

    pub fn text(&self) -> String {
        match &self.activity {
            Activity::Joining => return "Joining…".into(),
            Activity::Leaving => return "Leaving…".into(),
            Activity::Failed(reason) if !self.joined() => return format!("Join failed: {reason}"),
            _ => {}
        }
        match self.status {
            None => String::new(),
            Some(Status::NoNetwork) => "Not joined".into(),
            Some(Status::Joining) => "Joining…".into(),
            Some(Status::Leaving) => "Leaving…".into(),
            Some(status) => {
                let channel = self.channel.map_or("?".to_string(), |channel| channel.to_string());
                let pan = self.pan.map_or("?".to_string(), |pan| format!("0x{pan:04X}"));
                let node = self.node.map_or("?".to_string(), |node| format!("0x{node:04X}"));
                let orphan = if status == Status::NoParent { ", no parent" } else { "" };
                format!("Joined: channel {channel}, PAN {pan}, node {node}{orphan}")
            }
        }
    }
}

fn between<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let rest = &line[line.find(marker)? + marker.len()..];
    Some(&rest[..rest.find(']')?])
}

fn hex(text: &str) -> Option<u32> {
    u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
}

fn steering_status(rest: &str) -> Result<(), String> {
    if rest.trim_start().starts_with("Join Success") {
        return Ok(());
    }
    let code = rest.split("(0x").nth(1).and_then(|tail| tail.split(')').next()).map(|code| format!("0x{}", code.trim()));
    Err(code.unwrap_or_else(|| {
        let text = rest.trim();
        if text.is_empty() {
            "unknown".into()
        } else {
            text.chars().take(40).collect()
        }
    }))
}

fn events(line: &str) -> Vec<Event> {
    let mut found = Vec::new();
    if let Some(channel) = between(line, "chan [").and_then(|text| text.trim().parse().ok()) {
        found.push(Event::Channel(channel));
    }
    if let Some(pan) = between(line, "panID [").and_then(hex).and_then(|value| u16::try_from(value).ok()) {
        found.push(Event::Pan(pan));
    }
    if let Some(node) = between(line, "nodeID [").and_then(hex).and_then(|value| u16::try_from(value).ok()) {
        found.push(Event::Node(node));
    }
    if let Some(node_type) = between(line, "nodeType [").and_then(hex).and_then(|value| u8::try_from(value).ok()) {
        found.push(Event::NodeType(node_type));
    }
    if let Some(code) = between(line, "network state [").and_then(hex).and_then(|value| u8::try_from(value).ok()) {
        found.push(Event::State(code));
    }
    if let Some(start) = line.find(STEERING_RESULT) {
        found.push(Event::Steering(steering_status(&line[start + STEERING_RESULT.len()..])));
    }
    if let Some(start) = line.find("leave 0x") {
        let digits: String = line[start + "leave 0x".len()..].chars().take_while(char::is_ascii_hexdigit).collect();
        if let Some(code) = hex(&digits).and_then(|value| u8::try_from(value).ok()) {
            found.push(Event::Left(code));
        }
    }
    found
}

#[derive(Default)]
struct Seen {
    state: Option<u8>,
    steering: Option<Result<(), String>>,
    left: Option<u8>,
}

fn absorb(network: &mut Network, line: &str) -> Seen {
    note_guard_in(line);
    let mut seen = Seen::default();
    for event in events(line) {
        network.apply(&event);
        match event {
            Event::State(code) => seen.state = Some(code),
            Event::Steering(result) => seen.steering = Some(result),
            Event::Left(code) => seen.left = Some(code),
            _ => {}
        }
    }
    seen
}

#[derive(Default)]
struct Cli {
    pending: Vec<u8>,
}

impl Cli {
    fn read(&mut self, link: &mut dyn Link, timeout: Duration) -> io::Result<Vec<String>> {
        let mut buffer = [0u8; 256];
        let count = link.receive(&mut buffer, timeout)?;
        self.pending.extend_from_slice(&buffer[..count]);
        let mut lines = Vec::new();
        while let Some(end) = self.pending.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            lines.push(String::from_utf8_lossy(&line).trim().to_string());
        }
        if self.pending.len() > PENDING_LIMIT {
            self.pending.clear();
        }
        Ok(lines)
    }
}

fn query(cli: &mut Cli, link: &mut dyn Link, network: &mut Network) -> io::Result<Option<u8>> {
    link.send(b"info\r\n")?;
    let deadline = Instant::now() + INFO_WINDOW;
    let mut state = None;
    while state.is_none() && Instant::now() < deadline {
        for line in cli.read(link, POLL)? {
            state = absorb(network, &line).state.or(state);
        }
    }
    Ok(state)
}

pub fn leave(link: &mut dyn Link) -> Result<(), String> {
    let uart = |error: io::Error| format!("radio UART: {error}");
    let mut cli = Cli::default();
    let mut scratch = Network::default();
    link.discard_input();
    match query(&mut cli, link, &mut scratch).map_err(uart)? {
        Some(0x00) => return Ok(()),
        None => return Err("the router CLI does not answer".into()),
        Some(_) => {}
    }
    link.send(b"network leave\r\n").map_err(uart)?;
    let started = Instant::now();
    let mut left = None;
    while left.is_none() && started.elapsed() < LEAVE_ANSWER {
        for line in cli.read(link, POLL).map_err(uart)? {
            left = absorb(&mut scratch, &line).left.or(left);
        }
    }
    if let Some(code) = left.filter(|code| *code != 0) {
        return Err(format!("the router refused to leave (0x{code:02X})"));
    }
    while started.elapsed() < LEAVE_TIMEOUT {
        if query(&mut cli, link, &mut scratch).map_err(uart)? == Some(0x00) {
            return Ok(());
        }
        thread::sleep(LEAVE_POLL);
    }
    Err(format!("the router is still on its network after {} s", LEAVE_TIMEOUT.as_secs()))
}

fn join(radio: &Radio, link: &mut dyn Link, cli: &mut Cli, network: &mut Network) -> io::Result<()> {
    network.activity = Activity::Joining;
    radio.set_router_network(network);
    link.send(b"plugin network-steering start 0\r\n")?;
    let deadline = Instant::now() + JOIN_TIMEOUT;
    let mut outcome = None;
    while outcome.is_none() && Instant::now() < deadline && radio.keep_router() && !radio.leave_requested() {
        for line in cli.read(link, POLL)? {
            outcome = absorb(network, &line).steering.or(outcome);
        }
        radio.set_router_network(network);
    }
    if !radio.keep_router() {
        return Ok(());
    }
    network.activity = match &outcome {
        Some(Ok(())) => Activity::Idle,
        Some(Err(reason)) => Activity::Failed(reason.clone()),
        None if radio.leave_requested() => Activity::Idle,
        None => Activity::Failed("timeout".into()),
    };
    match &outcome {
        Some(Ok(())) => crate::log_notice!("radio: the router joined a Zigbee network"),
        Some(Err(reason)) => crate::log_notice!("radio: the router did not join a Zigbee network ({reason})"),
        None => crate::log_notice!("radio: the router did not join a Zigbee network (no answer from network steering)"),
    }
    radio.set_router_network(network);
    query(cli, link, network)?;
    radio.set_router_network(network);
    Ok(())
}

fn leave_request(radio: &Radio, link: &mut dyn Link, cli: &mut Cli, network: &mut Network, then: Option<Mode>) -> io::Result<()> {
    network.activity = Activity::Leaving;
    radio.set_router_network(network);
    let result = leave(link);
    *cli = Cli::default();
    network.activity = Activity::Idle;
    radio.finish_leave(&result, then);
    query(cli, link, network)?;
    radio.set_router_network(network);
    Ok(())
}

pub fn serve(radio: &Radio, link: &mut dyn Link) -> io::Result<()> {
    let mut cli = Cli::default();
    let mut network = Network::default();
    link.discard_input();
    query(&mut cli, link, &mut network)?;
    radio.set_router_network(&network);
    let mut next_info = Instant::now() + INFO_INTERVAL;
    while radio.keep_router() {
        if let Some(request) = radio.take_router_request() {
            match request {
                Request::Join => join(radio, link, &mut cli, &mut network)?,
                Request::Leave(then) => leave_request(radio, link, &mut cli, &mut network, then)?,
            }
            next_info = Instant::now() + INFO_INTERVAL;
            continue;
        }
        if Instant::now() >= next_info {
            query(&mut cli, link, &mut network)?;
            radio.set_router_network(&network);
            next_info = Instant::now() + INFO_INTERVAL;
            continue;
        }
        for line in cli.read(link, POLL)? {
            if absorb(&mut network, &line).steering.is_some() {
                next_info = Instant::now();
            }
        }
        radio.set_router_network(&network);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_read_from_the_cli_answer() {
        assert_eq!(version_in(b"version\r\nstack ver. [9.1.1.2 GA]\r\nzigbee_router>"), Some("9.1.1.2 GA".into()));
        assert_eq!(version_in(b"stack ver. [9.1"), None);
    }

    fn network_after(lines: &[&str]) -> Network {
        let mut network = Network::default();
        for line in lines {
            absorb(&mut network, line);
        }
        network
    }

    const EUI64: &str = "000B57FFFE123456";

    #[test]
    fn info_lines_give_channel_pan_node_type_and_state_but_never_the_eui64() {
        let line = format!("node [{EUI64}] chan [25] pwr [3]");
        assert_eq!(events(&line), vec![Event::Channel(25)]);
        assert_eq!(events("panID [0x1A2B] nodeID [0x3C4D] xpan [0xDEADBEEFDEADBEEF]"), vec![Event::Pan(0x1A2B), Event::Node(0x3C4D)]);
        assert_eq!(events("nodeType [0x01]"), vec![Event::NodeType(1)]);
        assert_eq!(events("network state [02]"), vec![Event::State(2)]);
        assert_eq!(events("zigbee_router>network state [00] extra"), vec![Event::State(0)]);
        let network = network_after(&[&line, "panID [0x1A2B] nodeID [0x3C4D] xpan [0xDEADBEEFDEADBEEF]", "nodeType [0x01]", "network state [02]"]);
        assert_eq!(network.text(), "Joined: channel 25, PAN 0x1A2B, node 0x3C4D");
        let shown = format!("{network:?} {}", network.text());
        assert!(!shown.contains("123456") && !shown.to_lowercase().contains("deadbeef"), "{shown}");
    }

    #[test]
    fn the_network_state_maps_as_the_ember_network_status() {
        let text = |code: u8| network_after(&["chan [11]", "panID [0x0001]", "nodeID [0x0002]", &format!("network state [{code:02X}]")]).text();
        assert_eq!(text(0x00), "Not joined");
        assert_eq!(text(0x01), "Joining…");
        assert_eq!(text(0x02), "Joined: channel 11, PAN 0x0001, node 0x0002");
        assert_eq!(text(0x03), "Joined: channel 11, PAN 0x0001, node 0x0002, no parent");
        assert_eq!(text(0x04), "Joined: channel 11, PAN 0x0001, node 0x0002");
        assert_eq!(text(0x05), "Joined: channel 11, PAN 0x0001, node 0x0002");
        assert_eq!(text(0x06), "Leaving…");
        assert_eq!(text(0x07), "");
        let network = network_after(&["chan [11]", "network state [02]", "network state [00]"]);
        assert!(!network.joined() && network.known());
        assert_eq!(Network::default().text(), "");
        assert!(network_after(&["network state [03]"]).joined());
    }

    #[test]
    fn steering_results_are_read_from_the_cli() {
        assert_eq!(events("Network Steering Completed: Join Success (0x00)"), vec![Event::Steering(Ok(()))]);
        assert_eq!(events("Network Steering Completed: FAILED (0x61)"), vec![Event::Steering(Err("0x61".into()))]);
        assert_eq!(events("Network Steering Completed: scan failed"), vec![Event::Steering(Err("scan failed".into()))]);
        assert_eq!(events("Network Steering Completed: "), vec![Event::Steering(Err("unknown".into()))]);
        assert_eq!(events("leave 0x00"), vec![Event::Left(0)]);
        assert_eq!(events("leave 0x70"), vec![Event::Left(0x70)]);
        assert!(events("network leave").is_empty());
        let mut network = network_after(&["network state [00]"]);
        network.activity = Activity::Failed("0x61".into());
        assert_eq!(network.text(), "Join failed: 0x61");
        network.activity = Activity::Joining;
        assert_eq!(network.text(), "Joining…");
        network.activity = Activity::Leaving;
        assert_eq!(network.text(), "Leaving…");
        network.activity = Activity::Failed("0x61".into());
        absorb(&mut network, "network state [02]");
        assert_eq!(network.activity, Activity::Idle);
    }

    #[test]
    fn the_guard_line_is_found_in_a_noisy_line_and_logged_once() {
        let line = "wallview-guard family=80 swcapa0=00000002 swcapa1=00000001 boots=42";
        assert_eq!(guard_in(&format!("zigbee_router>{line}")), Some(line.into()));
        assert_eq!(guard_in("nothing here"), None);
        let last = Mutex::new(String::new());
        assert!(note_guard_after(&last, line));
        assert!(!note_guard_after(&last, line));
        assert!(note_guard_after(&last, "wallview-guard family=80 swcapa0=00000002 swcapa1=00000001 boots=43"));
    }

    #[test]
    fn the_cli_reader_splits_lines_and_keeps_a_partial_one() {
        let mut chip = crate::radio::simulator::Chip::running(crate::radio::images::Firmware::ZigbeeRouter);
        let mut cli = Cli::default();
        cli.pending.extend_from_slice(b"first\r\nsecond\r\nzigbee_ro");
        assert_eq!(cli.read(&mut chip, Duration::from_millis(1)).unwrap(), vec!["first".to_string(), "second".to_string()]);
        assert_eq!(cli.pending, b"zigbee_ro");
    }
}
