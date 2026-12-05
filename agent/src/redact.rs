use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::Duration;

use base64::Engine;
use regex::{Captures, Regex};

use crate::command;

const MINIMUM_VALUE: usize = 3;
const SHORT_CUT: usize = 3;
const LONG_CUT: usize = 6;
const DEVICE_CUT: usize = 10;
const DEVICE_TAIL: usize = 4;
const LONG_HEX: usize = 16;
const BOUNDED_BELOW: usize = 8;
const MINIMUM_BASE64: usize = 6;
const MAX_PER_KIND: usize = 64;
const LINE_LIMIT: u64 = 64 * 1024;
const COMMAND_LIMIT: Duration = Duration::from_secs(2);
const DATA_LIMIT: Duration = Duration::from_secs(5);

const MAC: &str = "<mac>";
const SSID: &str = "<ssid>";
const ADDRESS: &str = "<ip>";
const HOST: &str = "<host>";
const DOMAIN: &str = "<domain>";
const SERIAL: &str = "<serial>";
const SECRET: &str = "<secret>";
const DEVICE: &str = "<device>";
const IPV4: &str = "<ipv4>";
const IPV6: &str = "<ipv6>";
const TOKEN: &str = "<token>";
const JWT: &str = "<jwt>";
const HEX: &str = "<hex>";
const FINGERPRINT: &str = "<fingerprint>";
const MARKERS: [&str; 14] = [MAC, SSID, ADDRESS, HOST, DOMAIN, SERIAL, SECRET, DEVICE, IPV4, IPV6, TOKEN, JWT, HEX, FINGERPRINT];
const HARMLESS_CODES: [&str; 21] = [
    "status", "exit", "error", "err", "http", "return", "ret", "response", "result", "reason", "op", "scan", "r", "country", "lang", "language", "key", "char", "event", "color", "colour",
];
const CREDENTIAL_CODES: [&str; 13] = ["pass", "pin", "pair", "auth", "access", "otp", "verification", "security", "alarm", "user", "device", "unlock", "confirmation"];
const SECOND_LEVEL: [&str; 15] = ["co", "com", "net", "org", "gov", "ac", "edu", "ne", "or", "go", "gob", "mil", "nom", "ltd", "plc"];

const NETWORK_CONFIGS: [&str; 2] = ["/data/wallview/wpa_supplicant.conf", "/etc/wpa_supplicant.conf"];
const URL_FILE: &str = "/data/wallview/url";
const API_KEY: &str = "/data/wallview/api.key";
const PAIRING_FILE: &str = "/data/wallview/pairing";
const MQTT_CONFIG: &str = "/data/wallview/mqtt.conf";
const CACHE: &str = "/run/wallview/agent/redact-values";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Exact,
    Folded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Needle {
    text: Vec<u8>,
    case: Case,
    bounded: bool,
    label: &'static str,
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Values {
    pub macs: Vec<[u8; 6]>,
    pub device_mac: Option<[u8; 6]>,
    pub ssids: Vec<Vec<u8>>,
    pub addresses: Vec<IpAddr>,
    pub hosts: Vec<String>,
    pub domains: Vec<String>,
    pub serials: Vec<String>,
    pub secrets: Vec<String>,
    pub api_keys: Vec<String>,
    pub data_read: bool,
}

fn merge_list<T: PartialEq + Clone>(into: &mut Vec<T>, from: &[T]) {
    for value in from {
        if let Some(position) = into.iter().position(|known| known == value) {
            into.remove(position);
        }
        into.push(value.clone());
    }
    if into.len() > MAX_PER_KIND {
        into.drain(..into.len() - MAX_PER_KIND);
    }
}

impl Values {
    pub fn merge(&mut self, other: &Values) {
        merge_list(&mut self.macs, &other.macs);
        merge_list(&mut self.ssids, &other.ssids);
        merge_list(&mut self.addresses, &other.addresses);
        merge_list(&mut self.hosts, &other.hosts);
        merge_list(&mut self.domains, &other.domains);
        merge_list(&mut self.serials, &other.serials);
        merge_list(&mut self.secrets, &other.secrets);
        merge_list(&mut self.api_keys, &other.api_keys);
        if other.device_mac.is_some() {
            self.device_mac = other.device_mac;
        }
        self.data_read |= other.data_read;
    }

    fn serialize(&self) -> String {
        let mut lines = Vec::new();
        if self.data_read {
            lines.push("data=1".to_string());
        }
        lines.extend(self.device_mac.iter().map(|mac| format!("device={}", hex(mac))));
        lines.extend(self.macs.iter().map(|mac| format!("mac={}", hex(mac))));
        lines.extend(self.ssids.iter().map(|ssid| format!("ssid={}", hex(ssid))));
        lines.extend(self.addresses.iter().map(|address| format!("address={address}")));
        for (key, list) in [("host", &self.hosts), ("domain", &self.domains), ("serial", &self.serials), ("secret", &self.secrets), ("api_key", &self.api_keys)] {
            lines.extend(list.iter().map(|value| format!("{key}={}", hex(value.as_bytes()))));
        }
        lines.iter().map(|line| format!("{line}\n")).collect()
    }

    fn deserialize(text: &str) -> Values {
        let mut values = Values::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let bytes = unhex(value);
            let text = bytes.as_ref().map(|bytes| String::from_utf8_lossy(bytes).into_owned());
            match key {
                "data" => values.data_read = value == "1",
                "device" => values.device_mac = parse_mac(value),
                "mac" => values.macs.extend(parse_mac(value)),
                "ssid" => values.ssids.extend(bytes),
                "address" => values.addresses.extend(value.parse::<IpAddr>().ok()),
                "host" => values.hosts.extend(text),
                "domain" => values.domains.extend(text),
                "serial" => values.serials.extend(text),
                "secret" => values.secrets.extend(text),
                "api_key" => values.api_keys.extend(text),
                _ => {}
            }
        }
        values
    }
}

pub struct Dictionary {
    needles: Vec<Needle>,
    by_first: Vec<Vec<usize>>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn mac_forms(mac: &[u8; 6]) -> Vec<String> {
    let pairs: Vec<String> = mac.iter().map(|byte| format!("{byte:02x}")).collect();
    let flipped = [mac[0] ^ 0x02, mac[1], mac[2], 0xff, 0xfe, mac[3], mac[4], mac[5]];
    let plain = [mac[0], mac[1], mac[2], 0xff, 0xfe, mac[3], mac[4], mac[5]];
    let groups: Vec<u16> = flipped.chunks(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
    let mut forms = vec![
        pairs.join(":"),
        pairs.join("-"),
        pairs.join("_"),
        pairs.concat(),
        format!("{}{}.{}{}.{}{}", pairs[0], pairs[1], pairs[2], pairs[3], pairs[4], pairs[5]),
        hex(&flipped),
        flipped.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join(":"),
        plain.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join(":"),
    ];
    for part in [&groups[..], &groups[1..]] {
        forms.push(part.iter().map(|group| format!("{group:04x}")).collect::<Vec<_>>().join(":"));
        forms.push(part.iter().map(|group| format!("{group:x}")).collect::<Vec<_>>().join(":"));
    }
    forms
}

fn device_forms(mac: &[u8; 6]) -> Vec<String> {
    let id = hex(mac);
    let mut forms = Vec::new();
    for suffix in [&id[6..], &id[8..]] {
        for separator in ["-", "_", " ", ""] {
            forms.push(format!("wallview{separator}{suffix}"));
        }
    }
    forms
}

fn printf_encode(bytes: &[u8]) -> String {
    let mut text = String::new();
    for &byte in bytes {
        match byte {
            b'"' => text.push_str("\\\""),
            b'\\' => text.push_str("\\\\"),
            0x1b => text.push_str("\\e"),
            b'\n' => text.push_str("\\n"),
            b'\r' => text.push_str("\\r"),
            b'\t' => text.push_str("\\t"),
            0x20..=0x7e => text.push(byte as char),
            _ => text.push_str(&format!("\\x{byte:02x}")),
        }
    }
    text
}

fn iw_encode(bytes: &[u8]) -> String {
    let mut text = String::new();
    for (index, &byte) in bytes.iter().enumerate() {
        if (0x21..=0x7e).contains(&byte) && byte != b'\\' {
            text.push(byte as char);
        } else if byte == b' ' && index != 0 && index != bytes.len() - 1 {
            text.push(' ');
        } else {
            text.push_str(&format!("\\x{byte:02x}"));
        }
    }
    text
}

fn printable_or_underscore(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| if (0x20..=0x7e).contains(&byte) { byte as char } else { '_' }).collect()
}

fn unquoted(text: String) -> String {
    text.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).map(str::to_string).unwrap_or(text)
}

fn ssid_forms(ssid: &[u8]) -> Vec<(String, Case)> {
    let text = String::from_utf8_lossy(ssid).into_owned();
    let mut forms = vec![
        (text.clone(), Case::Exact),
        (hex(ssid), Case::Folded),
        (printf_encode(ssid), Case::Exact),
        (iw_encode(ssid), Case::Exact),
        (unquoted(serde_json::to_string(&text).unwrap_or_default()), Case::Exact),
        (unquoted(format!("{text:?}")), Case::Exact),
    ];
    let sanitized = printable_or_underscore(ssid);
    if sanitized.chars().any(|character| character != '_') {
        forms.push((sanitized, Case::Exact));
    }
    forms
}

fn address_forms(address: &IpAddr) -> Vec<String> {
    match address {
        IpAddr::V4(address) => vec![address.to_string()],
        IpAddr::V6(address) => {
            let full = address.segments().iter().map(|group| format!("{group:04x}")).collect::<Vec<_>>().join(":");
            vec![address.to_string(), full]
        }
    }
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") })
        .collect()
}

