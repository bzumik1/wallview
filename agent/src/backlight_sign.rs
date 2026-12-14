use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const HALF_PERIOD: Duration = Duration::from_secs(1);
const LOWERED: f64 = 0.4;
const RAISED: f64 = 2.5;
pub const LEVEL_FILE: &str = "/run/wallview/backlight-sign-level";

pub fn shifted(level: u32, max_brightness: u32) -> u32 {
    let max_brightness = max_brightness.max(1);
    let level = level.clamp(1, max_brightness);
    let lowered = (f64::from(level) * LOWERED).round() as u32;
    let lowest_step = crate::brightness::duty_of_percent(1, max_brightness);
    if lowered >= lowest_step && lowered < level {
        lowered
    } else {
        ((f64::from(level) * RAISED).round() as u32).min(max_brightness)
    }
}

fn move_easing(progress: f64) -> f64 {
    const FIRST: f64 = 0.45;
    const SECOND: f64 = 0.55;
    let progress = progress.clamp(0.0, 1.0);
    let (mut low, mut high) = (0.0_f64, 1.0_f64);
    for _ in 0..40 {
        let middle = (low + high) / 2.0;
        let x = 3.0 * (1.0 - middle).powi(2) * middle * FIRST + 3.0 * (1.0 - middle) * middle.powi(2) * SECOND + middle.powi(3);
        if x < progress {
            low = middle;
        } else {
            high = middle;
        }
    }
    let t = (low + high) / 2.0;
    3.0 * (1.0 - t) * t.powi(2) + t.powi(3)
}

pub fn duty_at(level: u32, max_brightness: u32, elapsed: Duration) -> u32 {
    let level = level.clamp(1, max_brightness.max(1));
    let shifted = shifted(level, max_brightness);
    let cycle = elapsed.as_secs_f64() % (2.0 * HALF_PERIOD.as_secs_f64());
    let half = HALF_PERIOD.as_secs_f64();
    let progress = if cycle < half { cycle / half } else { (2.0 * half - cycle) / half };
    let duty = f64::from(shifted) + (f64::from(level) - f64::from(shifted)) * move_easing(progress);
    (duty.round() as u32).clamp(1, max_brightness.max(1))
}

#[derive(Debug)]
struct Active {
    level: u32,
    started: Instant,
    written: u32,
}

#[derive(Clone, Default)]
pub struct Sign {
    active: Arc<Mutex<Option<Active>>>,
}

impl Sign {
    fn lock(&self) -> MutexGuard<'_, Option<Active>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn active(&self) -> bool {
        self.lock().is_some()
    }

    pub fn start(&self, max_brightness: u32, now: Instant, read: impl FnOnce() -> u32, remember: impl FnOnce(u32), write: impl FnOnce(u32) -> bool) -> bool {
        let mut active = self.lock();
        if active.is_some() {
            return false;
        }
        let level = read().clamp(1, max_brightness.max(1));
        let written = shifted(level, max_brightness);
        remember(level);
        if !write(written) {
            return false;
        }
        *active = Some(Active { level, started: now, written });
        true
    }

    pub fn stop(&self, write: impl FnOnce(u32), forget: impl FnOnce()) -> bool {
        match self.lock().take() {
            Some(active) => {
                write(active.level);
                forget();
                true
            }
            None => false,
        }
    }

    pub fn write_level(&self, level: u32, max_brightness: u32, now: Instant, write: impl FnOnce(u32), remember: impl FnOnce(u32)) {
        let level = level.clamp(1, max_brightness.max(1));
        match self.lock().as_mut() {
            Some(active) => {
                active.level = level;
                remember(level);
                active.written = duty_at(level, max_brightness, now.saturating_duration_since(active.started));
                write(active.written);
            }
            None => write(level),
        }
    }

    pub fn frame(&self, max_brightness: u32, now: Instant, write: impl FnOnce(u32)) {
        if let Some(active) = self.lock().as_mut() {
            let duty = duty_at(active.level, max_brightness, now.saturating_duration_since(active.started));
            if duty != active.written {
                active.written = duty;
                write(duty);
            }
        }
    }

    pub fn read_level(&self, read: impl FnOnce() -> u32) -> u32 {
        let active = self.lock();
        let duty = read();
        match &*active {
            Some(active) if active.written == duty => active.level,
            _ => duty,
        }
    }
}

