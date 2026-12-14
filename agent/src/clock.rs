use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::api::{DstRule, DstRuleType, GetTimeResponse, ParsedTimezone};
use crate::storage;

const ZONE_FILE: &str = "/data/wallview/timezone";
const RUN_DIRECTORY: &str = "/run/wallview";
const NTP_SYNCED: &str = "/run/wallview/time-synced";
const HOME_ASSISTANT_TIME: &str = "/run/wallview/time-ha";
const HOME_ASSISTANT_TIME_TEMPORARY: &str = "/run/wallview/.time-ha.new";
const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
const KNOWN_FROM_YEAR: i64 = 2026;
const CLOCK_TOLERANCE: i64 = 300;
const EARLIEST: u64 = 1_767_225_600;
const LATEST: u64 = 4_102_444_800;
const MAX_TIME_FILE: u64 = 64;
const MAX_ROUND_TRIP: Duration = Duration::from_secs(2);
const KEEP_WITHIN: u64 = 2;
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
        if self.loaded {
            return;
        }
        let ready = storage::ready();
        let stored = fs::read_to_string(ZONE_FILE).ok().and_then(|text| canonical(text.trim()));
        if stored.is_none() && !ready {
            return;
        }
        self.loaded = true;
        self.stored = stored;
        if self.current.is_none() {
            self.current = self.stored.clone();
        }
    }
}

static ZONE: Mutex<Zone> = Mutex::new(Zone { loaded: false, current: None, stored: None });
static TIME_WRITE: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Ntp,
    HomeAssistant,
    Unknown,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Ntp => "ntp",
            Source::HomeAssistant => "ha",
            Source::Unknown => "none",
        }
    }
}

pub fn uptime() -> f64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time) };
    time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
}

pub fn monotonic_ms() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    time.tv_sec as u64 * 1000 + time.tv_nsec as u64 / 1_000_000
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0)
}

pub fn known_at(seconds: i64, synced_marker: bool) -> bool {
    synced_marker || civil_from_days(seconds.div_euclid(86_400)).0 >= KNOWN_FROM_YEAR
}

pub fn system_known() -> bool {
    known_at(now(), Path::new(NTP_SYNCED).exists())
}

pub fn system_trusted() -> bool {
    Path::new(NTP_SYNCED).exists() || boot_epoch().is_some_and(|boot_epoch| system_close_to(now(), boot_epoch as i64 + uptime().floor() as i64))
}

fn system_close_to(system: i64, home_assistant: i64) -> bool {
    (system - home_assistant).abs() <= CLOCK_TOLERANCE
}

pub fn current() -> (Source, Option<i64>) {
    if system_known() {
        return (Source::Ntp, Some(now()));
    }
    match boot_epoch() {
        Some(boot_epoch) => (Source::HomeAssistant, Some(boot_epoch as i64 + uptime().floor() as i64)),
        None => (Source::Unknown, None),
    }
}

pub fn real_now() -> Option<i64> {
    current().1
}

pub fn boot_id() -> Option<String> {
    let text = fs::read_to_string(BOOT_ID).ok()?;
    let id: String = text.trim().chars().take(8).collect();
    (id.len() == 8 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}

pub fn zone() -> Option<String> {
    let mut zone = ZONE.lock().unwrap();
    zone.load();
    zone.current.clone()
}

pub fn boot_epoch() -> Option<u64> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(HOME_ASSISTANT_TIME).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_TIME_FILE).read_to_string(&mut text).ok()?;
    parse_boot_epoch(&text, boottime().ok()?.as_secs())
}

fn parse_boot_epoch(text: &str, uptime: u64) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let boot_epoch: u64 = text.parse().ok()?;
    (EARLIEST..LATEST).contains(&boot_epoch.checked_add(uptime)?).then_some(boot_epoch)
}

pub fn source() -> Option<&'static str> {
    if Path::new(NTP_SYNCED).exists() {
        Some("ntp")
    } else if boot_epoch().is_some() {
        Some("home_assistant")
    } else {
        None
    }
}

pub fn known() -> bool {
    source().is_some() && zone().is_some()
}

pub fn apply_home_assistant(response: &GetTimeResponse, round_trip: Duration) {
    if !Path::new(NTP_SYNCED).exists() {
        match boottime().and_then(|boottime| estimate_boot_epoch(response.epoch_seconds, round_trip, boottime)) {
            Ok(estimate) => remember_time(whole_seconds(estimate)),
            Err(reason) => crate::log_notice!("ignoring the time from Home Assistant: {reason}"),
        }
    }
    #[allow(deprecated)]
    let older_zone = &response.timezone;
    let zone = response.parsed_timezone.as_ref().and_then(posix_zone).or_else(|| canonical(older_zone));
    if let Some(zone) = zone {
        remember_zone(zone);
    }
}

