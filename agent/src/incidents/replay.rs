use std::collections::{HashMap, HashSet};

use super::merge::{Incident, Occurrence};
use super::spool::{self, Severity};
use super::{event_data, Now};
use crate::clock;
use crate::redact;

pub const WINDOW: i64 = 86_400;
const AHEAD: i64 = 300;

#[derive(Clone, Debug, PartialEq)]
pub enum Delivered {
    At { boot: String, up: Option<f64>, utc: Option<i64> },
    ThisBoot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub fields: HashMap<String, String>,
    pub detail: String,
    pub delivered: Delivered,
}

fn number(text: Option<&String>) -> Option<f64> {
    text?.trim().parse::<f64>().ok().filter(|value| value.is_finite() && *value >= 0.0)
}

fn time(text: Option<&String>) -> Option<i64> {
    clock::parse(text?)
}

pub fn parse_history_line(line: &str) -> Option<Entry> {
    let (head, tail) = line.rsplit_once(" delivered_boot=")?;
    let mut tail_words = tail.split_whitespace();
    let delivered_boot = tail_words.next().unwrap_or_default().to_ascii_lowercase();
    let tail_fields: HashMap<&str, &str> = tail_words.filter_map(|word| word.split_once('=')).collect();
    let id = tail_fields.get("id").copied().unwrap_or_default().to_string();
    if !spool::valid_name(&id) {
        return None;
    }
    let (front, detail) = match head.strip_prefix("detail=") {
        Some(detail) => ("", detail),
        None => match head.find(" detail=") {
            Some(index) => (&head[..index], &head[index + " detail=".len()..]),
            None => (head, ""),
        },
    };
    let fields = front.split_whitespace().filter_map(|word| word.split_once('=')).map(|(key, value)| (key.to_string(), value.to_string())).collect();
    let delivered = Delivered::At {
        boot: delivered_boot,
        up: tail_fields.get("delivered_up").and_then(|up| up.parse::<f64>().ok()).filter(|up| up.is_finite() && *up >= 0.0),
        utc: tail_fields.get("delivered_utc").and_then(|utc| clock::parse(utc)),
    };
    Some(Entry { id, fields, detail: detail.trim_end_matches(' ').to_string(), delivered })
}

