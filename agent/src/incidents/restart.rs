use std::fs;
use std::path::Path;

use crate::clock;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LastBoot {
    pub boot: String,
    pub reason: String,
    pub detail: String,
    pub alive_utc: Option<i64>,
}

pub fn parse(text: &str) -> LastBoot {
    let mut record = LastBoot::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "boot" => record.boot = value.chars().take(8).collect::<String>().to_ascii_lowercase(),
            "reason" => record.reason = value.to_string(),
            "detail" => record.detail = value.to_string(),
            "alive_utc" => record.alive_utc = clock::parse(value),
            _ => {}
        }
    }
    record
}

pub fn read_counter(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_boot_record_line() {
        let record = parse("boot=1A2B3C4D\nseq=12\nprev=0f0e0d0c\nreason=watchdog reset\nby=-\nending=sudden reset\ndetail=last sign of life 2026-12-02T00:34:56Z, 41 C\nalive_utc=2026-12-02T00:34:56Z\nalive_up=3600\n");
        assert_eq!(record.boot, "1a2b3c4d");
        assert_eq!(record.reason, "watchdog reset");
        assert_eq!(record.detail, "last sign of life 2026-12-02T00:34:56Z, 41 C");
        assert_eq!(record.alive_utc, Some(1_796_171_696));
        assert_eq!(parse("alive_utc=-\n").alive_utc, None);
    }

    #[test]
    fn reads_a_counter_or_nothing() {
        let directory = crate::incidents::temporary_directory("counter");
        fs::write(directory.join("good"), "7\n").unwrap();
        fs::write(directory.join("bad"), "seven\n").unwrap();
        assert_eq!(read_counter(&directory.join("good")), Some(7));
        assert_eq!(read_counter(&directory.join("bad")), None);
        assert_eq!(read_counter(&directory.join("missing")), None);
        let _ = fs::remove_dir_all(&directory);
    }
}
