use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::screensaver::Sleep;

pub const WINDOW: Duration = Duration::from_secs(2);

pub type View = (Sleep, u64);

pub fn can_show(lit: bool, sleep: Sleep, clock_known: impl FnOnce() -> bool) -> bool {
    lit && (sleep != Sleep::Clock || clock_known())
}

static NEXT_PERIOD: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Closed,
    Late,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Inactive,
    Dark,
    Unseen(Cause),
    Awaiting,
    Confirmed(Instant),
}

impl Verdict {
    pub fn streams(self) -> bool {
        matches!(self, Verdict::Awaiting | Verdict::Confirmed(_))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Observation {
    pub active: bool,
    pub lit: bool,
    pub published: bool,
    pub confirmed: Option<(Instant, u64)>,
    pub connected: Option<Instant>,
    pub left: u64,
    pub view: View,
}

#[derive(Debug)]
struct Period {
    id: u64,
    started: Instant,
    accepted: Option<Instant>,
}

impl Period {
    fn begin(now: Instant) -> Period {
        Period { id: NEXT_PERIOD.fetch_add(1, Ordering::SeqCst), started: now, accepted: None }
    }
}

#[derive(Debug)]
struct Epoch {
    connected: Option<Instant>,
    left: u64,
    view: View,
    period: Option<Period>,
    lost: Option<Cause>,
    seen: bool,
}

#[derive(Debug, Default)]
pub struct Badge {
    epoch: Option<Epoch>,
}

impl Badge {
    pub fn period(&self) -> Option<u64> {
        self.epoch.as_ref().and_then(|epoch| epoch.period.as_ref()).map(|period| period.id)
    }

    pub fn step(&mut self, now: Instant, observation: Observation) -> Verdict {
        if !observation.active {
            self.epoch = None;
            return Verdict::Inactive;
        }
        if !observation.lit {
            self.epoch = None;
            return Verdict::Dark;
        }
        let epoch = self.epoch.get_or_insert(Epoch { connected: observation.connected, left: observation.left, view: observation.view, period: None, lost: None, seen: false });
        if epoch.view != observation.view {
            epoch.view = observation.view;
            epoch.period = None;
            epoch.lost = None;
            epoch.seen = false;
        }
        if epoch.connected != observation.connected {
            epoch.connected = observation.connected;
            epoch.period = None;
            epoch.lost = None;
            epoch.seen = false;
            if observation.connected.is_some() {
                epoch.left = observation.left;
            }
        }
        if observation.connected.is_none() && observation.left > epoch.left {
            epoch.period = None;
            epoch.lost = Some(Cause::Closed);
        }
        if let Some(cause) = epoch.lost {
            return Verdict::Unseen(cause);
        }
        if !observation.published {
            epoch.period = None;
            return Verdict::Awaiting;
        }
        let period = epoch.period.get_or_insert_with(|| Period::begin(now));
        if period.accepted.is_none() {
            period.accepted = observation.confirmed.filter(|(at, id)| *id == period.id && *at <= period.started + WINDOW).map(|(at, _)| at);
            epoch.seen |= period.accepted.is_some();
        }
        if let Some(at) = period.accepted {
            Verdict::Confirmed(at)
        } else if now < period.started + WINDOW {
            Verdict::Awaiting
        } else if std::mem::take(&mut epoch.seen) {
            *period = Period::begin(now);
            Verdict::Awaiting
        } else {
            epoch.period = None;
            epoch.lost = Some(Cause::Late);
            Verdict::Unseen(Cause::Late)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screensaver::Sleep;

    const DASHBOARD: View = (Sleep::None, 1);
    const CLOCK: View = (Sleep::Clock, 2);

    fn at(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    fn watching(published: bool, confirmed: Option<(Instant, u64)>, connected: Option<Instant>, left: u64) -> Observation {
        Observation { active: true, lit: true, published, confirmed, connected, left, view: DASHBOARD }
    }

    fn period(badge: &Badge) -> u64 {
        badge.period().unwrap()
    }

    #[test]
    fn nothing_streams_for_real_until_the_period_is_confirmed_with_its_own_id() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let connected = Some(at(start, 0));
        assert_eq!(badge.step(start, watching(true, None, connected, 0)), Verdict::Awaiting);
        let id = period(&badge);
        assert_eq!(badge.step(at(start, 100), watching(true, Some((at(start, 90), id + 1)), connected, 0)), Verdict::Awaiting);
        assert_eq!(badge.step(at(start, 1500), watching(true, None, connected, 0)), Verdict::Awaiting);
        assert_eq!(badge.step(at(start, 1999), watching(true, Some((at(start, 1990), id)), connected, 0)), Verdict::Confirmed(at(start, 1990)));
        assert_eq!(badge.step(at(start, 5000), watching(true, None, connected, 0)), Verdict::Confirmed(at(start, 1990)));
    }

    #[test]
    fn the_window_starts_when_the_line_first_says_wake() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let connected = Some(at(start, 0));
        assert_eq!(badge.step(start, watching(false, None, connected, 0)), Verdict::Awaiting);
        assert_eq!(badge.step(at(start, 9000), watching(false, None, connected, 0)), Verdict::Awaiting);
        assert_eq!(badge.period(), None);
        assert_eq!(badge.step(at(start, 9100), watching(true, None, connected, 0)), Verdict::Awaiting);
        let id = period(&badge);
        assert_eq!(badge.step(at(start, 11099), watching(true, None, connected, 0)), Verdict::Awaiting);
        assert_eq!(badge.step(at(start, 11100), watching(true, None, connected, 0)), Verdict::Unseen(Cause::Late));
        assert_eq!(badge.period(), None);
        assert_eq!(badge.step(at(start, 11200), watching(true, Some((at(start, 11150), id)), connected, 0)), Verdict::Unseen(Cause::Late));
    }

    #[test]
    fn a_late_confirmation_never_counts_and_the_next_connection_gets_a_new_window() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let connected = Some(at(start, 0));
        badge.step(start, watching(true, None, connected, 0));
        let id = period(&badge);
        assert_eq!(badge.step(at(start, 2000), watching(true, None, connected, 0)), Verdict::Unseen(Cause::Late));
        assert_eq!(badge.step(at(start, 2500), watching(true, Some((at(start, 2400), id)), connected, 0)), Verdict::Unseen(Cause::Late));
        assert_eq!(badge.step(at(start, 9000), watching(false, None, None, 1)), Verdict::Unseen(Cause::Closed));
        let next = Some(at(start, 9100));
        assert_eq!(badge.step(at(start, 9100), watching(true, None, next, 1)), Verdict::Awaiting);
        let id = period(&badge);
        assert_eq!(badge.step(at(start, 9200), watching(true, Some((at(start, 9150), id)), next, 1)), Verdict::Confirmed(at(start, 9150)));
        assert_eq!(badge.step(at(start, 11200), watching(true, None, next, 1)), Verdict::Confirmed(at(start, 9150)));
    }

    #[test]
    fn a_ui_that_connects_late_gets_its_own_window() {
        let start = Instant::now();
        let mut badge = Badge::default();
        assert_eq!(badge.step(start, watching(true, None, None, 0)), Verdict::Awaiting);
        assert_eq!(badge.step(at(start, 2000), watching(true, None, None, 0)), Verdict::Unseen(Cause::Late));
        let connected = Some(at(start, 7000));
        assert_eq!(badge.step(at(start, 7000), watching(true, None, connected, 0)), Verdict::Awaiting);
        let id = period(&badge);
        assert_eq!(badge.step(at(start, 8900), watching(true, Some((at(start, 8900), id)), connected, 0)), Verdict::Confirmed(at(start, 8900)));
    }

    #[test]
    fn a_clock_screensaver_without_a_time_is_black_and_shows_no_badge() {
        assert!(!can_show(true, Sleep::Clock, || false));
        assert!(can_show(true, Sleep::Clock, || true));
        assert!(can_show(true, Sleep::None, || false));
        assert!(!can_show(false, Sleep::None, || true));
    }

    #[test]
    fn the_close_of_the_connection_stops_the_stream_and_names_its_cause() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let connected = Some(at(start, 0));
        badge.step(start, watching(true, None, connected, 0));
        let id = period(&badge);
        assert!(badge.step(at(start, 100), watching(true, Some((at(start, 50), id)), connected, 0)).streams());
        assert_eq!(badge.step(at(start, 200), watching(true, None, None, 1)), Verdict::Unseen(Cause::Closed));
        assert_eq!(badge.period(), None);
        assert_eq!(badge.step(at(start, 300), watching(false, None, None, 1)), Verdict::Unseen(Cause::Closed));
    }

    #[test]
    fn a_dark_display_ends_the_period_and_a_new_one_needs_its_own_confirmation() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let connected = Some(at(start, 0));
        badge.step(start, watching(true, None, connected, 0));
        let before = period(&badge);
        let answer = Some((at(start, 50), before));
        assert!(badge.step(at(start, 100), watching(true, answer, connected, 0)).streams());
        let dark = Observation { lit: false, ..watching(true, answer, connected, 0) };
        assert_eq!(badge.step(at(start, 200), dark), Verdict::Dark);
        assert_eq!(badge.period(), None);
        assert_eq!(badge.step(at(start, 300), watching(true, answer, connected, 0)), Verdict::Awaiting);
        assert_ne!(period(&badge), before);
        assert_eq!(badge.step(at(start, 2299), watching(true, answer, connected, 0)), Verdict::Awaiting);
        assert_eq!(badge.step(at(start, 2300), watching(true, answer, connected, 0)), Verdict::Unseen(Cause::Late));
        assert_eq!(badge.step(at(start, 2400), dark), Verdict::Dark);
        assert_eq!(badge.step(at(start, 2500), watching(true, answer, connected, 0)), Verdict::Awaiting);
        let fresh = Some((at(start, 2600), period(&badge)));
        assert_eq!(badge.step(at(start, 2700), watching(true, fresh, connected, 0)), Verdict::Confirmed(at(start, 2600)));
    }