fn boottime() -> Result<Duration, String> {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time) } != 0 {
        return Err(format!("no boot time: {}", std::io::Error::last_os_error()));
    }
    Ok(Duration::new(time.tv_sec as u64, time.tv_nsec as u32))
}

fn estimate_boot_epoch(reported: u32, round_trip: Duration, boottime: Duration) -> Result<Duration, String> {
    let reported = u64::from(reported);
    if reported < EARLIEST {
        return Err(format!("{reported} is before 2026"));
    }
    if reported >= LATEST {
        return Err(format!("{reported} is after 2099"));
    }
    if round_trip > MAX_ROUND_TRIP {
        return Err(format!("answered after {} ms", round_trip.as_millis()));
    }
    let now = Duration::from_secs(reported) + WHOLE_SECOND_MIDPOINT + round_trip / 2;
    now.checked_sub(boottime).ok_or_else(|| "earlier than the boot".to_string())
}

fn whole_seconds(estimate: Duration) -> u64 {
    (estimate + WHOLE_SECOND_MIDPOINT).as_secs()
}

fn remember_time(boot_epoch: u64) {
    let _writing = TIME_WRITE.lock().unwrap();
    let known = self::boot_epoch();
    if known.is_some_and(|known| known.abs_diff(boot_epoch) <= KEEP_WITHIN) {
        return;
    }
    match (write_time(boot_epoch), known) {
        (Ok(()), Some(known)) => crate::log_info!("time from Home Assistant moved by {} s", known.abs_diff(boot_epoch)),
        (Ok(()), None) => crate::log_info!("time from Home Assistant"),
        (Err(error), _) => crate::log_warning!("cannot record the time from Home Assistant: {error}"),
    }
}

fn write_time(boot_epoch: u64) -> io::Result<()> {
    fs::create_dir_all(RUN_DIRECTORY)?;
    match fs::remove_file(HOME_ASSISTANT_TIME_TEMPORARY) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(HOME_ASSISTANT_TIME_TEMPORARY)?;
    file.write_all(format!("{boot_epoch}\n").as_bytes())?;
    drop(file);
    fs::rename(HOME_ASSISTANT_TIME_TEMPORARY, HOME_ASSISTANT_TIME)
}

fn remember_zone(new: String) {
    {
        let mut zone = ZONE.lock().unwrap();
        zone.load();
        zone.current = Some(new.clone());
        if zone.stored.as_ref() == Some(&new) || !storage::ready() {
            return;
        }
    }
    match storage::write_durably(ZONE_FILE, format!("{new}\n").as_bytes()) {
        Ok(()) => {
            crate::log_info!("time zone from Home Assistant: {new}");
            ZONE.lock().unwrap().stored = Some(new);
        }
        Err(error) => crate::log_warning!("cannot store the time zone: {error}"),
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

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month = i64::from(month);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn fields(seconds: i64) -> (i64, u32, u32, i64, i64, i64) {
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let time = seconds.rem_euclid(86_400);
    (year, month, day, time / 3600, time % 3600 / 60, time % 60)
}

pub fn format(seconds: i64) -> String {
    let (year, month, day, hour, minute, second) = fields(seconds);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}+00:00")
}

pub fn format_compact(seconds: i64) -> String {
    let (year, month, day, hour, minute, second) = fields(seconds);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn number(text: &str, range: std::ops::RangeInclusive<i64>) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|value| range.contains(value))
}

fn offset_seconds(text: &str) -> Option<i64> {
    if text.is_empty() || text == "Z" || text == "z" {
        return Some(0);
    }
    let sign = match text.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digits: String = text[1..].chars().filter(|character| *character != ':').collect();
    if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(sign * (number(&digits[..2], 0..=23)? * 3600 + number(&digits[2..], 0..=59)? * 60))
}