pub fn remember_level(path: &Path, level: u32) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{level}\n"))
}

pub fn forget_level(path: &Path) {
    let _ = fs::remove_file(path);
}

pub fn restore_level(path: &Path, write: impl FnOnce(u32)) -> Option<u32> {
    let level = fs::read_to_string(path).ok()?.trim().parse::<u32>().ok().filter(|level| *level >= 1);
    if let Some(level) = level {
        write(level);
    }
    forget_level(path);
    level
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const MAX: u32 = 1666;

    #[test]
    fn the_sign_drops_to_forty_percent_and_at_the_lowest_step_raises_to_two_and_a_half_times() {
        assert_eq!(shifted(1000, MAX), 400);
        assert_eq!(shifted(MAX, MAX), 666);
        assert_eq!(shifted(100, MAX), 40);
        assert_eq!(shifted(42, MAX), 17);
        assert_eq!(shifted(41, MAX), 103);
        assert_eq!(shifted(10, MAX), 25);
        assert_eq!(shifted(2, MAX), 5);
        assert_eq!(shifted(1, MAX), 3);
        assert_eq!(shifted(1, 2), 2);
    }

    #[test]
    fn the_sign_raises_whenever_forty_percent_would_fall_below_the_lowest_step_of_home_assistant() {
        assert_eq!(shifted(17, 255), 7);
        assert_eq!(shifted(7, 255), 3);
        assert_eq!(shifted(6, 255), 15);
        assert_eq!(shifted(5, 255), 13);
        let minimum = crate::brightness::duty_of_percent(crate::brightness::DEFAULT_MINIMUM, 255);
        assert_eq!(minimum, 13);
        assert_eq!(shifted(minimum, 255), 5);
        let minimum = crate::brightness::duty_of_percent(crate::brightness::DEFAULT_MINIMUM, MAX);
        assert_eq!(shifted(minimum, MAX), 33);
        for level in 1..=255 {
            let shifted = shifted(level, 255);
            assert!(shifted >= 3 && shifted != level, "{level}: {shifted}");
        }
    }

    #[test]
    fn the_breath_starts_at_the_shifted_level_and_takes_a_second_each_way() {
        let level = 1000;
        let at = |millis| duty_at(level, MAX, Duration::from_millis(millis));
        assert_eq!(at(0), 400);
        assert_eq!(at(1000), 1000);
        assert_eq!(at(2000), 400);
        assert_eq!(at(3000), 1000);
        assert_eq!(at(500), 700);
        assert!(at(100) < at(300) && at(300) < at(700) && at(1300) > at(1700));
    }

    #[test]
    fn the_breath_never_leaves_the_two_levels_and_never_reaches_dark() {
        for level in [1, 2, 5, 40, 833, MAX] {
            let (low, high) = (shifted(level, MAX).min(level), shifted(level, MAX).max(level));
            for millis in (0..6000).step_by(7) {
                let duty = duty_at(level, MAX, Duration::from_millis(millis));
                assert!((low..=high).contains(&duty) && duty >= 1, "{level} at {millis} ms: {duty}");
            }
        }
    }

    #[test]
    fn the_breath_moves_by_small_steps_and_never_flashes() {
        let mut before = duty_at(1000, MAX, Duration::ZERO);
        for frame in 1..240 {
            let duty = duty_at(1000, MAX, Duration::from_micros(16_667 * frame));
            assert!(duty.abs_diff(before) <= 30, "frame {frame}: {before} to {duty}");
            before = duty;
        }
    }

    #[test]
    fn start_writes_the_shifted_level_at_once_and_stop_writes_the_level_back() {
        let sign = Sign::default();
        let written = Cell::new(0);
        let now = Instant::now();
        let remembered = Cell::new(0);
        assert!(sign.start(MAX, now, || 833, |level| remembered.set(level), |duty| { written.set(duty); true }));
        assert_eq!(written.get(), 333);
        assert_eq!(remembered.get(), 833);
        assert!(sign.active());
        assert!(!sign.start(MAX, now, || panic!("a second start reads nothing"), |_| panic!("or remembers"), |_| panic!("or writes")));
        let forgotten = Cell::new(false);
        assert!(sign.stop(|duty| written.set(duty), || forgotten.set(true)));
        assert_eq!(written.get(), 833);
        assert!(forgotten.get());
        assert!(!sign.active());
        assert!(!sign.stop(|_| panic!("a stop without a sign writes nothing"), || panic!("or forgets")));
    }

    #[test]
    fn a_failed_first_write_leaves_no_sign() {
        let sign = Sign::default();
        assert!(!sign.start(MAX, Instant::now(), || 833, |_| {}, |_| false));
        assert!(!sign.active());
    }

    #[test]
    fn the_level_survives_the_death_of_the_agent_in_a_file() {
        let directory = std::env::temp_dir().join(format!("backlight-sign-{}", std::process::id()));
        let path = directory.join("level");
        remember_level(&path, 833).unwrap();
        let restored = Cell::new(0);
        assert_eq!(restore_level(&path, |duty| restored.set(duty)), Some(833));
        assert_eq!(restored.get(), 833);
        assert!(!path.exists());
        assert_eq!(restore_level(&path, |_| panic!("no file, no write")), None);
        std::fs::write(&path, "garbage\n").unwrap();
        assert_eq!(restore_level(&path, |_| panic!("an unreadable file writes nothing")), None);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn the_level_read_back_is_the_level_while_the_modulated_duty_stands() {
        let sign = Sign::default();
        let now = Instant::now();
        assert_eq!(sign.read_level(|| 833), 833);
        sign.start(MAX, now, || 833, |_| {}, |_| true);
        assert_eq!(sign.read_level(|| 333), 833);
        assert_eq!(sign.read_level(|| 500), 500);
        let written = Cell::new(0);
        sign.frame(MAX, now + Duration::from_millis(500), |duty| written.set(duty));
        assert_eq!(written.get(), duty_at(833, MAX, Duration::from_millis(500)));
        assert_eq!(sign.read_level(|| written.get()), 833);
        sign.stop(|_| {}, || {});
        assert_eq!(sign.read_level(|| written.get()), written.get());
    }

    #[test]
    fn a_new_level_during_the_sign_changes_the_level_it_returns_to() {
        let sign = Sign::default();
        let now = Instant::now();
        let written = Cell::new(0);
        sign.start(MAX, now, || 833, |_| {}, |duty| { written.set(duty); true });
        let remembered = Cell::new(0);
        sign.write_level(200, MAX, now, |duty| written.set(duty), |level| remembered.set(level));
        assert_eq!(remembered.get(), 200);
        assert_eq!(written.get(), 80);
        assert_eq!(sign.read_level(|| 80), 200);
        sign.write_level(1, MAX, now, |duty| written.set(duty), |level| remembered.set(level));
        assert_eq!(remembered.get(), 1);
        assert_eq!(written.get(), 3);
        sign.stop(|duty| written.set(duty), || {});
        assert_eq!(written.get(), 1);
    }

    #[test]
    fn without_a_sign_a_level_is_written_as_it_is_and_a_frame_writes_nothing() {
        let sign = Sign::default();
        let written = Cell::new(0);
        sign.write_level(700, MAX, Instant::now(), |duty| written.set(duty), |_| panic!("no sign, nothing to remember"));
        assert_eq!(written.get(), 700);
        sign.frame(MAX, Instant::now(), |_| panic!("no sign, no frame"));
    }

    #[test]
    fn a_frame_writes_only_when_the_duty_changes() {
        let sign = Sign::default();
        let now = Instant::now();
        sign.start(MAX, now, || 1000, |_| {}, |_| true);
        let writes = Cell::new(0);
        for _ in 0..5 {
            sign.frame(MAX, now, |_| writes.set(writes.get() + 1));
        }
        assert_eq!(writes.get(), 0);
        sign.frame(MAX, now + Duration::from_millis(400), |_| writes.set(writes.get() + 1));
        sign.frame(MAX, now + Duration::from_millis(400), |_| writes.set(writes.get() + 1));
        assert_eq!(writes.get(), 1);
    }
}
