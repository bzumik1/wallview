use std::collections::HashMap;
use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::storage;

pub const DATA_CONFIG: &str = "/data/wallview/wpa_supplicant.conf";
const BUILTIN_CONFIG: &str = "/etc/wpa_supplicant.conf";
const NETWORK_SCRIPT: &str = "/etc/init.d/S40wallview-network";
const SUPPLICANT_SOCKET: &str = "/run/wpa_supplicant/wlan0";
const SCAN_DUMP_INTERVAL: Duration = Duration::from_secs(5);
const SCAN_TRIGGER_INTERVAL: Duration = Duration::from_secs(15);
const SCAN_SETTLE: Duration = Duration::from_secs(3);
const BAND_2_4_GHZ: RangeInclusive<f64> = 2400.0..=2500.0;
const SIGNAL_DBM: RangeInclusive<i32> = -110..=0;
const MAX_SSID: usize = 32;
const MAX_IN_RANGE: usize = 20;
const MONITOR_TIMEOUT: Duration = Duration::from_secs(5);
const MONITOR_RETRY: Duration = Duration::from_secs(2);
const NO_ADDRESS_AFTER: Duration = Duration::from_secs(20);
const REPORT_GAP: Duration = Duration::from_secs(3);
const MAX_EVENT: usize = 4096;

pub fn configured() -> bool {
    Path::new(DATA_CONFIG).exists() || Path::new(BUILTIN_CONFIG).exists()
}

pub fn address() -> Option<String> {
    let output = Command::new("ip").args(["-4", "-o", "addr", "show", "wlan0"]).output().ok()?;
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .skip_while(|word| *word != "inet")
        .nth(1)
        .and_then(|address| address.split('/').next())
        .map(str::to_string)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn network_block(ssid: &[u8], password: &[u8]) -> String {
    if password.is_empty() {
        format!("network={{\n\tssid={}\n\tkey_mgmt=NONE\n}}\n", hex(ssid))
    } else {
        let mut psk = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, ssid, 4096, &mut psk);
        format!("network={{\n\tssid={}\n\tpsk={}\n}}\n", hex(ssid), hex(&psk))
    }
}

pub fn apply(ssid: &[u8], password: &[u8], timeout: Duration) -> Option<String> {
    let config = format!("ctrl_interface=/run/wpa_supplicant\n{}", network_block(ssid, password));
    storage::write_durably(DATA_CONFIG, config.as_bytes()).ok()?;
    crate::browser_grant::ensure();
    let _ = Command::new(NETWORK_SCRIPT).arg("restart").status();
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Some(address) = address() {
            return Some(address);
        }
        thread::sleep(Duration::from_millis(500));
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    pub ssid: String,
    pub signal_dbm: i32,
}

#[derive(Default)]
struct Scanner {
    next_dump: Option<Instant>,
    next_trigger: Option<Instant>,
    networks: Vec<Network>,
}

impl Scanner {
    fn in_range(&mut self, scanning: bool, now: Instant) -> &[Network] {
        if !scanning {
            *self = Scanner::default();
            return &self.networks;
        }
        let due = |deadline: Option<Instant>| deadline.is_none_or(|deadline| now >= deadline);
        if due(self.next_dump) {
            self.next_dump = Some(now + SCAN_DUMP_INTERVAL);
            if let Ok(output) = Command::new("iw").args(["dev", "wlan0", "scan", "dump"]).stderr(Stdio::null()).output() {
                self.networks = in_range(&String::from_utf8_lossy(&output.stdout));
            }
        }
        if configured() || supplicant_running() {
            self.next_trigger = Some(now + SCAN_TRIGGER_INTERVAL);
        } else if due(self.next_trigger) {
            self.next_trigger = Some(now + SCAN_TRIGGER_INTERVAL);
            self.next_dump = Some(now + SCAN_SETTLE);
            quietly("ip", &["link", "set", "wlan0", "up"]);
            quietly("iw", &["dev", "wlan0", "scan", "trigger"]);
        }
        &self.networks
    }
}

fn supplicant_running() -> bool {
    UnixDatagram::unbound().and_then(|socket| socket.connect(SUPPLICANT_SOCKET)).is_ok()
}

fn quietly(program: &str, arguments: &[&str]) {
    let _ = Command::new(program).args(arguments).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

#[derive(Default)]
struct Bss {
    frequency: Option<Option<f64>>,
    signal: Option<Option<i32>>,
    ssid: Option<Option<String>>,
}

fn first<T>(slot: &mut Option<Option<T>>, value: impl FnOnce() -> Option<T>) {
    if slot.is_none() {
        *slot = Some(value());
    }
}

fn bss_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("BSS ") else {
        return false;
    };
    let (address, rest) = rest.split_at_checked(17).unwrap_or(("", ""));
    let hex_pairs = address.split(':').filter(|pair| pair.len() == 2 && pair.bytes().all(|byte| byte.is_ascii_hexdigit())).count();
    hex_pairs == 6 && rest.starts_with("(on wlan0)")
}

