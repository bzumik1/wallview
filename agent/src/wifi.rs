use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::{Command, Stdio};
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
pub struct Scanner {
    next_dump: Option<Instant>,
    next_trigger: Option<Instant>,
    networks: Vec<Network>,
}

impl Scanner {
    pub fn in_range(&mut self, scanning: bool, now: Instant) -> &[Network] {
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
    (1..=MAX_SSID).contains(&decoded.len()).then_some(decoded)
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
    let decoded = String::from_utf8_lossy(&ssid_bytes(text)?).into_owned();
    let ssid: String = decoded.chars().filter(|character| !invisible(*character)).collect();
    (!ssid.chars().all(blank)).then_some(ssid)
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