fn base64_forms(bytes: &[u8]) -> Vec<String> {
    let engines = [&base64::engine::general_purpose::STANDARD_NO_PAD, &base64::engine::general_purpose::URL_SAFE_NO_PAD];
    let mut forms = Vec::new();
    for offset in 0..3 {
        let mut input = vec![0u8; offset];
        input.extend_from_slice(bytes);
        let start = [0, 2, 3][offset];
        let end = input.len() * 8 / 6;
        for engine in engines {
            let encoded = engine.encode(&input);
            if end > start && end - start >= MINIMUM_BASE64 {
                forms.push(encoded[start..end].to_string());
            }
        }
    }
    forms
}

fn serial_forms(serial: &str) -> Vec<String> {
    let serial = serial.trim();
    let bare = serial.strip_prefix("0x").or_else(|| serial.strip_prefix("0X")).unwrap_or(serial);
    vec![serial.to_string(), bare.to_string(), format!("0x{bare}")]
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

fn hex_digits(bytes: &[u8]) -> bool {
    bytes.iter().all(u8::is_ascii_hexdigit)
}

fn escape_before(bytes: &[u8], index: usize) -> bool {
    let before = &bytes[..index];
    let ends = |length: usize| before.len() >= length;
    (ends(2) && before[index - 2] == b'\\' && matches!(before[index - 1], b'n' | b't' | b'r' | b'0'))
        || (ends(3) && before[index - 3] == b'%' && hex_digits(&before[index - 2..]))
        || (ends(4) && before[index - 4] == b'\\' && before[index - 3] == b'x' && hex_digits(&before[index - 2..]))
        || (ends(5) && &before[index - 5..index - 2] == b"%25" && hex_digits(&before[index - 2..]))
        || (ends(6) && before[index - 6] == b'\\' && before[index - 5] == b'u' && hex_digits(&before[index - 4..]))
        || (before.last() == Some(&b'm') && {
            let parameters = before[..index - 1].iter().rev().take_while(|byte| byte.is_ascii_digit() || **byte == b';').count();
            index >= parameters + 2 && before[index - 2 - parameters] == b'['
        })
}

fn boundary_before(bytes: &[u8], index: usize) -> bool {
    index == 0 || !is_word(bytes[index - 1]) || escape_before(bytes, index)
}

fn boundary_after(bytes: &[u8], end: usize) -> bool {
    end == bytes.len() || !is_word(bytes[end])
}

fn equal(candidate: &[u8], expected: &[u8], case: Case) -> bool {
    match case {
        Case::Exact => candidate == expected,
        Case::Folded => candidate.eq_ignore_ascii_case(expected),
    }
}

fn same_first(byte: u8, needle: &Needle) -> bool {
    match needle.case {
        Case::Exact => byte == needle.text[0],
        Case::Folded => byte.eq_ignore_ascii_case(&needle.text[0]),
    }
}

fn cut_counts(needle: &Needle, part: &[u8], at_boundary: bool, tail: bool) -> bool {
    let length = part.len();
    match needle.label {
        ADDRESS => part.iter().any(|byte| matches!(byte, b'.' | b':')) && (at_boundary || length >= LONG_CUT),
        DEVICE if tail => at_boundary && length >= DEVICE_TAIL,
        DEVICE => length >= DEVICE_CUT,
        HOST if tail && !needle.bounded && needle.case == Case::Exact => length >= LONG_CUT,
        _ if tail => at_boundary && length >= LONG_CUT,
        _ if needle.text.len() >= LONG_HEX && hex_digits(&needle.text) => length >= LONG_CUT,
        _ => (at_boundary && length >= SHORT_CUT) || length >= LONG_CUT,
    }
}

impl Dictionary {
    pub fn empty() -> Self {
        Dictionary::new(Vec::new())
    }

    fn new(mut needles: Vec<Needle>) -> Self {
        needles.retain(|needle| needle.text.len() >= MINIMUM_VALUE);
        for needle in &mut needles {
            if needle.case == Case::Folded {
                needle.text.make_ascii_lowercase();
            }
        }
        needles.sort_by(|a, b| b.text.len().cmp(&a.text.len()).then_with(|| a.text.cmp(&b.text)));
        needles.dedup_by(|a, b| a.text == b.text && a.case == b.case);
        let mut by_first = vec![Vec::new(); 256];
        for (index, needle) in needles.iter().enumerate() {
            let first = needle.text[0];
            by_first[first as usize].push(index);
            if needle.case == Case::Folded && first.is_ascii_lowercase() {
                by_first[first.to_ascii_uppercase() as usize].push(index);
            }
        }
        Dictionary { needles, by_first }
    }

    pub fn from_values(values: &Values) -> Self {
        let mut needles = Vec::new();
        let mut add = |text: String, case: Case, label: &'static str, bounded: bool| {
            if !text.trim().is_empty() {
                needles.push(Needle { text: text.into_bytes(), case, bounded, label });
            }
        };
        let short = |text: &str| text.len() < BOUNDED_BELOW;
        for mac in &values.macs {
            for form in mac_forms(mac) {
                add(form, Case::Folded, MAC, false);
            }
        }
        if let Some(mac) = &values.device_mac {
            for form in device_forms(mac) {
                add(form, Case::Folded, DEVICE, false);
            }
        }
        for ssid in &values.ssids {
            for (form, case) in ssid_forms(ssid) {
                let bounded = short(&form);
                add(form, case, SSID, bounded);
            }
        }
        for address in &values.addresses {
            for form in address_forms(address) {
                add(form, Case::Folded, ADDRESS, true);
            }
        }
        for host in &values.hosts {
            let bounded = short(host) || host.parse::<IpAddr>().is_ok();
            add(host.clone(), Case::Folded, HOST, bounded);
            add(percent_encode(host), Case::Folded, HOST, bounded);
            for form in base64_forms(host.as_bytes()) {
                add(form, Case::Exact, HOST, false);
            }
        }
        for domain in &values.domains {
            add(domain.clone(), Case::Folded, DOMAIN, short(domain));
        }
        for serial in &values.serials {
            for form in serial_forms(serial) {
                let bounded = short(&form);
                add(form, Case::Folded, SERIAL, bounded);
            }
        }
        for key in &values.api_keys {
            add(key.clone(), Case::Exact, SECRET, false);
            if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(key.trim()) {
                add(hex(&decoded), Case::Folded, SECRET, false);
            }
        }
        for secret in &values.secrets {
            let case = if secret.bytes().all(|byte| byte.is_ascii_hexdigit()) { Case::Folded } else { Case::Exact };
            add(secret.clone(), case, SECRET, short(secret));
        }
        Dictionary::new(needles)
    }

    fn longest_at(&self, bytes: &[u8], index: usize) -> Option<&Needle> {
        self.by_first[bytes[index] as usize].iter().map(|&number| &self.needles[number]).find(|needle| {
            let end = index + needle.text.len();
            end <= bytes.len()
                && equal(&bytes[index..end], &needle.text, needle.case)
                && (!needle.bounded || (boundary_before(bytes, index) && boundary_after(bytes, end)))
        })
    }

    fn replace_values(&self, text: &str) -> String {
        let bytes = text.as_bytes();
        let mut output = String::with_capacity(text.len());
        let mut copied = 0;
        let mut index = 0;
        while index < bytes.len() {
            if let Some(needle) = self.longest_at(bytes, index) {
                output.push_str(&text[copied..index]);
                output.push_str(needle.label);
                index += needle.text.len();
                copied = index;
            } else if let Some(marker) = MARKERS.iter().find(|marker| bytes[index..].starts_with(marker.as_bytes())) {
                index += marker.len();
            } else {
                index += 1;
            }
        }
        output.push_str(&text[copied..]);
        output
    }

    fn cut_at_end(&self, line: &str) -> Option<(usize, &'static str)> {
        let bytes = line.as_bytes();
        let mut best: Option<(usize, &'static str)> = None;
        for needle in &self.needles {
            let longest = (needle.text.len() - 1).min(bytes.len());
            for length in (SHORT_CUT..=longest).rev() {
                let start = bytes.len() - length;
                if best.is_some_and(|(found, _)| found <= start) {
                    break;
                }
                if !same_first(bytes[start], needle) || !line.is_char_boundary(start) {
                    continue;
                }
                let prefix = &needle.text[..length];
                if equal(&bytes[start..], prefix, needle.case) && cut_counts(needle, prefix, boundary_before(bytes, start), false) {
                    best = Some((start, needle.label));
                    break;
                }
            }
        }
        best
    }

    fn cut_at_start(&self, line: &str) -> Option<(usize, &'static str)> {
        let bytes = line.as_bytes();
        let mut best: Option<(usize, &'static str)> = None;
        for needle in &self.needles {
            let longest = (needle.text.len() - 1).min(bytes.len());
            for length in (SHORT_CUT..=longest).rev() {
                if best.is_some_and(|(found, _)| found >= length) {
                    break;
                }
                if !line.is_char_boundary(length) {
                    continue;
                }
                let suffix = &needle.text[needle.text.len() - length..];
                if equal(&bytes[..length], suffix, needle.case) && cut_counts(needle, suffix, boundary_after(bytes, length), true) {
                    best = Some((length, needle.label));
                    break;
                }
            }
        }
        best
    }

    fn replace_cut_values(&self, line: &str) -> String {
        let (end, tail) = match self.cut_at_end(line) {
            Some((start, label)) => (start, label),
            None => (line.len(), ""),
        };
        let head = &line[..end];
        let (start, lead) = match self.cut_at_start(head) {
            Some((length, label)) => (length, label),
            None => (0, ""),
        };
        format!("{lead}{}{tail}", &head[start..])
    }

    pub fn redact(&self, text: &str) -> String {
        let lines: Vec<String> = text.split('\n').map(|line| self.replace_values(&self.replace_cut_values(line))).collect();
        patterns().apply(&lines.join("\n"))
    }
}

struct Patterns {
    url: Regex,
    ingress_path: Regex,
    authorization: Regex,
    bearer: Regex,
    jwt: Regex,
    named_secret: Regex,
    long_hex: Regex,
    sha256_fingerprint: Regex,
    colon_fingerprint: Regex,
    bluez_mac: Regex,
    mac: Regex,
    dotted_mac: Regex,
    ipv6: Regex,
    ipv4: Regex,
    cut_jwt: Regex,
    cut_hex: Regex,
    flag_secret: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let compile = |pattern: &str| Regex::new(pattern).expect("valid redaction pattern");
        Patterns {
            url: compile(r#"([A-Za-z][A-Za-z0-9+.-]{0,15})://([^/?#\x00-\x20"'\\]*)([^?#\x00-\x20"'\\]*)(\?[^#\x00-\x20"'\\]*)?(#[^\x00-\x20"'\\]*)?"#),
            ingress_path: compile(r#"/(?:webhook|hassio_ingress|ingress)/([^/?#\x00-\x20"'\\]+)"#),
            authorization: compile(r#"((?i-u:authorization)\\?["']?[ \t]*[:=][ \t]*\\?["']?)[A-Za-z]+[ \t]+[^\x00-\x20,;&"'}\])\\]+"#),
            bearer: compile(r"(?i-u:bearer)[ \t]+[A-Za-z0-9._~+/=-]+"),
            jwt: compile(r"eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*"),
            named_secret: compile(concat!(
                r#"((?:[A-Za-z0-9]+[_-])*"#,
                r#"(?:[A-Za-z0-9]*(?i-u:token|password|passwd|passphrase|secret|psk)|(?i-u:pin)"#,
                r#"|[A-Za-z0-9]*[a-z0-9]Key|(?i-u:api|private|secret|access|auth|client|session|master|encryption|noise|wpa)?(?i-u:key)"#,
                r#"|(?i-u:pairing)|[A-Za-z]*(?i-u:code))[0-9]*)"#,
                r#"((?:\\?["'])?[ \t]*[:=][ \t]*)"#,
                r#"("(?:[^"\\\n]|\\(?:.|(?m:$)))*(?:"|(?m:$))|'(?:[^'\\\n]|\\(?:.|(?m:$)))*(?:'|(?m:$))|\\"[^"\n]*?(?:\\"|(?m:$))|[^\x00-\x20,;&"'}\])\\]+)"#,
            )),
            flag_secret: compile(r"(?m:^|[ \t])(--?(?:[A-Za-z0-9]+[_-])*(?i-u:password|passwd|passphrase|token|secret|psk|key|pin)[ \t]+)([^\x00-\x20-][^\x00-\x20]*)"),
            long_hex: compile(r"[0-9A-Fa-f]{65,}"),
            sha256_fingerprint: compile(r"SHA256:[A-Za-z0-9+/]{43}=?"),
            colon_fingerprint: compile(r"(?:MD5:)?[0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){15}"),
            bluez_mac: compile(r"dev_[0-9A-Fa-f]{2}(?:_[0-9A-Fa-f]{2}){5}"),
            mac: compile(r"[0-9A-Fa-f]{2}(?:[:-][0-9A-Fa-f]{2}){5,7}"),
            dotted_mac: compile(r"[0-9A-Fa-f]{4}\.[0-9A-Fa-f]{4}\.[0-9A-Fa-f]{4}"),
            ipv6: compile(r"(?:[0-9A-Fa-f]{0,4}:){2,8}[0-9A-Fa-f]{0,4}(?:\.[0-9]{1,3}){0,3}(?:%[0-9A-Za-z_.-]+)?"),
            ipv4: compile(r"[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}"),
            cut_jwt: compile(r"(?m)eyJ[A-Za-z0-9_-]{4,}(?:\.[A-Za-z0-9_-]*)?$"),
            cut_hex: compile(r"(?m)[0-9A-Fa-f]{32,}$"),
        }
    })
}

fn substitute(text: &str, regex: &Regex, mut replace: impl FnMut(&str, &Captures) -> Option<String>) -> String {
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    for captures in regex.captures_iter(text) {
        let whole = captures.get(0).expect("whole match");
        if let Some(replacement) = replace(text, &captures) {
            output.push_str(&text[copied..whole.start()]);
            output.push_str(&replacement);
            copied = whole.end();
        }
    }
    output.push_str(&text[copied..]);
    output
}

fn byte_before(text: &str, index: usize) -> Option<u8> {
    index.checked_sub(1).map(|before| text.as_bytes()[before])
}

fn byte_after(text: &str, index: usize) -> Option<u8> {
    text.as_bytes().get(index).copied()
}

fn word_byte(byte: Option<u8>) -> bool {
    byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn token_like(segment: &str) -> bool {
    segment.len() >= 16
        && segment.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b'=')
        && segment.bytes().any(|byte| byte.is_ascii_digit())
        && segment.bytes().any(|byte| byte.is_ascii_alphabetic())
}

fn loopback_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || bare.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

fn split_port(authority: &str) -> (&str, &str) {
    if authority.starts_with('[') {
        return match authority.find(']') {
            Some(end) => authority.split_at(end + 1),
            None => (authority, ""),
        };
    }
    match authority.rfind(':') {
        Some(colon) if authority[colon + 1..].bytes().all(|byte| byte.is_ascii_digit()) => authority.split_at(colon),
        _ => (authority, ""),
    }
}

fn redact_url(captures: &Captures) -> String {
    let scheme = &captures[1];
    let authority = &captures[2];
    let host_and_port = authority.rsplit_once('@').map_or(authority, |(_, rest)| rest);
    let (host, port) = split_port(host_and_port);
    let host = if host.is_empty() || loopback_host(host) || MARKERS.contains(&host) { host } else { HOST };
    let path: Vec<&str> = captures[3].split('/').map(|segment| if token_like(segment) { TOKEN } else { segment }).collect();
    format!("{scheme}://{host}{port}{}", path.join("/"))
}

fn ipv4_octets(candidate: &str) -> Option<[u8; 4]> {
    let mut octets = [0u8; 4];
    for (octet, part) in octets.iter_mut().zip(candidate.split('.')) {
        *octet = u8::try_from(part.parse::<u16>().ok()?).ok()?;
    }
    Some(octets)
}

fn port_follows(bytes: &[u8], end: usize) -> bool {
    let digits = bytes[end + 1..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    let next = bytes.get(end + 1 + digits);
    digits >= 2 && digits <= 5 && !next.is_some_and(|byte| *byte == b'.' || byte.is_ascii_digit())
}

fn redact_ipv4(text: &str, captures: &Captures) -> Option<String> {
    let whole = captures.get(0)?;
    let bytes = text.as_bytes();
    let (start, end) = (whole.start(), whole.end());
    if (byte_before(text, start).is_some_and(|byte| byte.is_ascii_digit()) && !escape_before(bytes, start))
        || (start >= 2 && bytes[start - 1] == b'.' && bytes[start - 2].is_ascii_digit())
        || byte_after(text, end).is_some_and(|byte| byte.is_ascii_digit())
        || (bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) && !port_follows(bytes, end))
    {
        return None;
    }
    let octets = ipv4_octets(whole.as_str())?;
    if octets[0] == 127 || octets.iter().all(|octet| *octet == 0 || *octet == 255) {
        return None;
    }
    Some(IPV4.to_string())
}

fn ipv6_from(text: &str, offset: usize, candidate: &str, start: usize) -> Option<String> {
    let part = &candidate[start..];
    let (address, zone) = part.split_once('%').map_or((part, ""), |(address, zone)| (address, zone));
    let mut length = address.len();
    let mut port = false;
    let parsed = loop {
        if let Ok(parsed) = address[..length].parse::<Ipv6Addr>() {
            break parsed;
        }
        if length > 0 && matches!(address.as_bytes()[length - 1], b':' | b'.') {
            length -= 1;
            continue;
        }
        let colon = address[..length].rfind(':')?;
        let digits = &address[colon + 1..length];
        if port || !zone.is_empty() || length != address.len() || !(1..=5).contains(&digits.len()) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        port = true;
        length = colon;
    };
    let consumed = start + if length == address.len() && !zone.is_empty() { part.len() } else { length };
    let bytes = text.as_bytes();
    let chain_continues = !port && bytes.get(offset + consumed) == Some(&b':') && bytes.get(offset + consumed + 1).is_some_and(u8::is_ascii_hexdigit);
    let joined_before = word_byte(byte_before(text, offset + start)) && !escape_before(bytes, offset + start);
    if joined_before || word_byte(byte_after(text, offset + consumed)) || chain_continues {
        return None;
    }
    if parsed.is_unspecified() || parsed.is_loopback() {
        return None;
    }
    Some(format!("{}{IPV6}{}", &candidate[..start], &candidate[consumed..]))
}

fn redact_ipv6(text: &str, captures: &Captures) -> Option<String> {
    let whole = captures.get(0)?;
    let candidate = whole.as_str();
    let mut starts = vec![0];
    for (index, byte) in candidate.bytes().enumerate() {
        if byte == b':' {
            starts.extend([index, index + 1]);
        }
    }
    starts.dedup();
    starts.into_iter().filter(|start| *start < candidate.len()).find_map(|start| ipv6_from(text, whole.start(), candidate, start))
}

fn hex_chain_around(text: &str, start: usize, end: usize, separators: &[u8]) -> bool {
    let bytes = text.as_bytes();
    let pair_before = start >= 3
        && separators.contains(&bytes[start - 1])
        && bytes[start - 2].is_ascii_hexdigit()
        && bytes[start - 3].is_ascii_hexdigit()
        && (start == 3 || !bytes[start - 4].is_ascii_alphanumeric());
    let pair_after = bytes.get(end).is_some_and(|byte| separators.contains(byte))
        && bytes.get(end + 1).is_some_and(u8::is_ascii_hexdigit)
        && bytes.get(end + 2).is_some_and(u8::is_ascii_hexdigit)
        && !bytes.get(end + 3).is_some_and(u8::is_ascii_alphanumeric);
    let hex_before = byte_before(text, start).is_some_and(|byte| byte.is_ascii_hexdigit()) && !escape_before(bytes, start);
    hex_before || byte_after(text, end).is_some_and(|byte| byte.is_ascii_hexdigit()) || pair_before || pair_after
}

fn quote_of(value: &str) -> &'static str {
    if value.starts_with("\\\"") {
        "\\\""
    } else if value.starts_with('"') {
        "\""
    } else if value.starts_with('\'') {
        "'"
    } else {
        ""
    }
}

fn redact_named_secret(text: &str, captures: &Captures) -> Option<String> {
    let whole = captures.get(0)?;
    if byte_before(text, whole.start()).is_some_and(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    let (key, separator, value) = (&captures[1], &captures[2], &captures[3]);
    let quote = quote_of(value);
    let closed = !quote.is_empty() && value.len() >= 2 * quote.len() && value.ends_with(quote);
    let closing = if closed { quote } else { "" };
    let bare = value.get(quote.len()..value.len() - closing.len()).unwrap_or("");
    if bare.is_empty() || MARKERS.contains(&bare) {
        return None;
    }
    let lowered = key.to_ascii_lowercase();
    let name = lowered.trim_end_matches(|character: char| character.is_ascii_digit());
    if let Some(prefix) = name.strip_suffix("code") {
        let prefix = prefix.trim_end_matches(['_', '-']);
        let last = prefix.rsplit(['_', '-']).next().unwrap_or("");
        let credential = CREDENTIAL_CODES.iter().any(|word| prefix.ends_with(word));
        let small_number = (1..=3).contains(&bare.len()) && bare.bytes().all(|byte| byte.is_ascii_digit());
        let snake_word = bare.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'_') && bare.bytes().any(|byte| byte.is_ascii_lowercase());
        let keep = if credential {
            false
        } else if prefix.is_empty() {
            small_number || snake_word
        } else {
            HARMLESS_CODES.contains(&last) || HARMLESS_CODES.contains(&prefix)
        };
        if keep {
            return None;
        }
    }
    if name.ends_with("pin") && (1..=3).contains(&bare.len()) && bare.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(format!("{key}{separator}{quote}{SECRET}{closing}"))
}

impl Patterns {
    fn apply(&self, text: &str) -> String {
        let text = substitute(text, &self.url, |_, captures| Some(redact_url(captures)));
        let text = substitute(&text, &self.ingress_path, |_, captures| {
            let whole = captures.get(0)?.as_str();
            let token = captures.get(1)?.as_str();
            Some(format!("{}{TOKEN}", &whole[..whole.len() - token.len()]))
        });
        let text = substitute(&text, &self.authorization, |text, captures| {
            let whole = captures.get(0)?;
            (!word_byte(byte_before(text, whole.start()))).then(|| format!("{}{SECRET}", &captures[1]))
        });
        let text = substitute(&text, &self.bearer, |text, captures| {
            let whole = captures.get(0)?;
            (!word_byte(byte_before(text, whole.start()))).then(|| format!("{} {TOKEN}", &whole.as_str()[..6]))
        });
        let text = substitute(&text, &self.jwt, |_, _| Some(JWT.to_string()));
        let text = substitute(&text, &self.named_secret, redact_named_secret);
        let text = substitute(&text, &self.flag_secret, |_, captures| {
            let whole = captures.get(0)?;
            let value = captures.get(2)?;
            (!MARKERS.contains(&value.as_str())).then(|| format!("{}{SECRET}", &whole.as_str()[..value.start() - whole.start()]))
        });
        let text = substitute(&text, &self.long_hex, |_, _| Some(HEX.to_string()));
        let text = substitute(&text, &self.sha256_fingerprint, |_, _| Some(format!("SHA256:{FINGERPRINT}")));
        let text = substitute(&text, &self.colon_fingerprint, |text, captures| {
            let whole = captures.get(0)?;
            (!hex_chain_around(text, whole.start(), whole.end(), b":")).then(|| FINGERPRINT.to_string())
        });
        let text = substitute(&text, &self.bluez_mac, |_, _| Some(format!("dev_{MAC}")));
        let text = substitute(&text, &self.mac, |text, captures| {
            let whole = captures.get(0)?;
            let digits: Vec<u8> = whole.as_str().bytes().filter(u8::is_ascii_hexdigit).collect();
            if hex_chain_around(text, whole.start(), whole.end(), b":-") || digits.iter().all(|digit| *digit == b'0') || digits.iter().all(|digit| digit.eq_ignore_ascii_case(&b'f')) {
                return None;
            }
            Some(MAC.to_string())
        });
        let text = substitute(&text, &self.dotted_mac, |text, captures| {
            let whole = captures.get(0)?;
            (!hex_chain_around(text, whole.start(), whole.end(), b".")).then(|| MAC.to_string())
        });
        let text = substitute(&text, &self.ipv6, redact_ipv6);
        let text = substitute(&text, &self.ipv4, redact_ipv4);
        let text = substitute(&text, &self.cut_jwt, |_, _| Some(JWT.to_string()));
        substitute(&text, &self.cut_hex, |text, captures| {
            let whole = captures.get(0)?;
            let length = whole.as_str().len();
            (!word_byte(byte_before(text, whole.start())) && length != 40 && length != 64).then(|| HEX.to_string())
        })
    }
}

fn invisible(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}'
    )
}

