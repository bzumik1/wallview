use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use crate::clock;
use crate::redact;

pub const DETAIL_LIMIT: usize = 240;
const MAX_FILE: u64 = 4096;
const MAX_NAME: usize = 80;
const MAX_KIND: usize = 40;
const SEQUENCE_FILE: &str = "/run/wallview/log-state/seq";
pub const SENT_PREFIX: &str = "sent_";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

impl Severity {
    pub fn parse(text: &str) -> Severity {
        match text.trim() {
            "info" => Severity::Info,
            "critical" => Severity::Critical,
            _ => Severity::Warning,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Critical => "critical",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub name: String,
    pub kind: String,
    pub severity: Severity,
    pub boot: String,
    pub seq: String,
    pub up: Option<f64>,
    pub utc: Option<i64>,
    pub detail: String,
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && !name.starts_with('.') && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

pub fn clean_kind(text: &str) -> String {
    let kind: String = text
        .trim()
        .chars()
        .take(MAX_KIND)
        .map(|character| character.to_ascii_lowercase())
        .map(|character| if character.is_ascii_alphanumeric() || character == '_' { character } else { '_' })
        .collect();
    if kind.is_empty() {
        "unknown".to_string()
    } else {
        kind
    }
}

fn clean_word(text: &str) -> String {
    text.trim().chars().take(32).filter(|character| character.is_ascii_alphanumeric()).collect()
}

pub fn parse(name: &str, bytes: &[u8]) -> Event {
    let text = String::from_utf8_lossy(bytes);
    let mut event = Event {
        name: name.to_string(),
        kind: "unknown".to_string(),
        severity: Severity::Warning,
        boot: String::new(),
        seq: String::new(),
        up: None,
        utc: None,
        detail: String::new(),
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "kind" => event.kind = clean_kind(value),
            "severity" => event.severity = Severity::parse(value),
            "boot" => event.boot = clean_word(value).to_ascii_lowercase(),
            "seq" => event.seq = clean_word(value).chars().filter(char::is_ascii_digit).collect(),
            "up" => event.up = value.trim().parse::<f64>().ok().filter(|up| up.is_finite() && *up >= 0.0),
            "utc" => event.utc = clock::parse(value),
            "detail" => event.detail = redact::clean(value, DETAIL_LIMIT),
            _ => {}
        }
    }
    event
}

pub fn list(directory: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| valid_name(name))
        .collect()
}

pub fn read(directory: &Path, name: &str) -> Option<Event> {
    let mut bytes = Vec::new();
    fs::File::open(directory.join(name)).ok()?.take(MAX_FILE).read_to_end(&mut bytes).ok()?;
    Some(parse(name, &bytes))
}

pub fn deliver(directory: &Path, name: &str) -> io::Result<()> {
    let delivered = directory.join("delivered");
    if !delivered.is_dir() {
        fs::DirBuilder::new().mode(0o700).create(&delivered)?;
    }
    fs::rename(directory.join(name), delivered.join(name))
}

pub fn sent_value(text: &str) -> String {
    let value: String = text.chars().filter(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | ':' | '+' | '-')).take(MAX_NAME).collect();
    if value.is_empty() {
        "-".to_string()
    } else {
        value
    }
}