    #[test]
    fn every_restart_of_the_stream_is_a_new_period_with_a_strictly_larger_id() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let connected = Some(at(start, 0));
        let mut seen = Vec::new();
        for round in 0..3 {
            badge.step(at(start, round * 10), watching(true, None, connected, 0));
            seen.push(period(&badge));
            badge.step(at(start, round * 10 + 5), watching(false, None, connected, 0));
            assert_eq!(badge.period(), None);
        }
        assert!(seen.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn a_change_of_what_the_display_shows_needs_a_new_confirmation() {
        let changes = [(CLOCK, (Sleep::None, 2)), (CLOCK, (Sleep::Clock, 3)), (DASHBOARD, (Sleep::None, 3)), (DASHBOARD, CLOCK)];
        for (shown, next) in changes {
            let start = Instant::now();
            let mut badge = Badge::default();
            let connected = Some(at(start, 0));
            let on = |view, confirmed| Observation { view, ..watching(true, confirmed, connected, 0) };
            badge.step(start, on(shown, None));
            let before = period(&badge);
            let answer = Some((at(start, 50), before));
            assert_eq!(badge.step(at(start, 100), on(shown, answer)), Verdict::Confirmed(at(start, 50)));
            assert_eq!(badge.step(at(start, 200), on(next, answer)), Verdict::Awaiting, "{shown:?} -> {next:?}");
            assert!(period(&badge) > before);
            assert_eq!(badge.step(at(start, 2199), on(next, answer)), Verdict::Awaiting);
            assert_eq!(badge.step(at(start, 2200), on(next, answer)), Verdict::Unseen(Cause::Late));
        }
    }

    #[test]
    fn a_change_of_what_the_display_shows_gives_a_late_period_a_new_window() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let connected = Some(at(start, 0));
        badge.step(start, watching(true, None, connected, 0));
        assert_eq!(badge.step(at(start, 2000), watching(true, None, connected, 0)), Verdict::Unseen(Cause::Late));
        let clock = |confirmed| Observation { view: CLOCK, ..watching(true, confirmed, connected, 0) };
        assert_eq!(badge.step(at(start, 9000), clock(None)), Verdict::Awaiting);
        let id = period(&badge);
        assert_eq!(badge.step(at(start, 9100), clock(Some((at(start, 9050), id)))), Verdict::Confirmed(at(start, 9050)));
    }

