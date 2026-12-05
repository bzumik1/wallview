use std::cmp::Ordering;
use std::net::{Ipv4Addr, Ipv6Addr};

use serde_json::Value;

use crate::versions;

pub const NOTES_LIMIT: usize = 4096;
pub const SOURCE_LIMIT: usize = 255;
const TITLE_LIMIT: usize = 120;
const FORMAT: u64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Beta,
    Dev,
}

impl Channel {
    pub const ALL: [Channel; 3] = [Channel::Stable, Channel::Beta, Channel::Dev];

    pub fn label(self) -> &'static str {
        match self {
            Channel::Stable => "Stable",
            Channel::Beta => "Beta",
            Channel::Dev => "Dev",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
            Channel::Dev => "dev",
        }
    }

    pub fn from_label(label: &str) -> Option<Channel> {
        Channel::ALL.into_iter().find(|channel| channel.label() == label)
    }

    pub fn from_name(name: &str) -> Option<Channel> {
        Channel::ALL.into_iter().find(|channel| channel.name() == name)
    }

    pub fn offered(development: bool) -> Vec<Channel> {
        Channel::ALL.into_iter().filter(|channel| development || *channel != Channel::Dev).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub version: String,
    pub min_version: Option<String>,
    pub bundle: String,
    pub size: u64,
    pub sha256: String,
    pub title: String,
    pub release_url: String,
    pub notes: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hold {
    pub version: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Offered,
    UpToDate,
    Refused(String),
}

fn valid_version(version: &str) -> bool {
    versions::compare(version, version).is_some()
}

fn truncate(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn text<'a>(file: &'a Value, name: &str) -> Result<&'a str, String> {
    file.get(name).and_then(Value::as_str).filter(|value| !value.is_empty()).ok_or_else(|| format!("the channel file has no {name}"))
}

fn optional_text<'a>(file: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    match file.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(format!("the channel file's {name} is not text")),
    }
}

pub fn parse(body: &str, channel: Channel) -> Result<Offer, String> {
    let file: Value = serde_json::from_str(body).map_err(|_| "the channel file is not valid JSON".to_string())?;
    if file.get("format").and_then(Value::as_u64) != Some(FORMAT) {
        return Err("the channel file has an unknown format".into());
    }
    if text(&file, "channel")? != channel.name() {
        return Err(format!("the channel file is not for the {} channel", channel.label()));
    }
    let version = text(&file, "version")?;
    if !valid_version(version) {
        return Err("the channel file's version is not a WallView version".into());
    }
    let min_version = optional_text(&file, "min_version")?.filter(|value| !value.is_empty());
    if min_version.is_some_and(|value| !valid_version(value)) {
        return Err("the channel file's minimum version is not a WallView version".into());
    }
    let sha256 = text(&file, "sha256")?;
    if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
        return Err("the channel file's sha256 is not a SHA-256".into());
    }
    let size = file.get("size").and_then(Value::as_u64).filter(|size| *size > 0).ok_or("the channel file has no size")?;
    let release_url = optional_text(&file, "release_url")?.filter(|url| url.starts_with("https://") && url.len() <= SOURCE_LIMIT).unwrap_or_default();
    Ok(Offer {
        version: version.into(),
        min_version: min_version.map(String::from),
        bundle: text(&file, "bundle")?.into(),
        size,
        sha256: sha256.into(),
        title: truncate(optional_text(&file, "title")?.unwrap_or_default(), TITLE_LIMIT).into(),
        release_url: release_url.into(),
        notes: truncate(optional_text(&file, "notes")?.unwrap_or_default(), NOTES_LIMIT).into(),
    })
}

pub fn parse_hold(text: &str) -> Option<Hold> {
    let field = |name: &str| {
        text.lines().filter_map(|line| line.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| value.trim().to_string())
    };
    let version = field("version").filter(|version| valid_version(version))?;
    Some(Hold { version, reason: field("reason").unwrap_or_default() })
}

pub fn judge(current: Option<&str>, offer: &Offer, hold: Option<&Hold>, channel: Channel) -> Verdict {
    let Some(current) = current else {
        return Verdict::Refused("The running version is unknown, so no update is offered.".into());
    };
    match versions::compare(&offer.version, current) {
        None => return Verdict::Refused(format!("The running version {current} cannot be compared, so no update is offered.")),
        Some(Ordering::Equal) => return Verdict::UpToDate,
        Some(Ordering::Less) => {
            return Verdict::Refused(format!(
                "The {} channel offers {}, which is older than the running {current}. WallView does not downgrade.",
                channel.label(),
                offer.version
            ))
        }
        Some(Ordering::Greater) => {}
    }
    if let Some(minimum) = &offer.min_version {
        if versions::compare(current, minimum) == Some(Ordering::Less) {
            return Verdict::Refused(format!("{} needs at least {minimum} to be running; this panel runs {current}.", offer.version));
        }
    }
    if let Some(hold) = hold.filter(|hold| versions::compare(&hold.version, &offer.version) == Some(Ordering::Equal)) {
        let reason = if hold.reason.is_empty() { String::new() } else { format!(": {}", hold.reason) };
        return Verdict::Refused(format!("{} is held on this panel{reason}. Press Check for updates to offer it again.", offer.version));
    }
    Verdict::Offered
}

