use std::time::{Duration, Instant};

pub const HOLD: Duration = Duration::from_millis(50);
pub const FADE: Duration = Duration::from_millis(150);
pub const FRAME: Duration = Duration::from_micros(16_667);
pub const GUARD: Duration = Duration::from_secs(1);
pub const LEVELS: usize = 32;

pub fn level_alpha(level: usize) -> u8 {
    (255 - 255 * level.min(LEVELS - 1) / (LEVELS - 1)) as u8
}

pub fn nearest_level(alpha: u8) -> usize {
    ((255 - alpha as usize) * (LEVELS - 1) + 127) / 255
}

pub fn black_alpha(alpha: u8) -> u8 {
    level_alpha(nearest_level(alpha))
}

pub fn premultiply(rgba: &[u8], alpha: u8, bgra: &mut [u8]) {
    let scale = |channel: u8| ((channel as u32 * alpha as u32 + 127) / 255) as u8;
    for (source, target) in rgba.as_chunks::<4>().0.iter().zip(bgra.as_chunks_mut::<4>().0) {
        *target = [scale(source[2]), scale(source[1]), scale(source[0]), alpha];
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Hide {
    started: Instant,
    black: bool,
}

impl Hide {
    pub fn start(now: Instant, black: bool) -> Hide {
        Hide { started: now, black }
    }

    pub fn alpha(&self, now: Instant) -> Option<u8> {
        let elapsed = now.saturating_duration_since(self.started);
        let Some(fading) = elapsed.checked_sub(HOLD) else {
            return Some(255);
        };
        if fading >= FADE {
            return None;
        }
        let frame_end = (FRAME * (fading.as_nanos() / FRAME.as_nanos() + 1) as u32).min(FADE);
        let left = 1.0 - frame_end.as_secs_f32() / FADE.as_secs_f32();
        let alpha = (255.0 * left.powi(3)).round() as u8;
        Some(if self.black { black_alpha(alpha) } else { alpha })
    }

    pub fn phase(&self, now: Instant) -> &'static str {
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed < HOLD {
            "hold"
        } else if elapsed < HOLD + FADE {
            "fade"
        } else {
            "guard"
        }
    }

    pub fn guarding(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) < GUARD
    }

    pub fn next_change(&self, now: Instant) -> Option<Duration> {
        let elapsed = now.saturating_duration_since(self.started);
        match elapsed.checked_sub(HOLD) {
            None => Some(HOLD - elapsed),
            Some(fading) if fading >= FADE => GUARD.checked_sub(elapsed).filter(|left| !left.is_zero()),
            Some(fading) => {
                let into_frame = Duration::from_nanos((fading.as_nanos() % FRAME.as_nanos()) as u64);
                Some((FRAME - into_frame).min(FADE - fading))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_the_frame_then_eases_out_and_ends_after_the_fade() {
        let start = Instant::now();
        let hide = Hide::start(start, false);
        let at = |milliseconds: u64| hide.alpha(start + Duration::from_millis(milliseconds));
        assert_eq!(at(0), Some(255));
        assert_eq!(at(49), Some(255));
        assert_eq!(at(50), Some(179));
        assert_eq!(at(125), Some(22));
        assert_eq!(at(117), at(120));
        assert_eq!(at(199), Some(0));
        assert_eq!(at(200), None);
        let alphas: Vec<u8> = (50..200).map(|milliseconds| at(milliseconds).unwrap()).collect();
        assert!(alphas.windows(2).all(|pair| pair[0] >= pair[1]), "{alphas:?}");
        let first_frame = 255 - at(50).unwrap();
        let last_frame = at(166).unwrap() - at(183).unwrap();
        assert!(first_frame > 10 * last_frame, "{first_frame} then {last_frame}");
    }

    #[test]
    fn steps_once_a_frame_from_the_end_of_the_hold() {
        let start = Instant::now();
        let hide = Hide::start(start, false);
        assert_eq!(hide.next_change(start), Some(HOLD));
        assert_eq!(hide.next_change(start + Duration::from_millis(30)), Some(Duration::from_millis(20)));
        assert_eq!(hide.next_change(start + HOLD), Some(FRAME));
        let mut now = start;
        let mut steps = 0;
        while hide.alpha(now).is_some() {
            steps += 1;
            now += hide.next_change(now).unwrap();
        }
        assert_eq!(now.duration_since(start), HOLD + FADE);
        assert_eq!(steps, 1 + FADE.as_nanos().div_ceil(FRAME.as_nanos()) as usize);
        assert_eq!(hide.next_change(now), Some(GUARD - HOLD - FADE));
        assert_eq!(hide.next_change(start + GUARD), None);
    }

    #[test]
    fn guards_for_a_second_from_the_start() {
        let start = Instant::now();
        let hide = Hide::start(start, false);
        assert!(hide.guarding(start));
        assert!(hide.guarding(start + HOLD + FADE));
        assert!(hide.guarding(start + GUARD - Duration::from_millis(1)));
        assert!(!hide.guarding(start + GUARD));
        assert_eq!(hide.phase(start + Duration::from_millis(49)), "hold");
        assert_eq!(hide.phase(start + HOLD), "fade");
        assert_eq!(hide.phase(start + HOLD + FADE), "guard");
    }

    #[test]
    fn the_black_levels_cover_every_alpha_closely() {
        assert_eq!(level_alpha(0), 255);
        assert_eq!(level_alpha(LEVELS - 1), 0);
        let alphas: Vec<u8> = (0..LEVELS).map(level_alpha).collect();
        assert!(alphas.windows(2).all(|pair| pair[0] > pair[1]), "{alphas:?}");
        for alpha in 0..=255u8 {
            let shown = level_alpha(nearest_level(alpha));
            assert!(shown.abs_diff(alpha) <= 5, "{alpha} shown as {shown}");
        }
        assert_eq!(nearest_level(255), 0);
    }

    #[test]
    fn black_fades_through_its_levels_and_reaches_zero_once() {
        let start = Instant::now();
        let hide = Hide::start(start, true);
        let mut now = start;
        let mut alphas = Vec::new();
        while let Some(alpha) = hide.alpha(now) {
            if alphas.last() != Some(&alpha) {
                alphas.push(alpha);
            }
            now += hide.next_change(now).unwrap();
        }
        assert_eq!(alphas, vec![255, 181, 124, 75, 42, 25, 9, 0]);
        assert!(alphas.iter().all(|alpha| level_alpha(nearest_level(*alpha)) == *alpha));
    }

    #[test]
    fn premultiplies_into_bgra() {
        let rgba = [200, 100, 50, 255, 255, 255, 255, 255];
        let mut bgra = [0; 8];
        premultiply(&rgba, 255, &mut bgra);
        assert_eq!(bgra, [50, 100, 200, 255, 255, 255, 255, 255]);
        premultiply(&rgba, 128, &mut bgra);
        assert_eq!(bgra, [25, 50, 100, 128, 128, 128, 128, 128]);
        premultiply(&rgba, 0, &mut bgra);
        assert_eq!(bgra, [0; 8]);
    }
}