fn ssid_bytes(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => {
                let hex = bytes.get(index + 1..index + 4).filter(|escape| escape[0] == b'x' && escape[1..].iter().all(u8::is_ascii_hexdigit))?;
                decoded.push(u8::from_str_radix(std::str::from_utf8(&hex[1..]).ok()?, 16).ok()?);
                index += 4;
            }
            b' '..=b'~' => {
                decoded.push(bytes[index]);
                index += 1;
            }
            _ => return None,
        }
    }
    Some(decoded)
}

fn invisible(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{0600}'..='\u{0605}'
                | '\u{061C}'
                | '\u{06DD}'
                | '\u{070F}'
                | '\u{0890}'..='\u{0891}'
                | '\u{08E2}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{110BD}'
                | '\u{110CD}'
                | '\u{13430}'..='\u{1343F}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E007F}'
                | '\u{E0100}'..='\u{E01EF}'
        )
}

fn blank(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\u{115F}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{FFA0}')
}

fn ssid(text: &str) -> Option<String> {
    clean_ssid(&ssid_bytes(text)?)
}

fn clean_ssid(bytes: &[u8]) -> Option<String> {
    if !(1..=MAX_SSID).contains(&bytes.len()) {
        return None;
    }
    let ssid: String = String::from_utf8_lossy(bytes).chars().filter(|character| !invisible(*character)).collect();
    (!ssid.chars().all(blank)).then_some(ssid)
}

pub fn network() -> Option<String> {
    let path = if Path::new(DATA_CONFIG).exists() { DATA_CONFIG } else { BUILTIN_CONFIG };
    network_name(&fs::read_to_string(path).ok()?)
}

fn network_name(config: &str) -> Option<String> {
    let value = config.lines().map(str::trim).find_map(|line| line.strip_prefix("ssid="))?;
    if let Some(quoted) = value.strip_prefix('"').and_then(|value| value.strip_suffix('"')) {
        return clean_ssid(quoted.as_bytes());
    }
    if value.len() % 2 != 0 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..value.len()).step_by(2).map(|index| u8::from_str_radix(&value[index..index + 2], 16).ok()).collect();
    clean_ssid(&bytes?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Failure {
    NotFound,
    Rejected,
    WrongPassword,
    NoAddress,
}

impl Failure {
    pub fn name(self) -> &'static str {
        match self {
            Failure::NotFound => "not_found",
            Failure::Rejected => "rejected",
            Failure::WrongPassword => "wrong_password",
            Failure::NoAddress => "no_address",
        }
    }
}

#[derive(Debug, PartialEq)]
enum Event {
    Failed(Failure),
    Connected,
    Terminating,
}

fn event(message: &str) -> Option<Event> {
    let text = message.strip_prefix('<').and_then(|rest| rest.split_once('>')).map_or(message, |(_, text)| text).trim_end();
    if text.starts_with("CTRL-EVENT-SSID-TEMP-DISABLED ") {
        let wrong_key = text.rsplit(' ').next() == Some("reason=WRONG_KEY");
        Some(Event::Failed(if wrong_key { Failure::WrongPassword } else { Failure::Rejected }))
    } else if text == "CTRL-EVENT-NETWORK-NOT-FOUND" {
        Some(Event::Failed(Failure::NotFound))
    } else if text.starts_with("CTRL-EVENT-ASSOC-REJECT ") || text.starts_with("CTRL-EVENT-AUTH-REJECT ") {
        Some(Event::Failed(Failure::Rejected))
    } else if text.starts_with("CTRL-EVENT-CONNECTED ") {
        Some(Event::Connected)
    } else if text == "CTRL-EVENT-TERMINATING" {
        Some(Event::Terminating)
    } else {
        None
    }
}

fn record(failure: &Mutex<Option<Failure>>, event: Event) {
    let mut current = failure.lock().unwrap();
    *current = match event {
        Event::Failed(new) => Some(current.map_or(new, |current| current.max(new))),
        Event::Connected | Event::Terminating => None,
    };
}

fn monitor(failure: &Mutex<Option<Failure>>) {
    let mut attempt = 0u64;
    loop {
        attempt = attempt.wrapping_add(1);
        let _ = follow(failure, attempt);
        *failure.lock().unwrap() = None;
        thread::sleep(MONITOR_RETRY);
    }
}