pub fn with_sent(content: &str, sent: &[(&str, String)]) -> String {
    let mut lines: Vec<String> = content.lines().filter(|line| !line.starts_with(SENT_PREFIX)).map(str::to_string).collect();
    let at = lines.iter().position(|line| line.starts_with("detail=")).unwrap_or(lines.len());
    let added = sent.iter().map(|(key, value)| format!("{SENT_PREFIX}{key}={}", sent_value(value)));
    lines.splice(at..at, added);
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn rewrite_sent(directory: &Path, name: &str, sent: &[(&str, String)]) -> io::Result<()> {
    let path = directory.join(name);
    let mut bytes = Vec::new();
    fs::File::open(&path)?.take(MAX_FILE).read_to_end(&mut bytes)?;
    let content = with_sent(&String::from_utf8_lossy(&bytes), sent);
    let temporary = directory.join(format!(".{name}.sent"));
    let _ = fs::remove_file(&temporary);
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
    let written = file.write_all(content.as_bytes());
    drop(file);
    if let Err(error) = written.and_then(|_| fs::rename(&temporary, &path)) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

pub fn deliver_sent(directory: &Path, name: &str, sent: &[(&str, String)]) -> io::Result<()> {
    if let Err(error) = rewrite_sent(directory, name, sent) {
        if error.kind() == io::ErrorKind::NotFound {
            return Err(error);
        }
        crate::log_notice!("cannot note the delivery in incident {name}: {error}");
    }
    deliver(directory, name)
}

pub fn format(kind: &str, severity: Severity, boot: &str, seq: &str, up: f64, utc: Option<i64>, detail: &str) -> String {
    let seq = if seq.is_empty() { "-" } else { seq };
    let utc = utc.map(clock::format_compact).unwrap_or_else(|| "-".to_string());
    format!(
        "kind={}\nseverity={}\nboot={boot}\nseq={seq}\nup={up:.2}\nutc={utc}\ndetail={}\n",
        clean_kind(kind),
        severity.label(),
        redact::clean(detail, DETAIL_LIMIT)
    )
}

pub fn current_seq() -> String {
    fs::read_to_string(SEQUENCE_FILE).map(|text| text.trim().chars().filter(char::is_ascii_digit).collect()).unwrap_or_default()
}

pub fn write(directory: &Path, kind: &str, severity: Severity, detail: &str) -> io::Result<String> {
    if !directory.is_dir() {
        fs::DirBuilder::new().mode(0o700).recursive(true).create(directory)?;
    }
    let boot = clock::boot_id().unwrap_or_else(|| "00000000".to_string());
    let up = clock::uptime();
    let utc = clock::real_now();
    let content = format(kind, severity, &boot, &current_seq(), up, utc, detail);
    let centiseconds = (up * 100.0) as u64;
    for step in 0..100 {
        let name = format!("{boot}-{:010}-{}", centiseconds + step, std::process::id());
        if directory.join(&name).exists() {
            continue;
        }
        let temporary = directory.join(format!(".{name}"));
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)?;
        file.write_all(content.as_bytes())?;
        drop(file);
        fs::rename(&temporary, directory.join(&name))?;
        return Ok(name);
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free spool name"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::incidents::temporary_directory;

    #[test]
    fn parses_a_spool_file_lossily() {
        let event = parse(
            "1a2b3c4d-12345-678",
            b"kind=network_recovery\nseverity=warning\nboot=1A2B3C4D\nseq=42\nup=123.45\nutc=2026-12-02T00:34:56Z\ndetail=wpa_supplicant restarted \xff\x01 ok\nextra=ignored\n",
        );
        assert_eq!(event.kind, "network_recovery");
        assert_eq!(event.severity, Severity::Warning);
        assert_eq!(event.boot, "1a2b3c4d");
        assert_eq!(event.seq, "42");
        assert_eq!(event.up, Some(123.45));
        assert_eq!(event.utc, Some(1_796_171_696));
        assert_eq!(event.detail, "wpa_supplicant restarted \u{fffd} ok");
    }

    #[test]
    fn missing_or_invalid_fields_get_safe_values() {
        let event = parse("x", b"kind=Kernel Crash!\nseverity=bogus\nseq=-\nup=-1\nutc=-\n");
        assert_eq!(event.kind, "kernel_crash_");
        assert_eq!(event.severity, Severity::Warning);
        assert_eq!(event.seq, "");
        assert_eq!(event.up, None);
        assert_eq!(event.utc, None);
        assert_eq!(event.detail, "");
        assert_eq!(parse("x", b"").kind, "unknown");
        assert_eq!(parse("x", b"severity=critical\nseverity=info").severity, Severity::Info);
        let long = format!("detail={}", "ž".repeat(200));
        let detail = parse("x", long.as_bytes()).detail;
        assert!(detail.len() <= DETAIL_LIMIT && detail.len() >= DETAIL_LIMIT - 1);
    }

    #[test]
    fn accepts_only_plain_names() {
        assert!(valid_name("1a2b3c4d-12345-678"));
        for name in ["", ".1a2b3c4d-1-2", "../x", "a b", "a/b", &"x".repeat(81)] {
            assert!(!valid_name(name), "{name}");
        }
    }

    #[test]
    fn writes_lists_reads_and_delivers() {
        let directory = temporary_directory("spool");
        let name = write(&directory, "out_of_memory", Severity::Warning, "killed cog (1234)\nsecond line").unwrap();
        let parts: Vec<&str> = name.split('-').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[1].len(), 10);
        assert!(parts[1].bytes().all(|byte| byte.is_ascii_digit()));
        assert_eq!(parts[2], std::process::id().to_string());
        fs::write(directory.join(".1a2b3c4d-1-1"), "kind=x").unwrap();
        fs::create_dir_all(directory.join("delivered")).unwrap();
        assert_eq!(list(&directory), vec![name.clone()]);
        let event = read(&directory, &name).unwrap();
        assert_eq!(event.kind, "out_of_memory");
        assert_eq!(event.detail, "killed cog (1234) second line");
        assert!(event.up.is_some());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(directory.join(&name)).unwrap().permissions().mode() & 0o777, 0o600);
        deliver(&directory, &name).unwrap();
        assert!(list(&directory).is_empty());
        assert!(directory.join("delivered").join(&name).exists());
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn notes_the_delivery_before_the_detail_line() {
        let content = "kind=browser_recovery\nseverity=warning\nboot=1a2b3c4d\nseq=9\nup=1.00\nutc=-\nsent_id=old\ndetail=crash reload 2\n";
        let sent = [("id", "1a2b3c4d-300-9".to_string()), ("count", "3".to_string()), ("first_utc", "".to_string()), ("bad", "a b\nc=d".to_string())];
        assert_eq!(
            with_sent(content, &sent),
            "kind=browser_recovery\nseverity=warning\nboot=1a2b3c4d\nseq=9\nup=1.00\nutc=-\nsent_id=1a2b3c4d-300-9\nsent_count=3\nsent_first_utc=-\nsent_bad=abcd\ndetail=crash reload 2\n"
        );
        assert_eq!(with_sent("kind=x", &[("id", "y".to_string())]), "kind=x\nsent_id=y\n");
        let directory = temporary_directory("spool-sent");
        fs::write(directory.join("1a2b3c4d-1-1"), content).unwrap();
        deliver_sent(&directory, "1a2b3c4d-1-1", &[("id", "1a2b3c4d-1-1".to_string())]).unwrap();
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        let moved = fs::read_to_string(directory.join("delivered").join("1a2b3c4d-1-1")).unwrap();
        assert!(moved.contains("sent_id=1a2b3c4d-1-1\ndetail=crash reload 2\n"));
        assert!(!moved.contains("sent_id=old"));
        assert_eq!(deliver_sent(&directory, "missing", &[]).unwrap_err().kind(), io::ErrorKind::NotFound);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn formats_like_wallview_event() {
        assert_eq!(
            format("storage_problem", Severity::Critical, "1a2b3c4d", "", 12.0, None, "a\u{1}b"),
            "kind=storage_problem\nseverity=critical\nboot=1a2b3c4d\nseq=-\nup=12.00\nutc=-\ndetail=ab\n"
        );
        assert!(format("x", Severity::Info, "1a2b3c4d", "7", 1.5, Some(1_796_171_696), "").contains("seq=7\nup=1.50\nutc=2026-12-02T00:34:56Z\n"));
    }
}
