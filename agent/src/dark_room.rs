use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::brightness::DARK_LUX;
use crate::device::Device;

const TICK: Duration = Duration::from_secs(1);
const LEAVE_LUX: f64 = 2.0 * DARK_LUX;
const MEDIAN_OF: usize = 9;
const SHORTEST_INTEGRATION_S: f64 = 0.189;
const DARK_HOLD: Duration = Duration::from_secs(60);
const LIGHT_HOLD: Duration = Duration::from_secs(5);
const MISSING: Duration = Duration::from_secs(10);
const STUCK: Duration = Duration::from_secs(24 * 60 * 60);

fn usable(lux: f64, step: f64, integration_s: f64) -> Option<f64> {
    let sees_darkness = step > 0.0 && step <= DARK_LUX && integration_s >= SHORTEST_INTEGRATION_S;
    (sees_darkness && lux.is_finite() && lux >= 0.0).then_some(lux)
}

fn median(readings: &VecDeque<f64>) -> Option<f64> {
    let mut sorted: Vec<f64> = readings.iter().copied().collect();
    sorted.sort_by(f64::total_cmp);
    sorted.get(sorted.len() / 2).copied()
}

#[derive(Default)]
struct Detector {
    dark: bool,
    recent: VecDeque<f64>,
    changing_since: Option<Instant>,
    read_at: Option<Instant>,
    unchanged: Option<(f64, Instant)>,
}

impl Detector {
    fn update(&mut self, lux: Option<f64>, now: Instant) -> Option<bool> {
        if self.read_at.is_some_and(|read_at| now.duration_since(read_at) >= MISSING) {
            *self = Detector { unchanged: self.unchanged, ..Detector::default() };
        }
        let Some(lux) = lux else {
            return self.known(now);
        };
        self.read_at = Some(now);
        if self.recent.len() == MEDIAN_OF {
            self.recent.pop_front();
        }
        self.recent.push_back(lux);
        if self.unchanged.is_none_or(|(value, _)| value != lux) {
            self.unchanged = Some((lux, now));
        }
        if self.stuck(now) {
            self.dark = false;
            self.changing_since = None;
            return None;
        }
        let (changing, hold) = if self.dark {
            (lux > LEAVE_LUX, LIGHT_HOLD)
        } else {
            (median(&self.recent).is_some_and(|median| median <= DARK_LUX), DARK_HOLD)
        };
        if !changing {
            self.changing_since = None;
        } else if now.duration_since(*self.changing_since.get_or_insert(now)) >= hold {
            self.dark = !self.dark;
            self.changing_since = None;
        }
        Some(self.dark)
    }

    fn known(&self, now: Instant) -> Option<bool> {
        (self.read_at.is_some() && !self.stuck(now)).then_some(self.dark)
    }

    fn stuck(&self, now: Instant) -> bool {
        self.unchanged.is_some_and(|(value, since)| value != 0.0 && now.duration_since(since) >= STUCK)
    }
}

struct Nightfall {
    dark: bool,
    light_since: Option<Instant>,
}

impl Nightfall {
    fn new() -> Nightfall {
        Nightfall { dark: true, light_since: None }
    }

    fn update(&mut self, dark: Option<bool>, lux: Option<f64>, now: Instant) -> bool {
        match (dark, lux) {
            (None, _) => self.light_since = None,
            (Some(_), Some(lux)) if lux <= LEAVE_LUX => self.light_since = None,
            (Some(dark), Some(_)) => {
                let since = *self.light_since.get_or_insert(now);
                if !dark && now.duration_since(since) >= LIGHT_HOLD {
                    self.dark = false;
                }
            }
            (Some(_), None) => {}
        }
        dark == Some(true) && !std::mem::replace(&mut self.dark, true)
    }
}

#[derive(Clone, Default)]
pub struct DarkRoom {
    state: Arc<Mutex<Option<bool>>>,
}

impl DarkRoom {
    pub fn get(&self) -> Option<bool> {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, dark: Option<bool>) {
        let before = std::mem::replace(&mut *self.state.lock().unwrap_or_else(PoisonError::into_inner), dark);
        if before != dark {
            crate::push::notify();
        }
    }
}

fn read(device: &Device) -> Option<f64> {
    usable(device.illuminance()?, device.illuminance_step()?, device.illuminance_integration_s()?)
}

