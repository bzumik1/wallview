use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::screen::Screen;

const FULL: Duration = Duration::from_secs(1);
const STRIP: Duration = Duration::from_secs(5);

struct Written {
    at: Instant,
    screen: Screen,
    full: bool,
    pending: bool,
}

impl Written {
    fn due(&self, now: Instant) -> Duration {
        let interval = if self.full { FULL } else { STRIP };
        interval.saturating_sub(now.saturating_duration_since(self.at))
    }
}

pub struct Heartbeat {
    path: PathBuf,
    written: Option<Written>,
}

impl Heartbeat {
    pub fn new(path: PathBuf) -> Self {
        Self { path, written: None }
    }

    pub fn due(&self, now: Instant) -> Duration {
        self.written.as_ref().map_or(Duration::ZERO, |last| last.due(now))
    }

    pub fn cover(&mut self, screen: Screen, pending: Option<Instant>) -> Result<(), String> {
        if self.written.as_ref().is_none_or(|last| !last.full) {
            self.update(Instant::now(), screen, pending, true)?;
        }
        Ok(())
    }

    pub fn transition(
        &mut self,
        screen: Screen,
        pending: Option<Instant>,
        full: bool,
        commit: impl FnOnce() -> Result<bool, String>,
    ) -> Result<(), String> {
        if full {
            self.cover(screen, pending)?;
        }
        let committed_full = commit()?;
        self.update(Instant::now(), screen, pending, full || committed_full)
    }

    pub fn update(&mut self, now: Instant, screen: Screen, pending: Option<Instant>, full: bool) -> Result<(), String> {
        if let Some(last) = &self.written {
            let unchanged = last.screen == screen && !last.pending && pending.is_none();
            if full == last.full && (now.saturating_duration_since(last.at) < FULL || (unchanged && !last.due(now).is_zero())) {
                return Ok(());
            }
        }
        let age = pending.map_or_else(|| "-".to_string(), |at| now.saturating_duration_since(at).as_millis().to_string());
        let input = if full { "full" } else { "strip" };
        let text = format!("{} {} {} software 1 {age} {input}\n", boot_seconds(), std::process::id(), screen.name());
        write_atomic(&self.path, &text).map_err(|error| format!("{}: {error}", self.path.display()))?;
        self.written = Some(Written { at: now, screen, full, pending: pending.is_some() });
        Ok(())
    }
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&temporary)?;
    file.write_all(text.as_bytes())?;
    fs::rename(&temporary, path)
}

fn boot_seconds() -> i64 {
    let mut now: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) };
    now.tv_sec as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> (Heartbeat, PathBuf) {
        let directory = std::env::temp_dir().join(format!("wallview-ui-beat-{}-{name}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("ui.alive");
        (Heartbeat::new(path.clone()), path)
    }

    fn assert_input(path: &Path, expected: &str) {
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(text.split_whitespace().nth(6), Some(expected));
    }

    #[test]
    fn stable_strip_is_quiet_for_five_seconds_and_full_ticks_each_second() {
        let (mut beat, path) = fixture("cadence");
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        beat.update(start, Screen::Dashboard, None, false).unwrap();
        assert_eq!(beat.due(start), STRIP);
        beat.update(at(4999), Screen::Dashboard, None, false).unwrap();
        assert_eq!(beat.due(at(4999)), Duration::from_millis(1));
        beat.update(at(5000), Screen::Dashboard, None, false).unwrap();
        assert_eq!(beat.due(at(5000)), STRIP);
        beat.update(at(5001), Screen::Boot, None, true).unwrap();
        assert_eq!(beat.due(at(5001)), FULL);
        beat.update(at(6000), Screen::Offline, Some(at(5751)), true).unwrap();
        let pid = std::process::id();
        assert!(fs::read_to_string(&path).unwrap().ends_with(&format!(" {pid} boot software 1 - full\n")));
        beat.update(at(6001), Screen::Offline, Some(at(5751)), true).unwrap();
        assert!(fs::read_to_string(&path).unwrap().ends_with(&format!(" {pid} offline software 1 250 full\n")));
        assert_eq!(beat.due(at(6001)), FULL);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn armed_before_commit_and_strip_only_after_a_successful_shrink() {
        let (mut beat, path) = fixture("commit");
        let screen = Screen::Dashboard;
        beat.update(Instant::now(), screen, None, false).unwrap();
        beat.transition(screen, None, true, || {
            assert_input(&path, "full");
            Ok(false)
        })
        .unwrap();
        assert_input(&path, "full");
        beat.transition(screen, None, false, || Ok(true)).unwrap();
        assert_input(&path, "full");
        assert!(beat.transition(screen, None, false, || Err("flush failed".into())).is_err());
        assert_input(&path, "full");
        beat.transition(screen, None, false, || {
            assert_input(&path, "full");
            Ok(false)
        })
        .unwrap();
        assert_input(&path, "strip");
        assert!(beat.transition(screen, None, true, || Err("commit failed".into())).is_err());
        assert_input(&path, "full");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_failed_write_neither_permits_expansion_nor_counts_as_progress() {
        let (mut beat, path) = fixture("failure");
        let screen = Screen::Dashboard;
        beat.update(Instant::now(), screen, None, false).unwrap();
        let temporary = path.with_extension("tmp");
        fs::create_dir(&temporary).unwrap();
        assert!(beat.transition(screen, None, true, || panic!("expanded without a heartbeat")).is_err());
        assert_input(&path, "strip");
        fs::remove_dir(temporary).unwrap();
        beat.cover(screen, None).unwrap();
        assert_input(&path, "full");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