    #[test]
    fn a_screen_that_has_shown_the_badge_gets_one_more_period_after_a_late_one() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let connected = Some(at(start, 0));
        badge.step(start, watching(true, None, connected, 0));
        let first = Some((at(start, 50), period(&badge)));
        assert!(badge.step(at(start, 100), watching(true, first, connected, 0)).streams());
        badge.step(at(start, 200), watching(false, first, connected, 0));
        badge.step(at(start, 300), watching(true, first, connected, 0));
        let second = period(&badge);
        assert_eq!(badge.step(at(start, 2300), watching(true, first, connected, 0)), Verdict::Awaiting);
        assert!(period(&badge) > second);
        assert_eq!(badge.step(at(start, 4299), watching(true, first, connected, 0)), Verdict::Awaiting);
        assert_eq!(badge.step(at(start, 4300), watching(true, first, connected, 0)), Verdict::Unseen(Cause::Late));
    }

    #[test]
    fn a_new_ui_connection_does_not_inherit_the_retry() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let first = Some(at(start, 0));
        badge.step(start, watching(true, None, first, 0));
        let answer = Some((at(start, 50), period(&badge)));
        assert!(badge.step(at(start, 100), watching(true, answer, first, 0)).streams());
        let second = Some(at(start, 400));
        assert_eq!(badge.step(at(start, 400), watching(true, None, second, 0)), Verdict::Awaiting);
        assert_eq!(badge.step(at(start, 2400), watching(true, None, second, 0)), Verdict::Unseen(Cause::Late));
    }

    #[test]
    fn a_change_of_what_the_display_shows_does_not_reopen_the_stream_after_the_ui_closed() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let connected = Some(at(start, 0));
        badge.step(start, watching(true, None, connected, 0));
        assert_eq!(badge.step(at(start, 100), watching(true, None, None, 1)), Verdict::Unseen(Cause::Closed));
        let gone = Observation { view: (Sleep::None, 0), ..watching(true, None, None, 1) };
        assert_eq!(badge.step(at(start, 200), gone), Verdict::Unseen(Cause::Closed));
        assert_eq!(badge.period(), None);
    }

    #[test]
    fn a_confirmation_of_the_old_period_does_not_count_for_the_new_one_after_a_new_connection_or_mode() {
        let start = Instant::now();
        let mut badge = Badge::default();
        let first = Some(at(start, 0));
        badge.step(start, watching(true, None, first, 0));
        let old = Some((at(start, 50), period(&badge)));
        let second = Some(at(start, 400));
        assert_eq!(badge.step(at(start, 400), watching(true, old, second, 0)), Verdict::Awaiting);
        assert_eq!(badge.step(at(start, 410), Observation { active: false, ..watching(true, old, second, 0) }), Verdict::Inactive);
        assert_eq!(badge.step(at(start, 500), watching(true, old, second, 0)), Verdict::Awaiting);
    }
}
