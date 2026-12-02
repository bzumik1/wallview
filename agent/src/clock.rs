use std::fs;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::api::{DstRule, DstRuleType, GetTimeResponse, ParsedTimezone};
use crate::storage;

const ZONE_FILE: &str = "/data/wallview/timezone";
const RUN_DIRECTORY: &str = "/run/wallview";
const NTP_SYNCED: &str = "/run/wallview/time-synced";
const FROM_HOME_ASSISTANT: &str = "/run/wallview/time-from-home-assistant";
const EARLIEST: u64 = 1_767_225_600;
const TOLERANCE: Duration = Duration::from_secs(2);
const WHOLE_SECOND_MIDPOINT: Duration = Duration::from_millis(500);
const MAX_ZONE: usize = 64;
const MAX_OFFSET: i64 = 25 * 3600 - 1;
const MAX_RULE_TIME: i64 = 168 * 3600 - 1;
const DEFAULT_RULE_TIME: i32 = 2 * 3600;

struct Zone {
    loaded: bool,
    current: Option<String>,
    stored: Option<String>,
}

impl Zone {
    fn load(&mut self) {
        if self.loaded || !storage::ready() {
            return;
        }
        self.loaded = true;
        self.stored = fs::read_to_string(ZONE_FILE).ok().and_then(|text| canonical(text.trim()));
        if self.current.is_none() {
            self.current = self.stored.clone();
        }
    }
}

static ZONE: Mutex<Zone> = Mutex::new(Zone { loaded: false, current: None, stored: None });

pub fn zone() -> Option<String> {
    let mut zone = ZONE.lock().unwrap();
    zone.load();
    zone.current.clone()
}

pub fn source() -> Option<&'static str> {
    if Path::new(NTP_SYNCED).exists() {
        Some("ntp")
    } else if Path::new(FROM_HOME_ASSISTANT).exists() {
        Some("home_assistant")
    } else {
        None
    }
}