pub fn strip(text: &str) -> String {
    text.chars()
        .filter_map(|character| match character {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            character if character.is_control() || invisible(character) => None,
            character => Some(character),
        })
        .collect()
}

pub fn clean(text: &str, limit: usize) -> String {
    let mut cleaned = String::with_capacity(text.len().min(limit));
    for character in text.chars() {
        let character = match character {
            '\t' | '\n' | '\r' => ' ',
            character if character.is_control() || invisible(character) => continue,
            character => character,
        };
        if cleaned.len() + character.len_utf8() > limit {
            break;
        }
        cleaned.push(character);
    }
    cleaned
}

static INSTALLED: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn dictionary() -> &'static RwLock<Arc<Dictionary>> {
    static DICTIONARY: OnceLock<RwLock<Arc<Dictionary>>> = OnceLock::new();
    DICTIONARY.get_or_init(|| RwLock::new(Arc::new(Dictionary::empty())))
}

pub fn install(new: Dictionary) {
    let mut current = dictionary().write().unwrap_or_else(|poisoned| poisoned.into_inner());
    if current.needles != new.needles {
        GENERATION.fetch_add(1, Ordering::SeqCst);
        *current = Arc::new(new);
    }
    INSTALLED.store(true, Ordering::SeqCst);
}

pub fn installed() -> bool {
    INSTALLED.load(Ordering::SeqCst)
}