pub fn parse_file(name: &str, content: &str) -> Option<Entry> {
    if !spool::valid_name(name) {
        return None;
    }
    let mut fields = HashMap::new();
    let mut detail = String::new();
    for line in content.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key == "detail" {
            detail = value.to_string();
        } else {
            fields.insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    Some(Entry { id: name.to_string(), fields, detail, delivered: Delivered::ThisBoot })
}

fn recent(entry: &Entry, now: &Now) -> bool {
    let Delivered::At { boot, up, utc } = &entry.delivered else {
        return true;
    };
    if let (Some(utc), true) = (utc, now.known) {
        return (-AHEAD..=WINDOW).contains(&(now.real - utc));
    }
    *boot == now.boot && up.is_some_and(|up| now.up - up <= WINDOW as f64)
}

fn incident(entry: &Entry) -> Incident {
    let field = |key: &str| entry.fields.get(key);
    let sent = |key: &str| entry.fields.get(&format!("{}{key}", spool::SENT_PREFIX)).filter(|value| value.as_str() != "-");
    let boot = field("boot").map(|boot| boot.to_ascii_lowercase()).unwrap_or_default();
    let last = Occurrence { boot: boot.clone(), up: number(field("up")), utc: time(field("utc")).or_else(|| time(sent("utc"))) };
    let first = if sent("first_boot").is_some() || sent("first_up").is_some() || sent("first_utc").is_some() {
        Occurrence { boot: sent("first_boot").cloned().unwrap_or(boot), up: number(sent("first_up")), utc: time(sent("first_utc")) }
    } else {
        last.clone()
    };
    let severity = sent("severity").or(field("severity")).map(|label| Severity::parse(label)).unwrap_or(Severity::Warning);
    Incident {
        id: entry.id.clone(),
        kind: spool::clean_kind(field("kind").map(String::as_str).unwrap_or("unknown")),
        severity,
        detail: redact::clean(&entry.detail, spool::DETAIL_LIMIT),
        seq: field("seq").map(|seq| seq.chars().filter(char::is_ascii_digit).collect()).unwrap_or_default(),
        count: sent("count").and_then(|count| count.parse().ok()).filter(|count| *count >= 1).unwrap_or(1),
        first,
        last,
        files: vec![entry.id.clone()],
    }
}

fn replayable(entry: &Entry) -> bool {
    let severity = entry.fields.get("severity").map(|label| Severity::parse(label));
    let sent_as = entry.fields.get(&format!("{}id", spool::SENT_PREFIX));
    severity != Some(Severity::Info) && sent_as.is_some_and(|id| *id == entry.id)
}

pub fn events(history: Option<&str>, delivered: Vec<Entry>, now: &Now) -> Vec<Vec<(&'static str, String)>> {
    let mut seen = HashSet::new();
    let mut events = Vec::new();
    let entries = history.unwrap_or_default().lines().filter_map(parse_history_line).chain(delivered);
    for entry in entries {
        if seen.contains(&entry.id) || !replayable(&entry) || !recent(&entry, now) {
            continue;
        }
        seen.insert(entry.id.clone());
        let incident = incident(&entry);
        let detail = redact::outgoing(&incident.detail, spool::DETAIL_LIMIT);
        let mut data = event_data(&incident, &detail, now);
        for (key, value) in data.iter_mut() {
            if *key == "repeat" {
                *value = "true".to_string();
            }
        }
        events.push(data);
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_171_696;

    fn now(known: bool) -> Now {
        Now { boot: "1a2b3c4d".into(), real: NOW, up: 5000.0, known }
    }

    fn sent(id: &str) -> String {
        format!("sent_id={id} ")
    }

    fn history_line(id: &str, extra: &str, detail: &str, delivered: &str) -> String {
        format!("kind=browser_recovery severity=warning boot=1a2b3c4d seq=9 up=100.00 utc=2026-12-02T00:00:00Z {extra}detail={detail}  delivered_boot={delivered} id={id}")
    }

    fn data(event: &[(&'static str, String)]) -> HashMap<&'static str, String> {
        event.iter().cloned().collect()
    }

    #[test]
    fn parses_a_history_line_with_a_detail_that_has_spaces() {
        let line = history_line("1a2b3c4d-100-9", "sent_id=1a2b3c4d-100-9 ", "crash reload id=7 detail=x", "1a2b3c4d delivered_up=4000 delivered_utc=2026-12-02T00:10:00Z");
        let entry = parse_history_line(&line).unwrap();
        assert_eq!(entry.id, "1a2b3c4d-100-9");
        assert_eq!(entry.detail, "crash reload id=7 detail=x");
        assert_eq!(entry.fields["kind"], "browser_recovery");
        assert_eq!(entry.fields["sent_id"], "1a2b3c4d-100-9");
        assert_eq!(entry.delivered, Delivered::At { boot: "1a2b3c4d".into(), up: Some(4000.0), utc: clock::parse("2026-12-02T00:10:00Z") });
        let tricky = history_line("1a2b3c4d-1-1", "", "text delivered_boot=ffffffff id=../x", "0a0b0c0d delivered_up=1 delivered_utc=- id=1a2b3c4d-1-1");
        let entry = parse_history_line(&tricky).unwrap();
        assert_eq!(entry.detail, "text delivered_boot=ffffffff id=../x");
        assert_eq!(entry.delivered, Delivered::At { boot: "0a0b0c0d".into(), up: Some(1.0), utc: None });
        assert!(parse_history_line("kind=x detail=y").is_none());
        assert!(parse_history_line("detail=y delivered_boot=a id=../etc").is_none());
        assert_eq!(parse_history_line("detail=only delivered_boot=a delivered_up=- id=a-1-1").unwrap().detail, "only");
    }

    #[test]
    fn replays_the_last_24_hours_by_utc_else_by_boot_and_uptime() {
        let lines = [
            history_line("1a2b3c4d-1-1", &sent("1a2b3c4d-1-1"), "old by utc", "0a0b0c0d delivered_up=50 delivered_utc=2026-11-30T23:00:00Z"),
            history_line("1a2b3c4d-2-1", &sent("1a2b3c4d-2-1"), "recent by utc", "0a0b0c0d delivered_up=50 delivered_utc=2026-12-01T01:00:00Z"),
            history_line("1a2b3c4d-3-1", &sent("1a2b3c4d-3-1"), "this boot by uptime", "1a2b3c4d delivered_up=4000 delivered_utc=-"),
            history_line("1a2b3c4d-4-1", &sent("1a2b3c4d-4-1"), "earlier boot without time", "0a0b0c0d delivered_up=4000 delivered_utc=-"),
            history_line("1a2b3c4d-5-1", &sent("1a2b3c4d-5-1"), "clock ahead", "0a0b0c0d delivered_up=50 delivered_utc=2026-12-02T01:00:00Z"),
            history_line("1a2b3c4d-6-1", "", "written before the notes", "1a2b3c4d delivered_up=4000 delivered_utc=-"),
        ]
        .join("\n");
        let ids = |events: Vec<Vec<(&'static str, String)>>| events.iter().map(|event| data(event)["incident_id"].clone()).collect::<Vec<_>>();
        assert_eq!(ids(events(Some(&lines), Vec::new(), &now(true))), vec!["1a2b3c4d-2-1", "1a2b3c4d-3-1"]);
        assert_eq!(ids(events(Some(&lines), Vec::new(), &now(false))), vec!["1a2b3c4d-3-1"]);
        let mut late = now(false);
        late.up = 4000.0 + WINDOW as f64 + 1.0;
        assert!(events(Some(&lines), Vec::new(), &late).is_empty());
    }

    #[test]
    fn replays_only_what_was_sent_with_repeat_and_the_original_data() {
        let lines = [
            history_line("1a2b3c4d-100-9", "sent_id=1a2b3c4d-100-9 sent_count=1 ", "crash reload 1", "1a2b3c4d delivered_up=200 delivered_utc=-"),
            history_line("1a2b3c4d-200-9", "sent_id=1a2b3c4d-300-9 ", "crash reload 2", "1a2b3c4d delivered_up=900 delivered_utc=-"),
            history_line(
                "1a2b3c4d-300-9",
                "sent_id=1a2b3c4d-300-9 sent_count=3 sent_severity=critical sent_utc=- sent_first_boot=1a2b3c4d sent_first_up=100.00 sent_first_utc=2026-12-01T23:59:00Z ",
                "crash reload 3",
                "1a2b3c4d delivered_up=900 delivered_utc=-",
            ),
            "kind=time_step severity=info boot=1a2b3c4d seq=9 up=1 utc=- detail=x delivered_boot=1a2b3c4d delivered_up=1 delivered_utc=- id=1a2b3c4d-1-2".to_string(),
        ]
        .join("\n");
        let delivered = vec![
            parse_file("1a2b3c4d-300-9", "kind=browser_recovery\nseverity=warning\ndetail=duplicate\n").unwrap(),
            parse_file("1a2b3c4d-400-9", "kind=out_of_memory\nseverity=warning\nboot=1a2b3c4d\nseq=9\nup=400.00\nutc=-\nsent_id=1a2b3c4d-400-9\ndetail=killed cog 192.0.2.77\n").unwrap(),
            parse_file("1a2b3c4d-500-9", "kind=out_of_memory\nseverity=warning\nboot=1a2b3c4d\nseq=9\nup=500.00\nutc=-\ndetail=moved without notes\n").unwrap(),
        ];
        let events = events(Some(&lines), delivered, &now(true));
        let events: Vec<HashMap<&'static str, String>> = events.iter().map(|event| data(event)).collect();
        assert_eq!(events.iter().map(|event| event["incident_id"].as_str()).collect::<Vec<_>>(), vec!["1a2b3c4d-100-9", "1a2b3c4d-300-9", "1a2b3c4d-400-9"]);
        assert!(events.iter().all(|event| event["repeat"] == "true"));
        assert_eq!(events[0]["count"], "1");
        assert_eq!(events[0]["occurred_utc"], "2026-12-02T00:00:00+00:00");
        assert_eq!(events[0]["first_utc"], events[0]["occurred_utc"]);
        let summary = &events[1];
        assert_eq!((summary["count"].as_str(), summary["severity"].as_str()), ("3", "critical"));
        assert_eq!(summary["first_uptime"], "100.00");
        assert_eq!(summary["first_utc"], "2026-12-01T23:59:00+00:00");
        assert_eq!(summary["occurred_uptime"], "100.00");
        assert_eq!(summary["detail"], "crash reload 3");
        let oom = &events[2];
        assert_eq!(oom["kind"], "out_of_memory");
        assert_eq!(oom["occurred_utc"], clock::format(NOW - 4600));
        assert!(!oom["detail"].contains("192.0.2.77"));
        assert_eq!(oom.len(), 11);
    }

    #[test]
    fn a_missing_history_still_replays_the_delivered_files() {
        let delivered = vec![parse_file("1a2b3c4d-400-9", "kind=network_recovery\nseverity=warning\nboot=1a2b3c4d\nup=400.00\nutc=-\nsent_id=1a2b3c4d-400-9\ndetail=x\n").unwrap()];
        assert_eq!(events(None, delivered, &now(false)).len(), 1);
        assert!(parse_file("../x", "kind=x").is_none());
    }

    #[test]
    fn a_stale_line_does_not_hide_a_recent_one_with_the_same_id() {
        let lines = [
            history_line("1a2b3c4d-7-1", &sent("1a2b3c4d-7-1"), "first delivery", "0d0d0d0d delivered_up=10 delivered_utc=-"),
            history_line("1a2b3c4d-7-1", &sent("1a2b3c4d-7-1"), "delivered again", "1a2b3c4d delivered_up=4900 delivered_utc=-"),
        ]
        .join("\n");
        let events = events(Some(&lines), Vec::new(), &now(false));
        assert_eq!(events.len(), 1);
        assert_eq!(data(&events[0])["detail"], "delivered again");
    }
}