fn follow(failure: &Mutex<Option<Failure>>, attempt: u64) -> io::Result<()> {
    let name = format!("wallview-agent-wpa-{}-{attempt}", std::process::id());
    let socket = UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(name.as_bytes())?)?;
    socket.connect(SUPPLICANT_SOCKET)?;
    socket.set_read_timeout(Some(MONITOR_TIMEOUT))?;
    socket.send(b"ATTACH")?;
    let mut buffer = [0u8; MAX_EVENT];
    let count = socket.recv(&mut buffer)?;
    if !buffer[..count].starts_with(b"OK") {
        return Err(io::Error::other("wpa_supplicant refused ATTACH"));
    }
    *failure.lock().unwrap() = None;
    let mut pinged = false;
    loop {
        match socket.recv(&mut buffer) {
            Ok(count) => {
                pinged = false;
                match event(&String::from_utf8_lossy(&buffer[..count])) {
                    Some(Event::Terminating) => return Ok(()),
                    Some(event) => record(failure, event),
                    None => {}
                }
            }
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if pinged {
                    return Err(io::Error::other("wpa_supplicant stopped answering"));
                }
                socket.send(b"PING")?;
                pinged = true;
            }
            Err(error) => return Err(error),
        }
    }
}

pub struct Report<'a> {
    pub network: Option<String>,
    pub state: &'static str,
    pub error: Option<&'static str>,
    pub in_range: &'a [Network],
}

pub struct Watch {
    scanner: Scanner,
    failure: Arc<Mutex<Option<Failure>>>,
    waiting_since: Option<Instant>,
    last_report: Option<Instant>,
}

impl Watch {
    pub fn start() -> Self {
        let failure = Arc::new(Mutex::new(None));
        let followed = failure.clone();
        if let Err(error) = thread::Builder::new().name("wpa-monitor".into()).spawn(move || monitor(&followed)) {
            eprintln!("wallview-agent: cannot follow wpa_supplicant: {error}");
        }
        Watch { scanner: Scanner::default(), failure, waiting_since: None, last_report: None }
    }

    pub fn report(&mut self, associated: bool, has_address: bool, now: Instant) -> Report<'_> {
        let connected = associated && has_address;
        let state = if connected {
            "connected"
        } else if !configured() {
            "off"
        } else if !supplicant_running() {
            "starting"
        } else if associated {
            "waiting_for_address"
        } else {
            "searching"
        };
        if self.last_report.is_some_and(|last| now.duration_since(last) > REPORT_GAP) {
            self.waiting_since = None;
        }
        self.last_report = Some(now);
        self.waiting_since = (associated && !has_address).then(|| self.waiting_since.unwrap_or(now));
        let no_address = self.waiting_since.is_some_and(|since| now.duration_since(since) >= NO_ADDRESS_AFTER);
        let failure = if connected {
            None
        } else if no_address {
            Some(Failure::NoAddress)
        } else {
            *self.failure.lock().unwrap()
        };
        Report { network: network(), state, error: failure.map(Failure::name), in_range: self.scanner.in_range(!connected, now) }
    }
}

fn signal(text: &str) -> Option<i32> {
    let dbm: i32 = text.split(['.', ' ']).next()?.parse().ok()?;
    SIGNAL_DBM.contains(&dbm).then_some(dbm)
}