pub fn generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

fn current() -> Arc<Dictionary> {
    dictionary().read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

pub fn outgoing(text: &str, limit: usize) -> String {
    clean(&current().redact(&strip(text)), limit)
}

fn sticky() -> &'static Mutex<Values> {
    static STICKY: OnceLock<Mutex<Values>> = OnceLock::new();
    STICKY.get_or_init(|| Mutex::new(Values::deserialize(&fs::read_to_string(CACHE).unwrap_or_default())))
}

fn save_cache(values: &Values) -> io::Result<()> {
    let path = Path::new(CACHE);
    if let Some(directory) = path.parent() {
        if !directory.is_dir() {
            fs::DirBuilder::new().mode(0o700).recursive(true).create(directory)?;
        }
    }
    let temporary = path.with_extension("new");
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)?;
    file.write_all(values.serialize().as_bytes())?;
    drop(file);
    fs::rename(&temporary, path)
}

pub fn refresh(extra_macs: &[String], device_mac: Option<&str>) {
    let mut found = gather_system(extra_macs);
    if found.device_mac.is_none() {
        found.device_mac = device_mac.and_then(parse_mac);
    }
    if let Some(mut data) = gather_data_bounded() {
        data.data_read = true;
        found.merge(&data);
    }
    let values = {
        let mut known = sticky().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = known.clone();
        known.merge(&found);
        if *known != before {
            if let Err(error) = save_cache(&known) {
                crate::log_notice!("redaction: cannot keep the values: {error}");
            }
        }
        known.clone()
    };
    install(Dictionary::from_values(&values));
}

pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let digits: String = text.trim().chars().filter(|character| !matches!(character, ':' | '-' | '_' | '.')).collect();
    if digits.len() != 12 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut mac = [0u8; 6];
    for (index, byte) in mac.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[index * 2..index * 2 + 2], 16).ok()?;
    }
    (mac != [0; 6] && mac != [0xff; 6]).then_some(mac)
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len()).step_by(2).map(|index| u8::from_str_radix(&text[index..index + 2], 16).ok()).collect()
}