fn valid_host(host: &str) -> bool {
    if let Some(literal) = host.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        return literal.parse::<Ipv6Addr>().is_ok();
    }
    if host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    let labels_valid = name.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    });
    let numeric = name.rsplit('.').next().is_some_and(|label| label.bytes().all(|byte| byte.is_ascii_digit()));
    !name.is_empty() && name.len() <= 253 && labels_valid && !numeric && !name.to_ascii_lowercase().ends_with(".local")
}

fn split_port(authority: &str) -> Option<&str> {
    let (host, port) = match authority.rfind(':') {
        Some(colon) if !authority[colon..].contains(']') => (&authority[..colon], Some(&authority[colon + 1..])),
        _ => (authority, None),
    };
    if let Some(port) = port {
        port.parse::<u16>().ok().filter(|port| *port > 0)?;
    }
    Some(host)
}

pub fn normalize_source(source: &str) -> Result<String, String> {
    let source = source.trim().trim_end_matches('/');
    if source.len() > SOURCE_LIMIT {
        return Err(format!("the update source URL is longer than {SOURCE_LIMIT} characters"));
    }
    let rest = source
        .strip_prefix("https://")
        .or_else(|| source.strip_prefix("http://"))
        .ok_or("the update source URL must start with https:// or http://")?;
    if !source.bytes().all(|byte| byte.is_ascii_graphic()) || source.contains(['?', '#', '@', '\\']) {
        return Err("the update source URL may not contain spaces, ?, #, @ or \\".into());
    }
    let authority = rest.split('/').next().unwrap_or_default();
    match split_port(authority) {
        Some(host) if valid_host(host) => Ok(source.to_string()),
        _ => Err("the update source URL needs an IP address or a DNS name (not .local) as its host".into()),
    }
}

