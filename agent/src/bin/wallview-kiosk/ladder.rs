use std::path::Path;

pub const WINDOW: i64 = 600;
pub const RESET_AFTER: i64 = 1800;
pub const FRESH_AFTER_FAILED: u32 = 3;
pub const FALLBACK_FAILED: usize = 5;
pub const FALLBACK_CAGE: usize = 3;
pub const FAILING_STARTS: usize = 3;
pub const MIN_DELAY: u64 = 2;
pub const MAX_DELAY: u64 = 60;

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Restart,
    FreshProfile,
    Fallback,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ladder {
    pub failed: Vec<i64>,
    pub consecutive: u32,
    pub fresh_for_failures: bool,
    pub cage: Vec<i64>,
    pub restarts: Vec<i64>,
    pub ready_fresh_done: bool,
    pub last_loaded: Option<i64>,
}

fn recent(times: &mut Vec<i64>, now: i64) -> usize {
    times.retain(|at| now - at < WINDOW);
    times.len()
}

impl Ladder {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).map(|text| Self::parse(&text)).unwrap_or_default()
    }

    pub fn parse(text: &str) -> Self {
        let mut ladder = Self::default();
        for line in text.lines() {
            let mut words = line.split(' ');
            let key = words.next().unwrap_or("");
            let numbers: Vec<i64> = words.filter_map(|word| word.parse().ok()).collect();
            match key {
                "failed" => ladder.failed = numbers,
                "consecutive" => ladder.consecutive = numbers.first().map_or(0, |count| *count as u32),
                "fresh-for-failures" => ladder.fresh_for_failures = numbers.first() == Some(&1),
                "cage" => ladder.cage = numbers,
                "restarts" => ladder.restarts = numbers,
                "ready-fresh" => ladder.ready_fresh_done = numbers.first() == Some(&1),
                "loaded" => ladder.last_loaded = numbers.first().copied(),
                _ => {}
            }
        }
        ladder
    }

    pub fn render(&self) -> String {
        let list = |times: &[i64]| times.iter().map(|at| format!(" {at}")).collect::<String>();
        format!(
            "failed{}\nconsecutive {}\nfresh-for-failures {}\ncage{}\nrestarts{}\nready-fresh {}\nloaded{}\n",
            list(&self.failed),
            self.consecutive,
            u8::from(self.fresh_for_failures),
            list(&self.cage),
            list(&self.restarts),
            u8::from(self.ready_fresh_done),
            list(self.last_loaded.as_slice())
        )
    }

    pub fn failed_start(&mut self, now: i64) -> Step {
        self.failed.push(now);
        self.consecutive += 1;
        let failed = recent(&mut self.failed, now);
        if recent(&mut self.cage, now) >= FALLBACK_CAGE {
            return Step::Fallback;
        }
        if self.consecutive >= FRESH_AFTER_FAILED && !self.fresh_for_failures {
            self.fresh_for_failures = true;
            return Step::FreshProfile;
        }
        if failed >= FALLBACK_FAILED {
            return Step::Fallback;
        }
        Step::Restart
    }

    pub fn launch_failed(&mut self, now: i64) -> bool {
        self.failed.push(now);
        recent(&mut self.failed, now) >= FALLBACK_FAILED || recent(&mut self.cage, now) >= FALLBACK_CAGE
    }

    pub fn cage_failed(&mut self, now: i64) -> bool {
        self.cage.push(now);
        recent(&mut self.cage, now) >= FALLBACK_CAGE
    }

    pub fn failing(&self, now: i64) -> bool {
        let since_loaded = |at: &i64| self.last_loaded.is_none_or(|loaded| *at >= loaded);
        self.failed.iter().filter(|at| now - **at < WINDOW && since_loaded(at)).count() >= FAILING_STARTS
    }

    pub fn loaded(&mut self, now: i64) {
        self.consecutive = 0;
        self.last_loaded = Some(now);
    }

    pub fn restart_delay(&mut self, now: i64) -> u64 {
        self.restarts.push(now);
        let count = recent(&mut self.restarts, now) as u32;
        (MIN_DELAY << (count.saturating_sub(1)).min(5)).min(MAX_DELAY)
    }

    pub fn on_dashboard(&mut self, seconds: i64) -> bool {
        if seconds < RESET_AFTER || (self.failed.is_empty() && self.consecutive == 0 && self.cage.is_empty() && self.restarts.is_empty() && !self.fresh_for_failures) {
            return false;
        }
        let ready_fresh_done = self.ready_fresh_done;
        *self = Self { ready_fresh_done, ..Self::default() };
        true
    }

    pub fn take_ready_fresh(&mut self) -> bool {
        !std::mem::replace(&mut self.ready_fresh_done, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_failed_starts_give_a_fresh_profile_and_five_the_fallback() {
        let mut ladder = Ladder::default();
        assert_eq!(ladder.failed_start(0), Step::Restart);
        assert_eq!(ladder.failed_start(10), Step::Restart);
        assert_eq!(ladder.failed_start(20), Step::FreshProfile);
        assert_eq!(ladder.failed_start(30), Step::Restart);
        assert_eq!(ladder.failed_start(40), Step::Fallback);
    }

    #[test]
    fn launch_failures_do_not_skip_the_fresh_profile() {
        let mut ladder = Ladder::default();
        assert!(!ladder.launch_failed(0));
        assert!(!ladder.launch_failed(10));
        assert_eq!(ladder.failed_start(20), Step::Restart);
        assert_eq!(ladder.failed_start(30), Step::Restart);
        assert_eq!(ladder.failed_start(40), Step::FreshProfile);
        assert_eq!(ladder.failed_start(50), Step::Fallback);
    }

    #[test]
    fn failed_starts_outside_ten_minutes_do_not_fall_back() {
        let mut ladder = Ladder::default();
        for at in [0, 200, 400, 600, 800, 1000] {
            assert_ne!(ladder.failed_start(at), Step::Fallback);
        }
        ladder.loaded(1100);
        assert_eq!(ladder.consecutive, 0);
    }

    #[test]
    fn launch_failures_count_toward_the_fallback_but_not_the_fresh_profile() {
        let mut ladder = Ladder::default();
        for at in 0..4 {
            assert!(!ladder.launch_failed(at));
        }
        assert_eq!(ladder.consecutive, 0);
        assert!(!ladder.fresh_for_failures);
        assert!(ladder.launch_failed(4));
        let mut later = Ladder::default();
        later.launch_failed(0);
        later.launch_failed(1);
        assert_eq!(later.failed_start(2), Step::Restart);
    }

    #[test]
    fn three_failed_starts_or_launches_in_ten_minutes_are_failing() {
        let mut ladder = Ladder::default();
        ladder.failed_start(0);
        ladder.launch_failed(100);
        assert!(!ladder.failing(200));
        ladder.failed_start(300);
        assert!(ladder.failing(300));
        assert!(ladder.failing(599));
        assert!(!ladder.failing(600));
        ladder.loaded(305);
        assert!(!Ladder::parse(&ladder.render()).failing(305));
        ladder.launch_failed(310);
        assert!(!Ladder::parse(&ladder.render()).failing(310));
        ladder.failed_start(320);
        ladder.launch_failed(330);
        assert!(Ladder::parse(&ladder.render()).failing(330));
    }

    #[test]
    fn cage_failures_fall_back_on_the_next_step() {
        let mut ladder = Ladder::default();
        assert!(!ladder.cage_failed(0));
        assert!(!ladder.cage_failed(1));
        assert!(ladder.cage_failed(2));
        assert_eq!(ladder.failed_start(3), Step::Fallback);
    }

    #[test]
    fn restarts_back_off_and_recover() {
        let mut ladder = Ladder::default();
        let delays: Vec<u64> = (0..8).map(|at| ladder.restart_delay(at)).collect();
        assert_eq!(delays, vec![2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(ladder.restart_delay(10_000), 2);
    }

    #[test]
    fn thirty_minutes_on_the_dashboard_reset_everything_but_the_ready_fresh_profile() {
        let mut ladder = Ladder::default();
        ladder.failed_start(0);
        ladder.cage_failed(0);
        assert!(ladder.take_ready_fresh());
        assert!(!ladder.on_dashboard(RESET_AFTER - 1));
        assert!(ladder.on_dashboard(RESET_AFTER));
        assert_eq!(ladder, Ladder { ready_fresh_done: true, ..Ladder::default() });
        assert!(!ladder.on_dashboard(RESET_AFTER));
        assert!(!ladder.take_ready_fresh());
    }

    #[test]
    fn round_trips_through_its_file_format() {
        let mut ladder = Ladder::default();
        ladder.failed_start(5);
        ladder.cage_failed(6);
        ladder.restart_delay(7);
        ladder.take_ready_fresh();
        ladder.loaded(8);
        assert_eq!(Ladder::parse(&ladder.render()), ladder);
        assert_eq!(Ladder::parse("garbage\nfailed x 3\n").failed, vec![3]);
    }
}