fn unescape(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut output = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' && index + 1 < bytes.len() {
            let next = bytes[index + 1];
            if next == b'x' {
                if let Some(value) = text.get(index + 2..index + 4).and_then(|digits| u8::from_str_radix(digits, 16).ok()) {
                    output.push(value);
                    index += 4;
                    continue;
                }
            }
            let escaped = match next {
                b'n' => Some(b'\n'),
                b'r' => Some(b'\r'),
                b't' => Some(b'\t'),
                b'e' => Some(0x1b),
                b'"' | b'\\' => Some(next),
                _ => None,
            };
            if let Some(escaped) = escaped {
                output.push(escaped);
                index += 2;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    output
}

fn quoted(value: &str) -> Option<&str> {
    value.strip_prefix('"')?.strip_suffix('"')
}

fn wpa_value(value: &str) -> Option<Vec<u8>> {
    if let Some(text) = quoted(value) {
        return Some(text.as_bytes().to_vec());
    }
    if let Some(text) = value.strip_prefix('P').and_then(quoted) {
        return Some(unescape(text));
    }
    unhex(value)
}

fn finish_network(ssid: &mut Option<Vec<u8>>, passphrases: &mut Vec<Vec<u8>>, values: &mut Values) {
    if let Some(ssid) = ssid.take() {
        for passphrase in passphrases.iter() {
            let mut psk = [0u8; 32];
            pbkdf2::pbkdf2_hmac::<sha1::Sha1>(passphrase, &ssid, 4096, &mut psk);
            values.secrets.push(hex(&psk));
        }
    }
    passphrases.clear();
}

pub fn parse_network_config(text: &str, values: &mut Values) {
    let mut ssid: Option<Vec<u8>> = None;
    let mut passphrases: Vec<Vec<u8>> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("network=") || line == "}" {
            finish_network(&mut ssid, &mut passphrases, values);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "ssid" => {
                if let Some(bytes) = wpa_value(value) {
                    values.ssids.push(bytes.clone());
                    ssid = Some(bytes);
                }
            }
            "bssid" => values.macs.extend(parse_mac(value)),
            "psk" | "sae_password" | "password" | "wep_key0" | "wep_key1" | "wep_key2" | "wep_key3" | "private_key_passwd" => {
                if let Some(text) = quoted(value) {
                    values.secrets.push(text.to_string());
                    if key.trim() == "psk" {
                        passphrases.push(text.as_bytes().to_vec());
                    }
                } else if !value.is_empty() {
                    values.secrets.push(value.to_string());
                }
            }
            _ => {}
        }
    }
    finish_network(&mut ssid, &mut passphrases, values);
}

pub fn parse_iw_link(text: &str, values: &mut Values) {
    for line in text.lines() {
        let line = line.trim_start();
        if let Some(rest) = line.strip_prefix("Connected to ") {
            values.macs.extend(rest.split_whitespace().next().and_then(parse_mac));
        } else if let Some(ssid) = line.strip_prefix("SSID: ") {
            values.ssids.push(unescape(ssid));
        }
    }
}

pub fn parse_url_host(url: &str, values: &mut Values) {
    let Some((_, rest)) = url.trim().split_once("://") else {
        return;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_and_port = authority.rsplit_once('@').map_or(authority, |(_, rest)| rest);
    let (host, _) = split_port(host_and_port);
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if bare.is_empty() {
        return;
    }
    if let Ok(address) = bare.split('%').next().unwrap_or(bare).parse::<IpAddr>() {
        values.addresses.push(address);
        values.hosts.push(bare.to_string());
        return;
    }
    values.hosts.push(bare.to_string());
    let mut parent = bare;
    while let Some((_, rest)) = parent.split_once('.') {
        let labels: Vec<&str> = rest.split('.').collect();
        let public_suffix = labels.len() == 2 && labels[1].len() == 2 && SECOND_LEVEL.contains(&labels[0].to_ascii_lowercase().as_str());
        if rest.contains('.') && !public_suffix {
            values.hosts.push(rest.to_string());
        }
        parent = rest;
    }
}

pub fn parse_resolv(text: &str, values: &mut Values) {
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("nameserver") => values.addresses.extend(words.next().and_then(|word| word.split('%').next()?.parse::<IpAddr>().ok())),
            Some("search" | "domain") => values.domains.extend(words.filter(|word| word.trim_end_matches('.').contains('.')).map(|word| word.trim_end_matches('.').to_string())),
            _ => {}
        }
    }
}

pub fn parse_ip_addresses(text: &str, values: &mut Values) {
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        for pair in words.windows(2) {
            if pair[0] == "inet" || pair[0] == "inet6" {
                let address = pair[1].split('/').next().unwrap_or("");
                if let Ok(address) = address.parse::<IpAddr>() {
                    if !address.is_loopback() && !address.is_unspecified() {
                        values.addresses.push(address);
                    }
                }
            }
        }
    }
}

pub fn parse_routes(ipv4: &str, ipv6: &str, values: &mut Values) {
    for line in ipv4.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() > 2 {
            if let Ok(gateway) = u32::from_str_radix(fields[2], 16) {
                if gateway != 0 {
                    values.addresses.push(IpAddr::V4(Ipv4Addr::from(gateway.swap_bytes())));
                }
            }
        }
    }
    for line in ipv6.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() > 4 {
            if let Some(gateway) = unhex(fields[4]).and_then(|bytes| <[u8; 16]>::try_from(bytes).ok()) {
                let gateway = Ipv6Addr::from(gateway);
                if !gateway.is_unspecified() {
                    values.addresses.push(IpAddr::V6(gateway));
                }
            }
        }
    }
}

fn read(path: &str) -> Option<String> {
    fs::read(path).ok().map(|bytes| String::from_utf8_lossy(&bytes).trim_matches(|character: char| character.is_whitespace() || character == '\0').to_string())
}

fn directory(path: &str) -> Vec<std::path::PathBuf> {
    fs::read_dir(path).map(|entries| entries.flatten().map(|entry| entry.path()).collect()).unwrap_or_default()
}

pub fn gather_system(extra_macs: &[String]) -> Values {
    let mut values = Values::default();
    for path in directory("/sys/class/net") {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string();
        if name == "lo" {
            continue;
        }
        if let Some(mac) = read(&format!("{}/address", path.display())).as_deref().and_then(parse_mac) {
            values.macs.push(mac);
            if name == "wlan0" {
                values.device_mac = Some(mac);
            }
        }
    }
    values.macs.extend(extra_macs.iter().filter_map(|mac| parse_mac(mac)));
    for path in directory("/sys/class/bluetooth") {
        values.macs.extend(read(&format!("{}/address", path.display())).as_deref().and_then(parse_mac));
    }
    for path in directory("/var/lib/bluetooth") {
        values.macs.extend(path.file_name().and_then(|name| name.to_str()).and_then(parse_mac));
    }
    if let Some(output) = command::output("iw", &["dev", "wlan0", "link"], COMMAND_LIMIT) {
        parse_iw_link(&output, &mut values);
    }
    if let Some(output) = command::output("ip", &["-o", "addr", "show"], COMMAND_LIMIT) {
        parse_ip_addresses(&output, &mut values);
    }
    parse_routes(&read("/proc/net/route").unwrap_or_default(), &read("/proc/net/ipv6_route").unwrap_or_default(), &mut values);
    parse_resolv(&read("/etc/resolv.conf").unwrap_or_default(), &mut values);
    for path in directory("/sys/bus/mmc/devices") {
        for name in ["cid", "serial"] {
            values.serials.extend(read(&format!("{}/{name}", path.display())).filter(|value| value.len() >= 6));
        }
    }
    for path in ["/proc/device-tree/serial-number", "/sys/devices/soc0/serial_number"] {
        values.serials.extend(read(path).filter(|value| value.len() >= 6));
    }
    if let Some(cpuinfo) = read("/proc/cpuinfo") {
        for line in cpuinfo.lines().filter(|line| line.starts_with("Serial")) {
            let serial = line.split(':').nth(1).unwrap_or("").trim();
            if serial.len() >= 6 && !serial.bytes().all(|byte| byte == b'0') {
                values.serials.push(serial.to_string());
            }
        }
    }
    if let Some(cmdline) = read("/proc/cmdline") {
        for word in cmdline.split_whitespace() {
            if let Some((key, value)) = word.split_once('=') {
                if key.ends_with("serialno") && value.len() >= 6 {
                    values.serials.push(value.to_string());
                }
            }
        }
    }
    if let Some(text) = read(NETWORK_CONFIGS[1]) {
        parse_network_config(&text, &mut values);
    }
    values
}

pub fn parse_mqtt_config(text: &str, values: &mut Values) {
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "password" if !value.is_empty() => values.secrets.push(value.to_string()),
            "host" if !value.is_empty() => match value.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
                Ok(address) => {
                    values.addresses.push(address);
                    values.hosts.push(address.to_string());
                }
                Err(_) => parse_url_host(&format!("mqtt://{value}"), values),
            },
            _ => {}
        }
    }
}

pub fn gather_data() -> Values {
    let mut values = Values::default();
    if let Some(text) = read(NETWORK_CONFIGS[0]) {
        parse_network_config(&text, &mut values);
    }
    if let Some(url) = read(URL_FILE) {
        parse_url_host(&url, &mut values);
    }
    values.api_keys.extend(read(API_KEY).filter(|key| !key.is_empty()));
    values.secrets.extend(read(PAIRING_FILE).filter(|secret| !secret.is_empty()));
    values.secrets.extend(crate::tokens::held_refresh_token());
    if let Some(config) = read(MQTT_CONFIG) {
        parse_mqtt_config(&config, &mut values);
    }
    values
}

fn gather_data_bounded() -> Option<Values> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::SeqCst) {
        return None;
    }
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let values = gather_data();
        BUSY.store(false, Ordering::SeqCst);
        let _ = sender.send(values);
    });
    let values = receiver.recv_timeout(DATA_LIMIT).ok();
    if values.is_none() {
        crate::log_notice!("redaction: /data did not answer within {} s, keeping the known values", DATA_LIMIT.as_secs());
    }
    values
}

fn skip_line(input: &mut impl BufRead) -> io::Result<()> {
    loop {
        let buffer = input.fill_buf()?;
        if buffer.is_empty() {
            return Ok(());
        }
        if let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
            input.consume(position + 1);
            return Ok(());
        }
        let length = buffer.len();
        input.consume(length);
    }
}