pub fn apply_home_assistant(response: &GetTimeResponse) {
    #[allow(deprecated)]
    let older_zone = &response.timezone;
    let zone = response.parsed_timezone.as_ref().and_then(posix_zone).or_else(|| canonical(older_zone));
    if let Some(zone) = zone {
        remember_zone(zone);
    }
    if Path::new(NTP_SYNCED).exists() {
        return;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let applied = match correction(now, response.epoch_seconds) {
        Correction::Reject => {
            eprintln!("wallview-agent: ignoring a time from Home Assistant before 2026");
            false
        }
        Correction::Keep => true,
        Correction::Set(time) => match set_clock(time) {
            Ok(()) => {
                eprintln!("wallview-agent: set the clock from Home Assistant");
                true
            }
            Err(error) => {
                eprintln!("wallview-agent: cannot set the clock from Home Assistant: {error}");
                false
            }
        },
    };
    if applied && !Path::new(FROM_HOME_ASSISTANT).exists() {
        if let Err(error) = fs::create_dir_all(RUN_DIRECTORY).and_then(|()| fs::write(FROM_HOME_ASSISTANT, b"")) {
            eprintln!("wallview-agent: cannot mark the time from Home Assistant: {error}");
        }
    }
}

fn remember_zone(new: String) {
    let mut zone = ZONE.lock().unwrap();
    zone.load();
    zone.current = Some(new.clone());
    if !zone.loaded || zone.stored.as_ref() == Some(&new) {
        return;
    }
    match storage::write_durably(ZONE_FILE, format!("{new}\n").as_bytes()) {
        Ok(()) => {
            eprintln!("wallview-agent: time zone from Home Assistant: {new}");
            zone.stored = Some(new);
        }
        Err(error) => eprintln!("wallview-agent: cannot store the time zone: {error}"),
    }
}

#[derive(Debug, PartialEq)]
enum Correction {
    Reject,
    Keep,
    Set(Duration),
}

fn correction(now: Duration, reported: u32) -> Correction {
    let reported = u64::from(reported);
    if reported < EARLIEST {
        return Correction::Reject;
    }
    let estimate = Duration::from_secs(reported) + WHOLE_SECOND_MIDPOINT;
    if now.abs_diff(estimate) < TOLERANCE {
        Correction::Keep
    } else {
        Correction::Set(estimate)
    }
}

fn set_clock(time: Duration) -> io::Result<()> {
    let time = libc::timespec { tv_sec: time.as_secs() as libc::time_t, tv_nsec: time.subsec_nanos() as libc::c_long };
    if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &time) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn canonical(text: &str) -> Option<String> {
    parse_zone(text).as_ref().and_then(posix_zone)
}

fn posix_zone(zone: &ParsedTimezone) -> Option<String> {
    let standard = i64::from(zone.std_offset_seconds);
    if standard.abs() > MAX_OFFSET {
        return None;
    }
    let mut text = format!("{}{}", zone_name(standard), offset_text(standard));
    let start = zone.dst_start.unwrap_or_default();
    if DstRuleType::try_from(start.r#type).ok()? == DstRuleType::None {
        return Some(text);
    }
    let daylight = i64::from(zone.dst_offset_seconds);
    if daylight.abs() > MAX_OFFSET {
        return None;
    }
    let end = zone.dst_end.unwrap_or_default();
    text.push_str(&format!("{}{},{},{}", zone_name(daylight), offset_text(daylight), rule_text(&start)?, rule_text(&end)?));
    Some(text)
}

fn rule_text(rule: &DstRule) -> Option<String> {
    let time = i64::from(rule.time_seconds);
    if time.abs() > MAX_RULE_TIME {
        return None;
    }
    let day = match DstRuleType::try_from(rule.r#type).ok()? {
        DstRuleType::MonthWeekDay if (1..=12).contains(&rule.month) && (1..=5).contains(&rule.week) && rule.day_of_week <= 6 => {
            format!("M{}.{}.{}", rule.month, rule.week, rule.day_of_week)
        }
        DstRuleType::JulianNoLeap if (1..=365).contains(&rule.day) => format!("J{}", rule.day),
        DstRuleType::DayOfYear if rule.day <= 365 => rule.day.to_string(),
        _ => return None,
    };
    Some(format!("{day}/{}", offset_text(time)))
}

fn split(seconds: u64) -> (u64, u64, u64) {
    (seconds / 3600, seconds % 3600 / 60, seconds % 60)
}

fn offset_text(seconds: i64) -> String {
    let sign = if seconds < 0 { "-" } else { "" };
    match split(seconds.unsigned_abs()) {
        (hours, 0, 0) => format!("{sign}{hours}"),
        (hours, minutes, 0) => format!("{sign}{hours}:{minutes:02}"),
        (hours, minutes, rest) => format!("{sign}{hours}:{minutes:02}:{rest:02}"),
    }
}

fn zone_name(posix_offset: i64) -> String {
    let sign = if posix_offset > 0 { '-' } else { '+' };
    match split(posix_offset.unsigned_abs()) {
        (hours, 0, 0) => format!("<{sign}{hours:02}>"),
        (hours, minutes, 0) => format!("<{sign}{hours:02}{minutes:02}>"),
        (hours, minutes, rest) => format!("<{sign}{hours:02}{minutes:02}{rest:02}>"),
    }
}

struct Cursor<'a> {
    text: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        if found {
            self.at += 1;
        }
        found
    }

    fn starts_offset(&self) -> bool {
        self.peek().is_some_and(|byte| byte.is_ascii_digit() || byte == b'+' || byte == b'-')
    }

    fn number(&mut self) -> Option<i64> {
        let start = self.at;
        let mut value: i64 = 0;
        while let Some(digit @ b'0'..=b'9') = self.peek() {
            value = value.checked_mul(10)?.checked_add(i64::from(digit - b'0'))?;
            self.at += 1;
        }
        (self.at > start).then_some(value)
    }

    fn small(&mut self) -> Option<u32> {
        u32::try_from(self.number()?).ok()
    }

    fn offset(&mut self) -> Option<i32> {
        let negative = self.eat(b'-');
        if !negative {
            self.eat(b'+');
        }
        let mut seconds = self.number()?.checked_mul(3600)?;
        if self.eat(b':') {
            seconds = seconds.checked_add(self.number()?.checked_mul(60)?)?;
            if self.eat(b':') {
                seconds = seconds.checked_add(self.number()?)?;
            }
        }
        i32::try_from(if negative { -seconds } else { seconds }).ok()
    }

    fn name(&mut self) -> Option<()> {
        if self.eat(b'<') {
            while self.peek()? != b'>' {
                self.at += 1;
            }
            self.at += 1;
            return Some(());
        }
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_alphabetic()) {
            self.at += 1;
        }
        (self.at - start >= 3).then_some(())
    }

    fn rule(&mut self) -> Option<DstRule> {
        let mut rule = DstRule::default();
        match self.peek()? {
            b'M' | b'm' => {
                self.at += 1;
                rule.set_type(DstRuleType::MonthWeekDay);
                rule.month = self.small()?;
                self.eat(b'.').then_some(())?;
                rule.week = self.small()?;
                self.eat(b'.').then_some(())?;
                rule.day_of_week = self.small()?;
            }
            b'J' | b'j' => {
                self.at += 1;
                rule.set_type(DstRuleType::JulianNoLeap);
                rule.day = self.small()?;
            }
            b'0'..=b'9' => {
                rule.set_type(DstRuleType::DayOfYear);
                rule.day = self.small()?;
            }
            _ => return None,
        }
        rule.time_seconds = if self.eat(b'/') { self.offset()? } else { DEFAULT_RULE_TIME };
        Some(rule)
    }
}