pub fn parse(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.len() < 19 || !text.is_char_boundary(10) || !text.is_char_boundary(19) {
        return None;
    }
    let (date, rest) = text.split_at(10);
    let separator = rest.as_bytes()[0];
    if separator != b'T' && separator != b't' && separator != b' ' {
        return None;
    }
    let (time, mut zone) = rest[1..].split_at(8);
    if let Some(fraction) = zone.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        zone = &fraction[digits..];
    }
    let date: Vec<&str> = date.split('-').collect();
    let time: Vec<&str> = time.split(':').collect();
    if date.len() != 3 || time.len() != 3 || date[0].len() != 4 || date[1].len() != 2 || date[2].len() != 2 {
        return None;
    }
    let year = number(date[0], 1970..=9999)?;
    let month = number(date[1], 1..=12)? as u32;
    let day = number(date[2], 1..=31)? as u32;
    let seconds = number(time[0], 0..=23)? * 3600 + number(time[1], 0..=59)? * 60 + number(time[2], 0..=60)?;
    if civil_from_days(days_from_civil(year, month, day)) != (year, month, day) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + seconds - offset_seconds(zone)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(kind: DstRuleType, month: u32, week: u32, day_of_week: u32, day: u32, time_seconds: i32) -> Option<DstRule> {
        Some(DstRule { time_seconds, day, r#type: kind as i32, month, week, day_of_week })
    }

    #[test]
    fn the_system_clock_is_trusted_within_five_minutes_of_home_assistant() {
        assert!(system_close_to(1_800_000_000, 1_800_000_300));
        assert!(system_close_to(1_800_000_300, 1_800_000_000));
        assert!(!system_close_to(1_800_000_000, 1_800_000_301));
        assert!(!system_close_to(0, 1_800_000_000));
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
    fn takes_the_boot_epoch_from_the_middle_of_the_reported_second_and_half_the_round_trip() {
        let boottime = Duration::from_secs(100);
        assert_eq!(estimate_boot_epoch(1_800_000_000, Duration::ZERO, boottime), Ok(Duration::from_millis(1_799_999_900_500)));
        assert_eq!(estimate_boot_epoch(1_800_000_000, Duration::from_millis(400), boottime), Ok(Duration::from_millis(1_799_999_900_700)));
        assert_eq!(estimate_boot_epoch(1_800_000_000, MAX_ROUND_TRIP, boottime), Ok(Duration::from_millis(1_799_999_901_500)));
    }

    #[test]
    fn reads_only_a_plausible_boot_epoch() {
        assert_eq!(parse_boot_epoch("1799999900\n", 100), Some(1_799_999_900));
        for text in ["", "0", "01799999900", "1799999900x", "-1799999900", "1700000000", "4102444800"] {
            assert_eq!(parse_boot_epoch(text, 100), None, "{text}");
        }
        assert_eq!(parse_boot_epoch("18446744073709551615", 100), None);
    }

    #[test]
    fn rounds_the_boot_epoch_to_whole_seconds() {
        assert_eq!(whole_seconds(Duration::from_millis(1_799_999_900_499)), 1_799_999_900);
        assert_eq!(whole_seconds(Duration::from_millis(1_799_999_900_500)), 1_799_999_901);
    }

    #[test]
    fn ignores_late_answers_and_times_before_2026() {
        let boottime = Duration::from_secs(100);
        assert!(estimate_boot_epoch(1_800_000_000, MAX_ROUND_TRIP + Duration::from_millis(1), boottime).is_err());
        assert!(estimate_boot_epoch(1_700_000_000, Duration::ZERO, boottime).is_err());
        assert!(estimate_boot_epoch(4_102_444_800, Duration::ZERO, boottime).is_err());
        assert!(estimate_boot_epoch(1_767_225_600, Duration::ZERO, Duration::from_secs(1_767_225_601)).is_err());
    }

    #[test]
    fn formats_utc_with_an_offset() {
        assert_eq!(format(0), "1970-01-01T00:00:00+00:00");
        assert_eq!(format(1_796_171_696), "2026-12-02T00:34:56+00:00");
        assert_eq!(format_compact(1_796_171_696), "2026-12-02T00:34:56Z");
        assert_eq!(format(951_782_400), "2000-02-29T00:00:00+00:00");
    }

    #[test]
    fn parses_iso_8601_with_and_without_an_offset() {
        assert_eq!(parse("2026-12-02T00:34:56Z"), Some(1_796_171_696));
        assert_eq!(parse("2026-12-02T00:34:56+00:00"), Some(1_796_171_696));
        assert_eq!(parse("2026-12-02T01:34:56+01:00"), Some(1_796_171_696));
        assert_eq!(parse("2026-12-01T22:34:56-0200"), Some(1_796_171_696));
        assert_eq!(parse("2026-12-02 00:34:56.123456Z"), Some(1_796_171_696));
        assert_eq!(parse("2026-12-02T00:34:56"), Some(1_796_171_696));
        for invalid in ["-", "", "2026-02-30T00:00:00Z", "2026-12-02T24:00:00Z", "2026-12-02X00:34:56Z", "2026-12-02T00:34:56+5", "2026-1-02T00:34:56Z", "žžžžžžžžžžž", "2026-12-02T00:34:56+1\u{fffd}", "2026-12-02T00:34:56+ž1"] {
            assert_eq!(parse(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn the_time_is_known_from_2026_or_with_the_sync_marker() {
        assert!(!known_at(0, false));
        assert!(known_at(0, true));
        assert!(!known_at(parse("2025-12-31T23:59:59Z").unwrap(), false));
        assert!(known_at(parse("2026-01-01T00:00:00Z").unwrap(), false));
    }
}
