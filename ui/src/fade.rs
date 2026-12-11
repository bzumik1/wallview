use std::time::{Duration, Instant};

pub const HOLD: Duration = Duration::from_millis(50);
pub const FADE: Duration = Duration::from_millis(150);
pub const LEVELS: usize = 9;

pub fn alpha(level: usize) -> u8 {
    (255 * (LEVELS - level.min(LEVELS)) / LEVELS) as u8
}

#[derive(Clone, Copy, Debug)]
pub struct Hide {
    started: Instant,
}

impl Hide {
    pub fn start(now: Instant) -> Hide {
        Hide { started: now }
    }

    pub fn level(&self, now: Instant) -> Option<usize> {
        let elapsed = now.saturating_duration_since(self.started);
        let Some(fading) = elapsed.checked_sub(HOLD) else {
            return Some(0);
        };
        if fading >= FADE {
            return None;
        }
        Some(1 + (fading.as_nanos() * (LEVELS as u128 - 1) / FADE.as_nanos()) as usize)
    }

    pub fn next_change(&self, now: Instant) -> Duration {
        let elapsed = now.saturating_duration_since(self.started);
        let Some(fading) = elapsed.checked_sub(HOLD) else {
            return HOLD - elapsed;
        };
        let step = FADE / (LEVELS as u32 - 1);
        let next = (fading.as_nanos() / step.as_nanos() + 1) as u32;
        (step * next).saturating_sub(fading)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_black_then_fades_in_even_steps_and_ends_after_the_fade() {
        let start = Instant::now();
        let hide = Hide::start(start);
        let at = |milliseconds: u64| hide.level(start + Duration::from_millis(milliseconds));
        assert_eq!(at(0), Some(0));
        assert_eq!(at(49), Some(0));
        assert_eq!(at(50), Some(1));
        assert_eq!(at(68), Some(1));
        assert_eq!(at(69), Some(2));
        assert_eq!(at(199), Some(LEVELS - 1));
        assert_eq!(at(200), None);
        let mut last = 0;
        for milliseconds in 0..200 {
            let level = at(milliseconds).unwrap();
            assert!(level == last || level == last + 1, "{milliseconds} ms: {last} to {level}");
            last = level;
        }
        assert_eq!(last, LEVELS - 1);
    }

    #[test]
    fn the_levels_go_from_opaque_to_nearly_clear() {
        assert_eq!(alpha(0), 255);
        let alphas: Vec<u8> = (0..LEVELS).map(alpha).collect();
        assert!(alphas.windows(2).all(|pair| pair[0] > pair[1]), "{alphas:?}");
        assert!(alpha(LEVELS - 1) > 0);
        assert_eq!(alpha(LEVELS), 0);
    }

    #[test]
    fn wakes_up_at_each_step() {
        let start = Instant::now();
        let hide = Hide::start(start);
        assert_eq!(hide.next_change(start), HOLD);
        assert_eq!(hide.next_change(start + Duration::from_millis(30)), Duration::from_millis(20));
        let step = FADE / (LEVELS as u32 - 1);
        assert_eq!(hide.next_change(start + HOLD), step);
        let mut now = start;
        let mut levels = Vec::new();
        while let Some(level) = hide.level(now) {
            levels.push(level);
            now += hide.next_change(now);
        }
        assert_eq!(levels, (0..LEVELS).collect::<Vec<_>>());
        assert_eq!(now.duration_since(start), HOLD + FADE);
    }
}