fn parse_zone(text: &str) -> Option<ParsedTimezone> {
    if text.is_empty() || text.len() > MAX_ZONE {
        return None;
    }
    let mut cursor = Cursor { text: text.as_bytes(), at: 0 };
    cursor.name()?;
    if !cursor.starts_offset() {
        return None;
    }
    let mut zone = ParsedTimezone { std_offset_seconds: cursor.offset()?, ..Default::default() };
    match cursor.peek() {
        None => return Some(zone),
        Some(b',') => return None,
        Some(byte) if !byte.is_ascii_alphabetic() && byte != b'<' => return Some(zone),
        Some(_) => {}
    }
    cursor.name()?;
    zone.dst_offset_seconds = if cursor.starts_offset() { cursor.offset()? } else { zone.std_offset_seconds.checked_sub(3600)? };
    if !cursor.eat(b',') {
        return Some(zone);
    }
    zone.dst_start = Some(cursor.rule()?);
    if !cursor.eat(b',') {
        return None;
    }
    zone.dst_end = Some(cursor.rule()?);
    Some(zone)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(kind: DstRuleType, month: u32, week: u32, day_of_week: u32, day: u32, time_seconds: i32) -> Option<DstRule> {
        Some(DstRule { time_seconds, day, r#type: kind as i32, month, week, day_of_week })
    }

    #[test]
    fn parses_strings_as_aioesphomeapi_does() {
        assert_eq!(
            parse_zone("CET-1CEST,M3.5.0,M10.5.0/3"),
            Some(ParsedTimezone {
                std_offset_seconds: -3600,
                dst_offset_seconds: -7200,
                dst_start: rule(DstRuleType::MonthWeekDay, 3, 5, 0, 0, 7200),
                dst_end: rule(DstRuleType::MonthWeekDay, 10, 5, 0, 0, 10800),
            })
        );
        assert_eq!(
            parse_zone("EST5EDT,J60/-1,300/26"),
            Some(ParsedTimezone {
                std_offset_seconds: 18000,
                dst_offset_seconds: 14400,
                dst_start: rule(DstRuleType::JulianNoLeap, 0, 0, 0, 60, -3600),
                dst_end: rule(DstRuleType::DayOfYear, 0, 0, 0, 300, 93600),
            })
        );
        assert_eq!(parse_zone("IST-5:30"), Some(ParsedTimezone { std_offset_seconds: -19800, ..Default::default() }));
        assert_eq!(parse_zone("CET-1CEST"), Some(ParsedTimezone { std_offset_seconds: -3600, dst_offset_seconds: -7200, ..Default::default() }));
        assert_eq!(parse_zone("<+0545>-5:45 trailing"), Some(ParsedTimezone { std_offset_seconds: -20700, ..Default::default() }));
    }

    #[test]
    fn rejects_what_is_not_a_posix_zone() {
        for text in ["", "Europe/Prague", ":/etc/passwd", "CET", "CE-1", "CET-1,M3.5.0,M10.5.0", "CET-1CEST,M3.5.0", "CET-1CEST,X3,M10.5.0", "<+01-1", "CET-99999999999999999999"] {
            assert_eq!(canonical(text), None, "{text}");
        }
        assert_eq!(canonical(&format!("CET-1CEST,M3.5.0,M10.5.0/3{}", " ".repeat(40))), None);
    }

    #[test]
    fn rejects_values_out_of_range() {
        for text in ["CET-25", "CET-1CEST,M13.5.0,M10.5.0", "CET-1CEST,M3.6.0,M10.5.0", "CET-1CEST,M3.5.7,M10.5.0", "CET-1CEST,J0,J365", "CET-1CEST,366,1", "CET-1CEST,M3.5.0/168,M10.5.0"] {
            assert_eq!(canonical(text), None, "{text}");
        }
        let unknown_rule = ParsedTimezone { dst_start: Some(DstRule { r#type: 7, ..Default::default() }), ..Default::default() };
        assert_eq!(posix_zone(&unknown_rule), None);
        let missing_end = ParsedTimezone { dst_start: rule(DstRuleType::MonthWeekDay, 3, 5, 0, 0, 7200), ..Default::default() };
        assert_eq!(posix_zone(&missing_end), None);
    }

    #[test]
    fn writes_zones_with_numeric_names() {
        assert_eq!(canonical("CET-1CEST,M3.5.0,M10.5.0/3").as_deref(), Some("<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3"));
        assert_eq!(canonical("EST5EDT,M3.2.0,M11.1.0").as_deref(), Some("<-05>5<-04>4,M3.2.0/2,M11.1.0/2"));
        assert_eq!(canonical("IST-1GMT0,M10.5.0,M3.5.0/1").as_deref(), Some("<+01>-1<+00>0,M10.5.0/2,M3.5.0/1"));
        assert_eq!(canonical("<+0545>-5:45").as_deref(), Some("<+0545>-5:45"));
        assert_eq!(canonical("LMT-0:19:32").as_deref(), Some("<+001932>-0:19:32"));
        assert_eq!(canonical("UTC0").as_deref(), Some("<+00>0"));
        assert_eq!(canonical("EST5EDT,J60/-1,300/26").as_deref(), Some("<-05>5<-04>4,J60/-1,300/26"));
        assert_eq!(canonical("<-02>2<-01>,M3.5.0/-1,M10.5.0/0").as_deref(), Some("<-02>2<-01>1,M3.5.0/-1,M10.5.0/0"));
        assert_eq!(canonical("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").as_deref(), Some("<+1030>-10:30<+11>-11,M10.1.0/2,M4.1.0/2"));
        for text in ["CET-1CEST,M3.5.0,M10.5.0/3", "IST-5:30", "EST5EDT,J60/-1:30,300/26"] {
            let once = canonical(text).unwrap();
            assert_eq!(canonical(&once).as_deref(), Some(once.as_str()));
        }
    }

    #[test]
    fn corrects_the_clock_only_when_it_is_off_by_two_seconds() {
        let reported = 1_800_000_000;
        let at = |seconds: u64, millis: u64| Duration::from_secs(seconds) + Duration::from_millis(millis);
        assert_eq!(correction(at(1_800_000_001, 0), reported), Correction::Keep);
        assert_eq!(correction(at(1_799_999_999, 0), reported), Correction::Keep);
        assert_eq!(correction(at(1_800_000_002, 500), reported), Correction::Set(at(1_800_000_000, 500)));
        assert_eq!(correction(at(1_000, 0), reported), Correction::Set(at(1_800_000_000, 500)));
        assert_eq!(correction(at(1_800_000_000, 0), 1_700_000_000), Correction::Reject);
    }
}