pub fn cli() -> i32 {
    let mut values = Values::deserialize(&fs::read_to_string(CACHE).unwrap_or_default());
    let cached = values.data_read;
    values.merge(&gather_system(&[]));
    if !cached {
        if let Some(data) = gather_data_bounded() {
            values.merge(&data);
        }
    }
    let dictionary = Dictionary::from_values(&values);
    let mut input = io::stdin().lock();
    let mut output = io::BufWriter::new(io::stdout().lock());
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut input).take(LINE_LIMIT).read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {
                let ended = line.last() == Some(&b'\n');
                if !ended && line.len() as u64 == LINE_LIMIT && skip_line(&mut input).is_err() {
                    return 1;
                }
                let text = String::from_utf8_lossy(if ended { &line[..line.len() - 1] } else { &line });
                let redacted = clean(&dictionary.redact(&strip(&text)), usize::MAX);
                if writeln!(output, "{redacted}").is_err() {
                    return 1;
                }
            }
            Err(_) => return 1,
        }
    }
    if output.flush().is_err() {
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIFI_MAC: [u8; 6] = [0x06, 0x1a, 0x2b, 0x3c, 0x4d, 0x5e];
    const BLUETOOTH_MAC: [u8; 6] = [0x0a, 0x11, 0x22, 0x33, 0x44, 0x55];
    const BSSID: [u8; 6] = [0x02, 0x5a, 0x6b, 0xaa, 0xbb, 0xcc];
    const SSID: &[u8] = b"My \"Home\" Net\\\x01\xc3\xa9";
    const API_KEY_TEXT: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    const PSK: &str = "5f3c1a9e7b2d4c6e8f0a1b3c5d7e9f1a2b4c6d8e0f1a3b5c7d9e1f2a4b6c8d0e";
    const PAIRING: &str = "Pa1r1ngS3cretXYZ";
    const CID: &str = "fe014a4d4d4331323801deadbeef0001";
    const HOST: &str = "ha.example.org";

    fn values() -> Values {
        Values {
            macs: vec![WIFI_MAC, BLUETOOTH_MAC, BSSID],
            device_mac: Some(WIFI_MAC),
            ssids: vec![SSID.to_vec(), b"Lab".to_vec()],
            addresses: ["192.0.2.17", "192.0.2.1", "198.51.100.53", "2001:db8:5::17", "fe80::41a:2bff:fe3c:4d5e"].iter().map(|address| address.parse().unwrap()).collect(),
            hosts: vec![HOST.into(), "example.org".into()],
            domains: vec!["lan.example.net".into()],
            serials: vec![CID.into(), "0xdeadbeef".into()],
            secrets: vec![PSK.into(), PAIRING.into()],
            api_keys: vec![API_KEY_TEXT.into()],
            data_read: true,
        }
    }

    fn redactor() -> Dictionary {
        Dictionary::from_values(&values())
    }

    fn node_name() -> String {
        format!("wallview-{}", "3c4d5e")
    }

    fn assert_redacted(input: &str, forbidden: &[&str]) -> String {
        let output = redactor().redact(input);
        for value in forbidden {
            assert!(!output.to_ascii_lowercase().contains(&value.to_ascii_lowercase()), "{value:?} survived in {output:?} (from {input:?})");
        }
        output
    }

    #[test]
    fn replaces_the_panel_macs_in_every_notation() {
        let universal_eui64 = format!("eui64 {}", ["04", "1a", "2b", "ff", "fe", "3c", "4d", "5e"].join(":"));
        for text in [
            "wlan0: 06:1a:2b:3c:4d:5e up",
            "wlan0: 06:1A:2B:3C:4D:5E up",
            "addr 06-1a-2b-3c-4d-5e",
            "id 061a2b3c4d5e",
            "cisco 061a.2b3c.4d5e",
            "/org/bluez/hci0/dev_0A_11_22_33_44_55",
            "hci0 0a:11:22:33:44:55",
            "inet6 fe80::41a:2bff:fe3c:4d5e/64",
            "inet6 2001:db8:7:0:041a:2bff:fe3c:4d5e/64",
            universal_eui64.as_str(),
            "eui64 06:1a:2b:ff:fe:3c:4d:5e",
            "wlan0: authenticate with 02:5a:6b:aa:bb:cc",
        ] {
            let output = assert_redacted(text, &["1a:2b", "1a-2b", "2b3c", "3c4d", "11:22:33", "11_22_33", "aa:bb:cc", "fe3c"]);
            assert!(output.contains("<mac>") || output.contains("<ip>") || output.contains("<ipv6>"), "{output}");
        }
    }

    #[test]
    fn replaces_the_node_name_and_the_friendly_name() {
        let node = node_name();
        let output = assert_redacted(&format!("{node}.local and WallView 4D5E and {}", node.to_uppercase()), &["3c4d5e", "4d5e"]);
        assert_eq!(output, "<device>.local and <device> and <device>");
    }

    #[test]
    fn replaces_the_ssid_as_text_hex_and_escaped() {
        let hex_form: String = SSID.iter().map(|byte| format!("{byte:02X}")).collect();
        for text in [
            format!("ssid={}", String::from_utf8_lossy(SSID)),
            format!("ssid={hex_form}"),
            format!("ssid=\"{}\"", printf_encode(SSID)),
            format!("SSID: {}", iw_encode(SSID)),
            format!("Trying to associate with SSID '{}'", printable_or_underscore(SSID)),
        ] {
            let output = assert_redacted(&text, &["Home", "486f6d65"]);
            assert!(output.contains("<ssid>"), "{output}");
        }
    }

    #[test]
    fn a_short_ssid_is_replaced_only_as_a_whole_word() {
        let output = redactor().redact("joined Lab, Label and lab-net");
        assert_eq!(output, "joined <ssid>, Label and lab-net");
    }

    #[test]
    fn replaces_addresses_gateway_dns_and_domain() {
        let output = assert_redacted(
            "lease 192.0.2.17 via 192.0.2.1 dns 198.51.100.53 search lan.example.net 2001:db8:5::17 2001:0db8:0005:0000:0000:0000:0000:0017",
            &["192.0.2", "198.51.100", "2001:db8", "2001:0db8", "lan.example"],
        );
        assert!(output.contains("<ip> via <ip>"), "{output}");
        assert!(output.contains("<domain>"), "{output}");
    }

    #[test]
    fn replaces_the_home_assistant_host_in_text_urls_percent_encoding_and_base64() {
        let state = base64::engine::general_purpose::STANDARD.encode(format!("{{\"hassUrl\":\"https://{HOST}:8123\",\"clientId\":\"http://x/\"}}"));
        let url_safe = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!("xx{HOST}yy"));
        for text in [
            format!("connecting to {HOST}"),
            format!("redirect_uri=https%3A%2F%2F{HOST}%3A8123%2F"),
            format!("blob {state} end"),
            format!("blob {url_safe} end"),
            "certificate for *.example.org".to_string(),
        ] {
            let output = assert_redacted(&text, &[HOST, "example.org"]);
            assert!(output.contains("<host>"), "{output}");
        }
        let decoded = base64::engine::general_purpose::STANDARD.decode(redactor().redact(&state).replace("<host>", "AAAA")).unwrap_or_default();
        assert!(!String::from_utf8_lossy(&decoded).contains(HOST));
    }

    #[test]
    fn replaces_serials_keys_and_secrets() {
        let api_key_hex: String = base64::engine::general_purpose::STANDARD.decode(API_KEY_TEXT).unwrap().iter().map(|byte| format!("{byte:02x}")).collect();
        let output = assert_redacted(
            &format!("cid {} serial 0xDEADBEEF bare deadbeef key {API_KEY_TEXT} raw {api_key_hex} psk {} pairing {PAIRING}", CID.to_uppercase(), PSK.to_uppercase()),
            &[CID, "deadbeef", API_KEY_TEXT, &api_key_hex, PSK, PAIRING],
        );
        assert!(output.starts_with("cid <serial> serial <serial> bare <serial>"), "{output}");
    }

    #[test]
    fn urls_lose_query_fragment_user_info_host_and_tokens() {
        let output = redactor().redact("GET https://user:pw@other.example.com:8443/api/webhook/abcDEF123456789xyz/x?token=abc#frag done");
        assert_eq!(output, "GET https://<host>:8443/api/webhook/<token>/x done");
        assert_eq!(redactor().redact("open http://[2001:db8::99]:8123/lovelace/0"), "open http://<host>:8123/lovelace/0");
        assert_eq!(redactor().redact("http://localhost:8123/a http://127.0.0.1/b"), "http://localhost:8123/a http://127.0.0.1/b");
        assert_eq!(redactor().redact("ws://h\u{e4}user.example/api/websocket"), "ws://<host>/api/websocket");
        assert_eq!(redactor().redact("GET /api/hassio_ingress/Zm9vYmFyYmF6cXV4/ 200"), "GET /api/hassio_ingress/<token>/ 200");
        assert_eq!(redactor().redact("image /api/image/serve/3f2a9b8c7d6e5f4a3b2c1d0e9f8a7b6c/512x512"), "image /api/image/serve/3f2a9b8c7d6e5f4a3b2c1d0e9f8a7b6c/512x512");
        assert_eq!(redactor().redact("https://x.example/api/image/serve/3f2a9b8c7d6e5f4a3b2c1d0e9f8a7b6c/512x512"), "https://<host>/api/image/serve/<token>/512x512");
    }

    #[test]
    fn generic_addresses_are_replaced_but_versions_loopback_and_masks_are_kept() {
        let redactor = redactor();
        assert_eq!(redactor.redact("from 203.0.113.9:4455 to 198.51.100.200"), "from <ipv4>:4455 to <ipv4>");
        let version = format!("version {} and 6.18.0", (1..=5).map(|part| part.to_string()).collect::<Vec<_>>().join("."));
        assert_eq!(redactor.redact(&version), version);
        let kept = format!("127.0.0.1 0.0.0.0 {}.0 ::1 ::", ["255"; 3].join("."));
        assert_eq!(redactor.redact(&kept), kept);
        assert_eq!(redactor.redact("peer [2001:db8::99]:6053 and fe80::1%wlan0 and ::ffff:203.0.113.9"), "peer [<ipv6>]:6053 and <ipv6> and <ipv6>");
        assert_eq!(redactor.redact("bluer::Error and std::io::Error at 02:12:33"), "bluer::Error and std::io::Error at 02:12:33");
        assert_eq!(redactor.redact("leading 203.0.113.009"), "leading <ipv4>");
    }

    #[test]
    fn generic_macs_and_fingerprints_are_replaced() {
        let redactor = redactor();
        assert_eq!(redactor.redact("device 0e:00:00:00:12:34 and 0E-00-00-00-12-35"), "device <mac> and <mac>");
        assert_eq!(redactor.redact("dev_0E_00_00_00_12_36 and 0e00.0000.1237"), "dev_<mac> and <mac>");
        let unset = format!("broadcast ff:ff:ff:ff:ff:ff and {}", ["00"; 6].join(":"));
        assert_eq!(redactor.redact(&unset), unset);
        assert_eq!(redactor.redact("key SHA256:AbCdEfGhIjKlMnOpQrStUvWxYz0123456789+/AbCdE from"), "key SHA256:<fingerprint> from");
        assert_eq!(redactor.redact("md5 0e:11:22:33:44:55:66:77:88:99:aa:bb:cc:dd:ee:ff"), "md5 <fingerprint>");
    }

    #[test]
    fn tokens_and_named_secrets_are_replaced() {
        let redactor = redactor();
        let refresh = "ab".repeat(64);
        assert_eq!(redactor.redact(&format!("refresh {refresh}")), "refresh <hex>");
        assert_eq!(redactor.redact(&format!("sha256 {}", "cd".repeat(32))), format!("sha256 {}", "cd".repeat(32)));
        assert_eq!(redactor.redact("boot 1a2b3c4d up"), "boot 1a2b3c4d up");
        assert_eq!(redactor.redact("Authorization: Bearer abc.def-ghi"), "Authorization: <secret>");
        assert_eq!(redactor.redact("sent bearer abc.def-ghi"), "sent bearer <token>");
        assert_eq!(redactor.redact("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.abc_DEF-123 end"), "jwt <jwt> end");
        assert_eq!(redactor.redact("password=hunter2 api_key: zzz, Secret = s3"), "password=<secret> api_key: <secret>, Secret = <secret>");
        assert_eq!(redactor.redact(r#"{"refresh_token": "r1", "access_token":"a1", "token_type": "Bearer"}"#), r#"{"refresh_token": "<secret>", "access_token":"<secret>", "token_type": "Bearer"}"#);
        assert_eq!(redactor.redact("pairing: Zz9Zz9Zz9Zz9Zz9Zz psk='p w'"), "pairing: <secret> psk='<secret>'");
        assert_eq!(redactor.redact("exit code: 1 status_code=500 code=0123456789abcdef"), "exit code: 1 status_code=500 code=<secret>");
        assert_eq!(redactor.redact("monkey=banana keyboard: us keys: 3"), "monkey=banana keyboard: us keys: 3");
    }

    #[test]
    fn a_value_cut_off_at_the_end_of_a_line_counts() {
        let redactor = redactor();
        let canaries = [
            ("", "06:1a:2b:3c:4d:5e".to_string()),
            ("", "061a2b3c4d5e".to_string()),
            ("dev_", "0A_11_22_33_44_55".to_string()),
            ("", "192.0.2.17".to_string()),
            ("", "2001:db8:5::17".to_string()),
            ("", String::from_utf8_lossy(SSID).into_owned()),
            ("", CID.to_string()),
            ("", HOST.to_string()),
            ("", API_KEY_TEXT.to_string()),
            ("", PAIRING.to_string()),
            ("", PSK.to_string()),
            ("", node_name()),
        ];
        for (lead, canary) in &canaries {
            let address = canary.parse::<IpAddr>().is_ok();
            let hex_only = canary.bytes().all(|byte| byte.is_ascii_hexdigit());
            let device = canary.starts_with("wallview");
            for cut in SHORT_CUT..=canary.len() {
                if !canary.is_char_boundary(cut) {
                    continue;
                }
                let part = &canary[..cut];
                if (address && !part.contains(['.', ':'])) || (hex_only && cut < LONG_CUT) || (device && cut < DEVICE_CUT) {
                    continue;
                }
                let output = redactor.redact(&format!("value {lead}{part}\nnext line"));
                let first = output.split('\n').next().unwrap();
                assert!(!first.ends_with(part) && first.ends_with('>'), "cut {cut} of {canary:?} left {first:?}");
            }
        }
    }

    #[test]
    fn no_partial_canary_survives_a_cut_inside_a_longer_line() {
        let redactor = redactor();
        let line = format!("wlan0 connected to 02:5a:6b:aa:bb:cc ssid {} ip 192.0.2.17 host {HOST}", String::from_utf8_lossy(SSID));
        for cut in 0..=line.len() {
            if !line.is_char_boundary(cut) {
                continue;
            }
            let output = redactor.redact(&line[..cut]);
            for forbidden in ["aa:bb", "Home", "2.17", ".example"] {
                assert!(!output.contains(forbidden), "cut {cut}: {output:?}");
            }
        }
    }

    #[test]
    fn entity_ids_with_the_node_suffix_are_replaced() {
        let output = assert_redacted("sensor.wallview_4d5e_uptime esphome.wallview_3c4d5e_diagnostics wallview3c4d5e WallView-4D5E", &["3c4d5e", "4d5e"]);
        assert_eq!(output, "sensor.<device>_uptime esphome.<device>_diagnostics <device> <device>");
    }

    #[test]
    fn generic_values_right_after_a_word_and_a_colon_are_replaced() {
        let redactor = Dictionary::empty();
        assert_eq!(redactor.redact("bssid:0e:00:00:00:12:34 STA:0e-00-00-00-12-35"), "bssid:<mac> STA:<mac>");
        assert_eq!(redactor.redact("src:fe80::1 eth0:fe80::2 host:2001:db8::5"), "src:<ipv6> eth0:<ipv6> host:<ipv6>");
        assert_eq!(redactor.redact("IP 203.0.113.9.443 > 198.51.100.7.55123: Flags"), "IP <ipv4>.443 > <ipv4>.55123: Flags");
        assert_eq!(redactor.redact("from%20203.0.113.9 user%40192.0.2.5 x=%200e:00:00:00:12:34 \\x2f0e:00:00:00:12:35"), "from%20<ipv4> user%40<ipv4> x=%20<mac> \\x2f<mac>");
        let chain = format!("x {}", ["0e"; 10].join(":"));
        assert_eq!(redactor.redact(&chain), chain);
    }

    #[test]
    fn more_secret_forms_are_replaced() {
        let redactor = Dictionary::empty();
        assert_eq!(redactor.redact("--password=hunter2 --api-key=x apiKey: y accessToken=z clientSecret=w PrivateKey: v"), "--password=<secret> --api-key=<secret> apiKey: <secret> accessToken=<secret> clientSecret=<secret> PrivateKey: <secret>");
        assert_eq!(redactor.redact(r#"{\"password\": \"x y\"} {'password': 'q'} "password": "ab\"cd""#), r#"{\"password\": \"<secret>\"} {'password': '<secret>'} "password": "<secret>""#);
        assert_eq!(
            redactor.redact("auth_code=3f2a9b8c7d6e5f4a device_code: AB12CD34 status_code=500 http_status_code=404 code=E42 \"code\":\"unknown_error\" opcode=0x0c03 exit code: 1"),
            "auth_code=<secret> device_code: <secret> status_code=500 http_status_code=404 code=<secret> \"code\":\"unknown_error\" opcode=0x0c03 exit code: 1"
        );
        assert_eq!(
            redactor.redact("\"code\":\"1234\" access_code=12345678 passcode: 123456 otp_code=123456 pin_code=0000 pin=1234 pin: 1234 gpio_pin=17"),
            "\"code\":\"<secret>\" access_code=<secret> passcode: <secret> otp_code=<secret> pin_code=<secret> pin=<secret> pin: <secret> gpio_pin=17"
        );
        assert_eq!(redactor.redact("spin: 1200 user_pin=4321"), "spin: 1200 user_pin=<secret>");
        assert_eq!(redactor.redact("\"password\": \"abc\\"), "\"password\": \"<secret>");
        assert_eq!(redactor.redact("self._password=x __Secure-token=y password2=z wep_key0=w --password hunter2 -key abc --verbose"), "self._password=<secret> __Secure-token=<secret> password2=<secret> wep_key0=<secret> --password <secret> -key <secret> --verbose");
        assert_eq!(redactor.redact("cut \"refresh_token\": \"abab12\nnext password='hun\nend"), "cut \"refresh_token\": \"<secret>\nnext password='<secret>\nend");
        assert_eq!(redactor.redact("token=<jwt> key: <hex>"), "token=<jwt> key: <hex>");
    }

    #[test]
    fn a_value_split_over_two_lines_and_cut_tokens_are_replaced() {
        let redactor = redactor();
        assert_eq!(redactor.redact("secret Pa1r1ngS3\ncretXYZ next"), "secret <secret>\n<secret> next");
        assert_eq!(redactor.redact("blob xYZ061a2b3c"), "blob xYZ<mac>");
        let refresh = "ab".repeat(24);
        assert_eq!(redactor.redact(&format!("token {refresh}\nok")), "token <hex>\nok");
        assert_eq!(redactor.redact(&format!("sha {}", "cd".repeat(32))), format!("sha {}", "cd".repeat(32)));
        assert_eq!(redactor.redact("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIi"), "jwt <jwt>");
    }

    #[test]
    fn more_ssid_forms_and_edge_cases_are_replaced() {
        let values = Values { ssids: vec![b"Caf\xc3\xa9 \"x\\y".to_vec(), b"___".to_vec(), b"<ip>Net".to_vec()], ..Values::default() };
        let redactor = Dictionary::from_values(&values);
        assert_eq!(redactor.redact(r#"json "Café \"x\\y" debug "Café \"x\\y""#), r#"json "<ssid>" debug "<ssid>""#);
        assert_eq!(redactor.redact("joined ___ and <ip>Net"), "joined <ssid> and <ssid>");
    }

    #[test]
    fn control_characters_cannot_hide_a_value() {
        let redactor = redactor();
        assert_eq!(clean(&redactor.redact(&strip("pairing Pa1r1ngS3cret\u{7f}XYZ\u{202e}")), 100), "pairing <secret>");
        assert_eq!(strip("a\tb\r\nc\u{feff}d\u{2028}e"), "a b\ncde");
    }

    #[test]
    fn values_merge_keep_and_survive_a_restart() {
        let mut known = values();
        let mut later = Values { addresses: vec!["198.51.100.99".parse().unwrap()], ..Values::default() };
        later.device_mac = None;
        known.merge(&later);
        assert_eq!(known.device_mac, Some(WIFI_MAC));
        assert!(known.addresses.contains(&"192.0.2.17".parse().unwrap()));
        assert!(known.addresses.contains(&"198.51.100.99".parse().unwrap()));
        assert_eq!(Values::deserialize(&known.serialize()), known);
        let mut many = Values::default();
        for index in 0..100u8 {
            many.merge(&Values { macs: vec![[0x02, 0, 0, 0, 0, index]], ..Values::default() });
        }
        assert_eq!(many.macs.len(), MAX_PER_KIND);
        assert_eq!(many.macs.last(), Some(&[0x02, 0, 0, 0, 0, 99]));
    }

    #[test]
    fn a_host_in_wrapped_base64_is_replaced_on_both_lines() {
        let blob = base64::engine::general_purpose::STANDARD.encode(format!("{{\"hassUrl\":\"https://{HOST}:8123\"}}"));
        let forms = base64_forms(HOST.as_bytes());
        let redactor = redactor();
        for column in 1..blob.len() {
            let output = redactor.redact(&format!("{}\n{}", &blob[..column], &blob[column..]));
            for form in &forms {
                for start in 0..=form.len() - LONG_CUT {
                    let window = &form[start..start + LONG_CUT];
                    assert!(output.split('\n').all(|line| !line.contains(window)), "column {column}: {window} in {output:?}");
                }
            }
        }
    }

    #[test]
    fn short_hosts_are_found_inside_base64_at_every_alignment() {
        let values = Values { hosts: vec!["ha.lan".into()], ..Values::default() };
        let redactor = Dictionary::from_values(&values);
        for lead in ["", "x", "xy"] {
            let blob = base64::engine::general_purpose::STANDARD.encode(format!("{lead}ha.lanQQQQ"));
            assert!(redactor.redact(&blob).contains("<host>"), "{lead:?} {blob}");
        }
    }

    #[test]
    fn mqtt_settings_and_public_suffixes() {
        let mut values = Values::default();
        parse_mqtt_config("host=broker.example.org\nport=1883\nusername=panel\npassword=s3cr3t\n", &mut values);
        assert_eq!(values.hosts, vec!["broker.example.org", "example.org"]);
        assert_eq!(values.secrets, vec!["s3cr3t"]);
        let mut values = Values::default();
        parse_mqtt_config("host=2001:db8::5\n", &mut values);
        assert_eq!(values.addresses, vec!["2001:db8::5".parse::<IpAddr>().unwrap()]);
        let mut values = Values::default();
        parse_url_host("https://ha.example.co.uk/", &mut values);
        assert_eq!(values.hosts, vec!["ha.example.co.uk", "example.co.uk"]);
        let mut values = Values::default();
        parse_url_host("https://ha.ab.example:8123/", &mut values);
        assert_eq!(values.hosts, vec!["ha.ab.example", "ab.example"]);
    }

    #[test]
    fn hosts_behind_colour_codes_and_escapes_are_replaced() {
        let redactor = redactor();
        for text in [
            "\u{1b}[1mha.example.org\u{1b}[0m",
            "^[[1;32mha.example.org^[[0m",
            "literal \\nha.example.org",
            "https:\\u002F\\u002Fha.example.org",
            "double %252Fha.example.org",
            "aha.example.org",
        ] {
            let output = redactor.redact(&strip(text));
            assert!(!output.contains("example.org"), "{text:?} gave {output:?}");
        }
        assert_eq!(redactor.redact(&strip("\u{1b}[1m2001:db8:5::17\u{1b}[0m")), "[1m<ip>[0m");
        assert_eq!(Dictionary::empty().redact("\u{1b}[1m2001:db8::99 and [2001:db8:1:2:3:4:5:6]:8123 and 2001:db8:1:2:3:4:5:6:8123"), "\u{1b}[1m<ipv6> and [<ipv6>]:8123 and <ipv6>:8123");
    }

    #[test]
    fn short_hex_values_count_from_three_characters_and_line_starts_need_six() {
        let values = Values { serials: vec!["0xdeadbeef".into()], ssids: vec![b"Home-WiFi".to_vec()], hosts: vec!["ha.example.org".into()], ..Values::default() };
        let redactor = Dictionary::from_values(&values);
        assert_eq!(redactor.redact("serial deadb"), "serial <serial>");
        assert_eq!(redactor.redact("WiFi link lost"), "WiFi link lost");
        assert_eq!(redactor.redact("org.bluez.Error.Failed"), "org.bluez.Error.Failed");
        assert_eq!(redactor.redact("me-WiFi link lost"), "<ssid> link lost");
        let values = Values { ssids: vec![b"Home Network".to_vec()], ..Values::default() };
        assert_eq!(Dictionary::from_values(&values).redact("Networking stack up"), "Networking stack up");
    }

    #[test]
    fn invisible_formatting_characters_are_removed() {
        assert_eq!(strip("a\u{ad}b\u{2060}c\u{fe0f}d\u{e0041}e"), "abcde");
    }

    #[test]
    fn markers_are_never_rewritten() {
        let values = Values { ssids: vec![b"mac".to_vec(), b"host".to_vec()], ..Values::default() };
        let redactor = Dictionary::from_values(&values);
        assert_eq!(redactor.redact("<mac> <host> mac host"), "<mac> <host> <ssid> <ssid>");
    }

    #[test]
    fn redaction_is_idempotent() {
        let redactor = redactor();
        let input = format!("GET https://{HOST}:8123/x?y=1 from 192.0.2.17 mac 06:1a:2b:3c:4d:5e password=x");
        let once = redactor.redact(&input);
        assert_eq!(redactor.redact(&once), once);
    }

    #[test]
    fn cleans_control_characters_and_cuts_on_a_character_boundary() {
        assert_eq!(clean("a\tb\nc\u{1}d\u{7f}e\u{202e}f\u{85}g", 100), "a b cdefg");
        assert_eq!(clean("žžž", 5), "žž");
        assert_eq!(clean("žžž", 6), "žžž");
        assert_eq!(clean("", 0), "");
    }

    #[test]
    fn parses_the_network_sources() {
        let mut values = Values::default();
        parse_network_config(
            "ctrl_interface=/run/wpa_supplicant\nnetwork={\n\tssid=49454545\n\tpsk=\"password\"\n\tbssid=02:5a:6b:aa:bb:cc\n}\nnetwork={\n\tssid=\"Other\"\n\tpsk=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n}\n",
            &mut values,
        );
        assert_eq!(values.ssids, vec![b"IEEE".to_vec(), b"Other".to_vec()]);
        assert!(values.secrets.contains(&"password".to_string()));
        assert!(values.secrets.contains(&"f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e".to_string()));
        assert!(values.secrets.contains(&"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string()));
        assert_eq!(values.macs, vec![BSSID]);

        let mut values = Values::default();
        parse_iw_link("Connected to 02:5a:6b:aa:bb:cc (on wlan0)\n\tSSID: My\\x20Net\\x5c\n\tfreq: 2412\n", &mut values);
        assert_eq!(values.macs, vec![BSSID]);
        assert_eq!(values.ssids, vec![b"My Net\\".to_vec()]);

        let mut values = Values::default();
        parse_url_host("https://user@ha.lan.example.org:8123/dashboard", &mut values);
        assert_eq!(values.hosts, vec!["ha.lan.example.org", "lan.example.org", "example.org"]);
        parse_url_host("http://[2001:db8::5]:8123", &mut values);
        parse_url_host("http://192.0.2.10:8123/", &mut values);
        assert_eq!(values.addresses, vec!["2001:db8::5".parse::<IpAddr>().unwrap(), "192.0.2.10".parse().unwrap()]);

        let mut values = Values::default();
        parse_resolv("# generated\nsearch lan example.net.\nnameserver 192.0.2.1\nnameserver fe80::1%wlan0\n", &mut values);
        assert_eq!(values.domains, vec!["example.net"]);
        assert_eq!(values.addresses.len(), 2);

        let mut values = Values::default();
        parse_ip_addresses("1: lo    inet 127.0.0.1/8 scope host lo\n3: wlan0    inet 192.0.2.17/24 brd 192.0.2.255 scope global wlan0\n3: wlan0    inet6 fe80::41a:2bff:fe3c:4d5e/64 scope link\n", &mut values);
        assert_eq!(values.addresses, vec!["192.0.2.17".parse::<IpAddr>().unwrap(), "fe80::41a:2bff:fe3c:4d5e".parse().unwrap()]);

        let mut values = Values::default();
        parse_routes(
            "Iface\tDestination\tGateway \tFlags\nwlan0\t00000000\t010200C0\t0003\n",
            "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000400 00000001 00000000 00000003 wlan0\n",
            &mut values,
        );
        assert_eq!(values.addresses, vec!["192.0.2.1".parse::<IpAddr>().unwrap(), "fe80::1".parse().unwrap()]);
        assert_eq!(parse_mac("0A:11:22:33:44:55"), Some(BLUETOOTH_MAC));
        assert_eq!(parse_mac(&["00"; 6].join(":")), None);
    }

    #[test]
    fn an_empty_dictionary_still_applies_the_generic_rules() {
        assert_eq!(Dictionary::empty().redact("ip 203.0.113.9 mac 0e:00:00:00:12:34"), "ip <ipv4> mac <mac>");
    }
}