pub fn scheme(source: &str) -> &'static str {
    if source.starts_with("http://") {
        "http"
    } else {
        "https"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn file(channel: &str, version: &str, min_version: Value) -> String {
        serde_json::json!({
            "format": 1, "channel": channel, "version": version, "min_version": min_version,
            "bundle": "https://github.com/bzumik1/wallview/releases/download/v2026.12.1/wallview-2026.12.1.raucb",
            "size": 170000000, "sha256": SHA, "title": "WallView OS 2026.12.1",
            "release_url": "https://github.com/bzumik1/wallview/releases/tag/v2026.12.1",
            "notes": "Fixes.", "published": "2026-12-04T10:00:00Z"
        })
        .to_string()
    }

    fn offer(version: &str, min_version: Option<&str>) -> Offer {
        let mut offer = parse(&file("stable", version, serde_json::json!(min_version)), Channel::Stable).unwrap();
        offer.min_version = min_version.map(String::from);
        offer
    }

    #[test]
    fn parses_the_channel_file_of_step_6() {
        let offer = parse(&file("stable", "2026.12.1", serde_json::json!("2026.12.1.dev0")), Channel::Stable).unwrap();
        assert_eq!(offer.version, "2026.12.1");
        assert_eq!(offer.min_version.as_deref(), Some("2026.12.1.dev0"));
        assert_eq!(offer.size, 170000000);
        assert_eq!(offer.title, "WallView OS 2026.12.1");
        assert_eq!(offer.release_url, "https://github.com/bzumik1/wallview/releases/tag/v2026.12.1");
        assert_eq!(offer.notes, "Fixes.");
        let dev = parse(&file("dev", "2026.12.1.dev3", Value::Null), Channel::Dev).unwrap();
        assert_eq!(dev.min_version, None);
    }

    #[test]
    fn rejects_channel_files_it_cannot_trust() {
        assert!(parse("<html>", Channel::Stable).is_err());
        assert!(parse(&file("beta", "2026.12.1", Value::Null), Channel::Stable).is_err());
        assert!(parse(&file("stable", "2026.12", Value::Null), Channel::Stable).is_err());
        assert!(parse(&file("stable", "2026.12.1", serde_json::json!("latest")), Channel::Stable).is_err());
        let mut value: Value = serde_json::from_str(&file("stable", "2026.12.1", Value::Null)).unwrap();
        value["format"] = serde_json::json!(2);
        assert!(parse(&value.to_string(), Channel::Stable).is_err());
        let mut value: Value = serde_json::from_str(&file("stable", "2026.12.1", Value::Null)).unwrap();
        value["sha256"] = serde_json::json!(SHA.to_uppercase());
        assert!(parse(&value.to_string(), Channel::Stable).is_err());
        let mut value: Value = serde_json::from_str(&file("stable", "2026.12.1", Value::Null)).unwrap();
        value["size"] = serde_json::json!(0);
        assert!(parse(&value.to_string(), Channel::Stable).is_err());
        let mut value: Value = serde_json::from_str(&file("stable", "2026.12.1", Value::Null)).unwrap();
        value.as_object_mut().unwrap().remove("bundle");
        assert!(parse(&value.to_string(), Channel::Stable).is_err());
    }

    #[test]
    fn caps_notes_and_keeps_only_https_release_urls() {
        let mut value: Value = serde_json::from_str(&file("stable", "2026.12.1", Value::Null)).unwrap();
        value["notes"] = serde_json::json!("é".repeat(3000));
        value["release_url"] = serde_json::json!("http://example.com/release");
        let offer = parse(&value.to_string(), Channel::Stable).unwrap();
        assert_eq!(offer.notes.len(), NOTES_LIMIT);
        assert_eq!(offer.release_url, "");
        value["release_url"] = serde_json::json!("javascript:alert(1)");
        assert_eq!(parse(&value.to_string(), Channel::Stable).unwrap().release_url, "");
    }

    #[test]
    fn offers_only_a_version_it_would_accept() {
        let stable = Channel::Stable;
        assert_eq!(judge(Some("2026.12.0"), &offer("2026.12.1", None), None, stable), Verdict::Offered);
        assert_eq!(judge(Some("2026.12.1.dev3"), &offer("2026.12.1", None), None, stable), Verdict::Offered);
        assert_eq!(judge(Some("2026.12.1"), &offer("2026.12.1", None), None, stable), Verdict::UpToDate);
        assert!(matches!(judge(Some("2026.12.2b1"), &offer("2026.12.1", None), None, stable), Verdict::Refused(reason) if reason.contains("older")));
        assert!(matches!(judge(None, &offer("2026.12.1", None), None, stable), Verdict::Refused(reason) if reason.contains("unknown")));
        assert!(matches!(judge(Some("2025.02"), &offer("2026.12.1", None), None, stable), Verdict::Refused(_)));
        assert!(matches!(
            judge(Some("2026.12.0"), &offer("2026.12.2", Some("2026.12.1")), None, stable),
            Verdict::Refused(reason) if reason.contains("needs at least 2026.12.1")
        ));
        assert_eq!(judge(Some("2026.12.1"), &offer("2026.12.2", Some("2026.12.1")), None, stable), Verdict::Offered);
    }

    #[test]
    fn a_hold_refuses_only_the_held_version() {
        let hold = parse_hold("version=2026.12.1\nreason=it failed its trial on this panel\n").unwrap();
        assert!(matches!(
            judge(Some("2026.12.0"), &offer("2026.12.1", None), Some(&hold), Channel::Stable),
            Verdict::Refused(reason) if reason.contains("held on this panel: it failed its trial")
        ));
        assert_eq!(judge(Some("2026.12.0"), &offer("2026.12.2", None), Some(&hold), Channel::Stable), Verdict::Offered);
        assert_eq!(parse_hold("version=latest\n"), None);
        assert_eq!(parse_hold(""), None);
    }

    #[test]
    fn accepts_only_plain_http_sources_with_an_address_or_dns_name() {
        let base = "https://github.com/bzumik1/wallview/releases/download/channels";
        assert_eq!(normalize_source(base).unwrap(), base);
        assert_eq!(normalize_source(" http://192.0.2.10:8080/wallview/ ").unwrap(), "http://192.0.2.10:8080/wallview");
        assert_eq!(normalize_source("http://[fd00::1]:8000").unwrap(), "http://[fd00::1]:8000");
        assert!(normalize_source("http://nas").is_ok());
        assert!(normalize_source("ftp://example.com").is_err());
        assert!(normalize_source("file:///etc/passwd").is_err());
        assert!(normalize_source("http://homeassistant.local:8123").is_err());
        assert!(normalize_source("https://user:secret@example.com").is_err());
        assert!(normalize_source("https://example.com/a?b").is_err());
        assert!(normalize_source("https://exa mple.com").is_err());
        assert!(normalize_source("https://example.com:0").is_err());
        assert!(normalize_source("https://-bad.example").is_err());
        assert!(normalize_source("https://1.2.3").is_err());
        assert!(normalize_source("https://").is_err());
        assert!(normalize_source(&format!("https://example.com/{}", "a".repeat(SOURCE_LIMIT))).is_err());
        assert_eq!(scheme("http://nas"), "http");
        assert_eq!(scheme(base), "https");
    }

    #[test]
    fn dev_is_a_channel_only_on_development_images() {
        assert_eq!(Channel::offered(false), vec![Channel::Stable, Channel::Beta]);
        assert_eq!(Channel::offered(true), vec![Channel::Stable, Channel::Beta, Channel::Dev]);
        assert_eq!(Channel::from_label("Beta"), Some(Channel::Beta));
        assert_eq!(Channel::from_name("dev"), Some(Channel::Dev));
    }
}