pub fn run(device: Device) {
    let mut detector = Detector::default();
    let mut nightfall = Nightfall::new();
    loop {
        let lux = read(&device);
        let now = Instant::now();
        let dark = detector.update(lux, now);
        device.dark_room.set(dark);
        if nightfall.update(dark, lux, now) {
            device.brightness_control.clear_adjustment();
        }
        thread::sleep(TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRIVER_DEFAULT_STEP: f64 = 6.4;
    const PANEL_STEP: f64 = 0.1;
    const DRIVER_DEFAULT_INTEGRATION_S: f64 = 0.00074;
    const PANEL_INTEGRATION_S: f64 = 0.18944;

    struct Room {
        detector: Detector,
        now: Instant,
    }

    impl Room {
        fn new() -> Room {
            Room { detector: Detector::default(), now: Instant::now() }
        }

        fn dark() -> Room {
            let mut room = Room::new();
            assert_eq!(room.hold(Some(0.0), 60), Some(true));
            room
        }

        fn read(&mut self, lux: Option<f64>) -> Option<bool> {
            self.detector.update(lux, self.now)
        }

        fn after(&mut self, seconds: u64, lux: Option<f64>) -> Option<bool> {
            self.now += Duration::from_secs(seconds);
            self.read(lux)
        }

        fn hold(&mut self, lux: Option<f64>, seconds: u64) -> Option<bool> {
            let mut dark = self.read(lux);
            for _ in 0..seconds {
                dark = self.after(1, lux);
            }
            dark
        }
    }

    #[test]
    fn is_dark_after_one_minute_at_or_below_the_dark_end_of_the_auto_curve() {
        for lux in [0.0, DARK_LUX] {
            let mut room = Room::new();
            assert_eq!(room.hold(Some(lux), 59), Some(false));
            assert_eq!(room.after(1, Some(lux)), Some(true));
        }
    }

    #[test]
    fn is_not_dark_just_above_the_limit() {
        let mut room = Room::new();
        assert_eq!(room.hold(Some(DARK_LUX + PANEL_STEP), 600), Some(false));
    }

    #[test]
    fn up_to_four_seconds_of_light_do_not_start_the_minute_again() {
        let mut room = Room::new();
        assert_eq!(room.hold(Some(0.5), 30), Some(false));
        assert_eq!(room.after(1, Some(300.0)), Some(false));
        assert_eq!(room.hold(Some(300.0), 2), Some(false));
        assert_eq!(room.after(1, Some(0.5)), Some(false));
        assert_eq!(room.hold(Some(0.5), 25), Some(false));
        assert_eq!(room.after(1, Some(0.5)), Some(true));
    }

    #[test]
    fn five_seconds_of_light_start_the_minute_again() {
        let mut room = Room::new();
        assert_eq!(room.hold(Some(0.5), 30), Some(false));
        for _ in 0..5 {
            assert_eq!(room.after(1, Some(300.0)), Some(false));
        }
        for _ in 0..64 {
            assert_eq!(room.after(1, Some(0.5)), Some(false));
        }
        assert_eq!(room.after(1, Some(0.5)), Some(true));
    }

    #[test]
    fn noise_around_the_limit_does_not_keep_a_dark_room_from_being_dark() {
        let mut seed = 1u32;
        let mut counts = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % 13
        };
        let mut seconds = Vec::new();
        for _ in 0..200 {
            let mut room = Room::new();
            seconds.push((1..=3600).find(|_| room.after(1, Some(counts() as f64 * PANEL_STEP)) == Some(true)).unwrap_or(u32::MAX));
        }
        seconds.sort();
        assert!(seconds[190] <= 180, "{seconds:?}");
        assert!(seconds[199] <= 600, "{seconds:?}");
    }

    #[test]
    fn stays_dark_up_to_twice_the_limit() {
        let mut room = Room::dark();
        assert_eq!(room.hold(Some(LEAVE_LUX), 600), Some(true));
    }

    #[test]
    fn ends_after_five_seconds_of_light() {
        let mut room = Room::dark();
        assert_eq!(room.after(1, Some(LEAVE_LUX + PANEL_STEP)), Some(true));
        assert_eq!(room.after(4, Some(LEAVE_LUX + PANEL_STEP)), Some(true));
        assert_eq!(room.after(1, Some(LEAVE_LUX + PANEL_STEP)), Some(false));
        assert_eq!(room.hold(Some(0.0), 59), Some(false));
        assert_eq!(room.after(1, Some(0.0)), Some(true));
    }

    #[test]
    fn a_passing_light_does_not_end_it() {
        let mut room = Room::dark();
        for _ in 0..10 {
            assert_eq!(room.after(1, Some(300.0)), Some(true));
            assert_eq!(room.after(4, Some(300.0)), Some(true));
            assert_eq!(room.after(1, Some(0.0)), Some(true));
        }
    }

    #[test]
    fn is_unknown_without_a_sensor() {
        let mut room = Room::new();
        assert_eq!(room.hold(None, 600), None);
    }

    #[test]
    fn a_short_gap_in_the_readings_changes_nothing() {
        let mut room = Room::new();
        assert_eq!(room.hold(Some(0.0), 30), Some(false));
        assert_eq!(room.hold(None, 9), Some(false));
        assert_eq!(room.hold(Some(0.0), 20), Some(false));
        assert_eq!(room.after(1, Some(0.0)), Some(true));
        let mut room = Room::dark();
        assert_eq!(room.hold(None, 9), Some(true));
        assert_eq!(room.read(Some(0.0)), Some(true));
    }

    #[test]
    fn is_unknown_once_the_readings_are_missing_and_needs_a_new_minute() {
        let mut room = Room::dark();
        assert_eq!(room.hold(None, 9), Some(true));
        assert_eq!(room.after(1, None), None);
        assert_eq!(room.hold(Some(0.0), 59), Some(false));
        assert_eq!(room.after(1, Some(0.0)), Some(true));
    }

    #[test]
    fn readings_before_a_gap_do_not_count_after_it() {
        let mut room = Room::new();
        assert_eq!(room.hold(Some(300.0), 60), Some(false));
        assert_eq!(room.hold(None, 10), None);
        assert_eq!(room.hold(Some(0.0), 59), Some(false));
        assert_eq!(room.after(1, Some(0.0)), Some(true));
    }

    #[test]
    fn a_gap_without_any_update_does_not_count_as_darkness() {
        let mut room = Room::new();
        assert_eq!(room.read(Some(0.0)), Some(false));
        assert_eq!(room.after(3600, Some(0.0)), Some(false));
    }

    #[test]
    fn a_reading_other_than_zero_that_never_changes_is_unknown_after_a_day() {
        for (stuck_at, before) in [(0.5, true), (50.0, false)] {
            let mut room = Room::new();
            assert_eq!(room.hold(Some(stuck_at), STUCK.as_secs() - 1), Some(before));
            assert_eq!(room.after(1, Some(stuck_at)), None);
            assert_eq!(room.after(1, None), None);
            assert_eq!(room.hold(Some(stuck_at), 3600), None);
        }
    }

    #[test]
    fn a_stuck_reading_stays_unknown_after_a_gap() {
        let mut room = Room::new();
        assert_eq!(room.hold(Some(0.5), STUCK.as_secs()), None);
        assert_eq!(room.hold(None, 60), None);
        assert_eq!(room.hold(Some(0.5), 3600), None);
    }

    #[test]
    fn a_room_at_a_constant_zero_stays_dark_for_days() {
        let mut room = Room::dark();
        assert_eq!(room.hold(Some(0.0), 3 * STUCK.as_secs()), Some(true));
    }

    #[test]
    fn a_stuck_sensor_counts_again_once_its_reading_changes() {
        let mut room = Room::new();
        assert_eq!(room.hold(Some(0.5), STUCK.as_secs()), None);
        assert_eq!(room.hold(Some(0.6), 59), Some(false));
        assert_eq!(room.after(1, Some(0.6)), Some(true));
    }

    #[test]
    fn a_dark_room_whose_reading_moves_stays_dark_for_days() {
        let mut room = Room::dark();
        for _ in 0..3 {
            assert_eq!(room.hold(Some(0.5), 80_000), Some(true));
            assert_eq!(room.after(1, Some(PANEL_STEP)), Some(true));
        }
    }

    #[test]
    fn a_sensor_that_cannot_see_darkness_is_not_used() {
        assert_eq!(usable(0.0, PANEL_STEP, PANEL_INTEGRATION_S), Some(0.0));
        assert_eq!(usable(0.0, DARK_LUX, SHORTEST_INTEGRATION_S), Some(0.0));
        assert_eq!(usable(0.0, DRIVER_DEFAULT_STEP, PANEL_INTEGRATION_S), None);
        assert_eq!(usable(0.0, PANEL_STEP, DRIVER_DEFAULT_INTEGRATION_S), None);
        assert_eq!(usable(0.0, PANEL_STEP, 0.09472), None);
        assert_eq!(usable(0.0, 0.0, PANEL_INTEGRATION_S), None);
    }

    #[test]
    fn a_reading_that_is_no_light_level_is_not_used() {
        for lux in [-0.1, f64::NAN, f64::INFINITY] {
            assert_eq!(usable(lux, PANEL_STEP, PANEL_INTEGRATION_S), None);
        }
    }

    const LIT: Option<f64> = Some(300.0);
    const DARK: Option<f64> = Some(0.0);

    fn nightfalls(periods: &[(Option<f64>, u64)]) -> Vec<usize> {
        let mut room = Room::new();
        let mut nightfall = Nightfall::new();
        let mut count = |lux, seconds| (0..seconds).filter(|_| nightfall.update(room.after(1, lux), lux, room.now)).count();
        periods.iter().map(|(lux, seconds)| count(*lux, *seconds)).collect()
    }

    #[test]
    fn night_falls_once_each_evening() {
        assert_eq!(nightfalls(&[(LIT, 600), (DARK, 600), (LIT, 600), (DARK, 600)]), [0, 1, 0, 1]);
    }

    #[test]
    fn night_does_not_fall_again_after_a_gap_at_night() {
        assert_eq!(nightfalls(&[(LIT, 600), (DARK, 600), (None, 60), (DARK, 600)]), [0, 1, 0, 0]);
        assert_eq!(nightfalls(&[(LIT, 600), (DARK, 600), (None, 60), (DARK, 600), (LIT, 600), (DARK, 600)]), [0, 1, 0, 0, 0, 1]);
    }

    #[test]
    fn night_falls_in_the_evening_after_a_gap_by_day() {
        assert_eq!(nightfalls(&[(LIT, 600), (None, 60), (LIT, 600), (DARK, 600)]), [0, 0, 0, 1]);
    }

    #[test]
    fn night_falls_after_a_gap_over_dusk() {
        assert_eq!(nightfalls(&[(LIT, 600), (None, 3600), (DARK, 600)]), [0, 0, 1]);
    }

    #[test]
    fn night_does_not_fall_after_a_start_in_a_dark_room() {
        assert_eq!(nightfalls(&[(DARK, 600), (LIT, 600), (DARK, 600)]), [0, 0, 1]);
        assert_eq!(nightfalls(&[(None, 5), (DARK, 600)]), [0, 0]);
    }

    #[test]
    fn night_does_not_fall_again_after_a_flash_of_light_at_night() {
        for flash in 1..=5 {
            assert_eq!(nightfalls(&[(LIT, 600), (DARK, 600), (None, 60), (LIT, flash), (DARK, 600)]), [0, 1, 0, 0, 0], "{flash}");
            assert_eq!(nightfalls(&[(LIT, flash), (DARK, 600)]), [0, 0], "{flash}");
            assert_eq!(nightfalls(&[(DARK, 3), (LIT, flash), (DARK, 1), (LIT, flash), (DARK, 600)]), [0, 0, 0, 0, 0], "{flash}");
        }
    }

    #[test]
    fn night_falls_again_after_five_seconds_of_light() {
        assert_eq!(nightfalls(&[(LIT, 600), (DARK, 600), (None, 60), (LIT, 6), (DARK, 600)]), [0, 1, 0, 0, 1]);
        assert_eq!(nightfalls(&[(LIT, 600), (DARK, 600), (LIT, 6), (DARK, 600)]), [0, 1, 0, 1]);
    }

    #[test]
    fn night_does_not_fall_again_without_a_reading_above_twice_the_limit() {
        assert_eq!(nightfalls(&[(LIT, 600), (DARK, 600), (None, 60), (Some(LEAVE_LUX), 600), (DARK, 600)]), [0, 1, 0, 0, 0]);
    }
}