fn in_range(dump: &str) -> Vec<Network> {
    let mut strongest: HashMap<String, i32> = HashMap::new();
    let mut keep = |bss: Bss| {
        let (Some(frequency), Some(signal), Some(ssid)) = (bss.frequency.flatten(), bss.signal.flatten(), bss.ssid.flatten()) else {
            return;
        };
        if BAND_2_4_GHZ.contains(&frequency) {
            strongest.entry(ssid).and_modify(|best| *best = (*best).max(signal)).or_insert(signal);
        }
    };
    let mut bss = None;
    for line in dump.lines() {
        if line.starts_with("BSS ") {
            if let Some(finished) = bss.take() {
                keep(finished);
            }
            if bss_line(line) {
                bss = Some(Bss::default());
            }
            continue;
        }
        let Some(current) = bss.as_mut() else {
            continue;
        };
        if let Some(value) = line.strip_prefix("\tfreq: ") {
            first(&mut current.frequency, || value.trim().parse().ok());
        } else if let Some(value) = line.strip_prefix("\tsignal: ") {
            first(&mut current.signal, || signal(value));
        } else if let Some(value) = line.strip_prefix("\tSSID: ") {
            first(&mut current.ssid, || ssid(value));
        }
    }
    if let Some(finished) = bss {
        keep(finished);
    }
    let mut networks: Vec<Network> = strongest.into_iter().map(|(ssid, signal_dbm)| Network { ssid, signal_dbm }).collect();
    networks.sort_by(|a, b| b.signal_dbm.cmp(&a.signal_dbm).then_with(|| a.ssid.cmp(&b.ssid)));
    networks.truncate(MAX_IN_RANGE);
    networks
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "BSS 00:00:5e:00:53:01(on wlan0)\n\tTSF: 1 usec (0d, 00:00:00)\n\tfreq: 2412.0\n\tsignal: -61.00 dBm\n\tlast seen: 96 ms ago\n\tSSID: HomeNet\n\tRSN:\t * Version: 1\n\t\t * SSID List\n\
BSS 00:00:5e:00:53:02(on wlan0) -- associated\n\tfreq: 2437\n\tsignal: -48.-49 dBm\n\tSSID: HomeNet\n\
BSS 00:00:5e:00:53:03(on wlan0)\n\tfreq: 2462.0\n\tsignal: -70.00 dBm\n\tSSID: Caf\\xc3\\xa9\\x20\n\
BSS 00:00:5e:00:53:04(on wlan0)\n\tfreq: 5180.0\n\tsignal: -40.00 dBm\n\tSSID: HomeNet-5G\n\
BSS 00:00:5e:00:53:05(on wlan0)\n\tfreq: 2412.0\n\tsignal: -30.00 dBm\n\tSSID: \n\
BSS 00:00:5e:00:53:06(on wlan0)\n\tfreq: 2412.0\n\tsignal: -35.00 dBm\n\tSSID: \\x00\\x00\\x00\n\
BSS 00:00:5e:00:53:07(on wlan0)\n\tfreq: 2412.0\n\tsignal: -55.00 dBm\n\tSSID: Evil\\x1b[2JNet\\xe2\\x80\\xae\n\
BSS 00:00:5e:00:53:08(on wlan0)\n\tfreq: 2412.0\n\tSSID: NoSignal\n\
BSS 00:00:5e:00:53:09(on wlan0)\n\tfreq: 2412.0\n\tsignal: -50.00 dBm\n\tSSID: <invalid: 40 bytes: 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41>\n\
BSS 00:00:5e:00:53:0a(on wlan0)\n\tfreq: 2412.0\n\tsignal: -45.00 dBm\n\tSSID: \\xe2\\x80\\x8b\\xe3\\x85\\xa4\n\
BSS 00:00:5e:00:53:0b(on wlan0)\n\tfreq: 2412.0\n\tsignal: -66.00 dBm\n\tSSID: Printer\n\tWPS:\t * Device name: x\n\tsignal: 2147483647 dBm\n\tSSID: Injected-name-that-is-much-longer-than-32-bytes\n\
BSS forged(on wlan0)\n\tfreq: 2412.0\n\tsignal: -20.00 dBm\n\tSSID: Forged\n\
BSS 00:00:5e:00:53:0c(on wlan0)\n\tfreq: 2412.0\n\tsignal: 20.00 dBm\n\tSSID: TooStrong\n\
BSS 00:00:5e:00:53:0d(on wlan0)\n\tfreq: 2412.0\n\tsignal: -60.00 dBm\n\tSSID: \\x00\n\tWPS:\t * Device name: x\n\tSSID: Later\n\
BSS 00:00:5e:00:53:0e(on wlan0)\n\tfreq: 2412.0\n\tsignal: -61.00 dBm\n\tSSID: \\xe2\\xa0\\x80\\xcd\\x8f\\xef\\xb8\\x8f\n";

    #[test]
    fn lists_named_2_4_ghz_networks_once_strongest_first() {
        assert_eq!(
            in_range(DUMP),
            vec![
                Network { ssid: "HomeNet".into(), signal_dbm: -48 },
                Network { ssid: "Evil[2JNet".into(), signal_dbm: -55 },
                Network { ssid: "Printer".into(), signal_dbm: -66 },
                Network { ssid: "Café ".into(), signal_dbm: -70 },
            ]
        );
    }

    #[test]
    fn decodes_only_iw_escapes_up_to_32_bytes() {
        assert_eq!(ssid("Home\\x5cNet").as_deref(), Some("Home\\Net"));
        assert_eq!(ssid(&"A".repeat(32)).map(|ssid| ssid.len()), Some(32));
        for text in ["", "\\x", "\\xZZ", "\\x+5", "Home\\Net", "Tab\there", &"A".repeat(33), "\u{00e9}"] {
            assert_eq!(ssid(text), None, "{text:?}");
        }
    }

    #[test]
    fn reads_the_configured_network_name() {
        assert_eq!(network_name("ctrl_interface=/run/wpa_supplicant\nnetwork={\n\tssid=486f6d654e6574\n\tpsk=00\n}\n").as_deref(), Some("HomeNet"));
        assert_eq!(network_name("network={\n\tscan_ssid=1\n\tbssid=00:00:5e:00:53:01\n\tssid=\"Caf\u{e9} Wi-Fi\"\n}\n").as_deref(), Some("Caf\u{e9} Wi-Fi"));
        for config in ["", "network={\n}\n", "\tssid=48656\n", "\tssid=P\"x\\ty\"\n", "\tssid=\"\"\n", &format!("\tssid={}\n", "41".repeat(33)), "\tssid=e2808b\n"] {
            assert_eq!(network_name(config), None, "{config:?}");
        }
    }

    #[test]
    fn reads_failures_from_wpa_supplicant_events() {
        assert_eq!(event("<3>CTRL-EVENT-SSID-TEMP-DISABLED id=0 ssid=\"Home reason=WRONG_KEY\" auth_failures=1 duration=10 reason=WRONG_KEY"), Some(Event::Failed(Failure::WrongPassword)));
        assert_eq!(event("<3>CTRL-EVENT-SSID-TEMP-DISABLED id=0 ssid=\"reason=WRONG_KEY\" auth_failures=2 duration=20 reason=CONN_FAILED"), Some(Event::Failed(Failure::Rejected)));
        assert_eq!(event("<3>CTRL-EVENT-NETWORK-NOT-FOUND \n"), Some(Event::Failed(Failure::NotFound)));
        assert_eq!(event("<3>CTRL-EVENT-ASSOC-REJECT bssid=00:00:5e:00:53:01 status_code=17"), Some(Event::Failed(Failure::Rejected)));
        assert_eq!(event("<3>CTRL-EVENT-AUTH-REJECT 00:00:5e:00:53:01 auth_type=0 auth_transaction=2 status_code=1"), Some(Event::Failed(Failure::Rejected)));
        assert_eq!(event("<3>CTRL-EVENT-CONNECTED - Connection to 00:00:5e:00:53:01 completed [id=0 id_str=]"), Some(Event::Connected));
        assert_eq!(event("<3>CTRL-EVENT-DISCONNECTED bssid=00:00:5e:00:53:01 reason=15"), None);
        assert_eq!(event("PONG\n"), None);
        assert_eq!(event("<2>CTRL-EVENT-TERMINATING"), Some(Event::Terminating));
        assert_eq!(event("<3>CTRL-EVENT-NETWORK-NOT-FOUNDX"), None);
    }

    #[test]
    fn keeps_the_most_specific_failure_until_connected() {
        let failure = Mutex::new(None);
        record(&failure, Event::Failed(Failure::WrongPassword));
        record(&failure, Event::Failed(Failure::NotFound));
        record(&failure, Event::Failed(Failure::Rejected));
        assert_eq!(*failure.lock().unwrap(), Some(Failure::WrongPassword));
        record(&failure, Event::Connected);
        record(&failure, Event::Failed(Failure::NotFound));
        assert_eq!(*failure.lock().unwrap(), Some(Failure::NotFound));
        record(&failure, Event::Failed(Failure::Rejected));
        assert_eq!(*failure.lock().unwrap(), Some(Failure::Rejected));
    }

    #[test]
    fn keeps_at_most_twenty_networks() {
        let dump: String = (0..30).map(|index| format!("BSS 00:00:5e:00:53:{index:02x}(on wlan0)\n\tfreq: 2412.0\n\tsignal: -{}.00 dBm\n\tSSID: Net{index}\n", 40 + index)).collect();
        let networks = in_range(&dump);
        assert_eq!(networks.len(), MAX_IN_RANGE);
        assert_eq!(networks[0], Network { ssid: "Net0".into(), signal_dbm: -40 });
    }

    #[test]
    fn forgets_the_list_when_scanning_stops() {
        let mut scanner = Scanner { networks: vec![Network { ssid: "HomeNet".into(), signal_dbm: -50 }], next_dump: Some(Instant::now()), ..Default::default() };
        assert!(scanner.in_range(false, Instant::now()).is_empty());
        assert!(scanner.next_dump.is_none() && scanner.next_trigger.is_none());
    }

    #[test]
    fn psk_matches_wpa_passphrase() {
        let block = network_block(b"IEEE", b"password");
        assert!(block.contains("psk=f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e"));
    }
}
