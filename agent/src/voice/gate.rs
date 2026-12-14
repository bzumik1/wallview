use std::time::{Duration, Instant};

pub const FALLBACK: Duration = Duration::from_millis(500);
pub const MARGIN: Duration = Duration::from_millis(32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Waiting,
    Confirmed,
    Sign,
    Dropped,
}

pub fn decide(follow_up: bool, confirmed: bool, waited: Duration, ui_left: bool) -> Decision {
    if confirmed {
        Decision::Confirmed
    } else if !ui_left && waited < FALLBACK {
        Decision::Waiting
    } else if follow_up {
        Decision::Dropped
    } else {
        Decision::Sign
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Treatment {
    pub send: bool,
    pub zeroed: bool,
    pub analysed: bool,
    pub reported: bool,
}

pub fn treat(pass: bool, button_only: bool, silenced: bool, held: bool) -> Treatment {
    Treatment { send: pass || !button_only, zeroed: !pass || silenced, analysed: pass && !silenced && !held, reported: pass }
}

#[derive(Clone, Copy, Debug)]
pub struct Observation {
    pub run: u64,
    pub follow_up: bool,
    pub confirmed: Option<Instant>,
    pub left: u64,
    pub display_awake: bool,
    pub streaming: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub sign: bool,
    pub sign_started: bool,
    pub sign_stopped: bool,
    pub drop_follow_up: bool,
    pub give_up: bool,
}

#[derive(Debug)]
struct Current {
    run: u64,
    since: Instant,
    left: u64,
    dropped: bool,
    confirmed: Option<Instant>,
    dark_since: Option<Instant>,
    lit_from: Option<Instant>,
    sign_wanted: Option<Instant>,
    gave_up: bool,
}

#[derive(Debug, Default)]
pub struct Gate {
    current: Option<Current>,
    signing: bool,
    written: Option<Instant>,
}

impl Gate {
    pub fn confirmed(&self) -> bool {
        self.current.as_ref().is_some_and(|current| current.confirmed.is_some())
    }

    pub fn signing(&self) -> bool {
        self.signing
    }

    pub fn sign_written(&mut self, at: Instant) {
        self.written = Some(at);
    }

    pub fn sign_failed(&mut self) {
        self.signing = false;
    }

    pub fn admits(&self, captured: Instant, sign_active: bool) -> bool {
        let Some(current) = &self.current else {
            return false;
        };
        let shown = |at: Instant| captured >= current.lit_from.map_or(at, |lit| lit.max(at)) + MARGIN;
        match current.confirmed.filter(|_| current.dark_since.is_none()) {
            Some(confirmed) => shown(confirmed) || self.written.is_some_and(shown),
            None => self.signing && sign_active && self.written.is_some_and(|at| captured >= at + MARGIN),
        }
    }

    pub fn step(&mut self, now: Instant, observation: Option<Observation>) -> Step {
        let applied = self.signing;
        let Some(observation) = observation else {
            self.current = None;
            self.signing = false;
            self.written = None;
            return Step { sign_stopped: applied, ..Step::default() };
        };
        if self.current.as_ref().is_none_or(|current| current.run != observation.run) {
            self.current = Some(Current { run: observation.run, since: now, left: observation.left, dropped: false, confirmed: None, dark_since: None, lit_from: None, sign_wanted: None, gave_up: false });
            self.signing = false;
            self.written = None;
        }
        let signed_this_run = self.signing;
        let written = self.written.is_some();
        let Some(current) = self.current.as_mut() else {
            return Step::default();
        };
        if !observation.display_awake {
            current.dark_since.get_or_insert(now);
        } else if current.dark_since.take().is_some() {
            current.lit_from = Some(now);
        }
        let counted = observation.confirmed.filter(|&at| match current.dark_since {
            None => true,
            Some(dark) => current.confirmed == Some(at) && now.saturating_duration_since(dark) < FALLBACK,
        });
        let decision = decide(observation.follow_up, counted.is_some(), now.saturating_duration_since(current.since), observation.left > current.left);
        current.confirmed = counted;
        let sign = decision == Decision::Sign && (signed_this_run || observation.display_awake);
        let drop_follow_up = decision == Decision::Dropped && !std::mem::replace(&mut current.dropped, true);
        let wanted = if decision == Decision::Sign && observation.streaming {
            *current.sign_wanted.get_or_insert(now)
        } else {
            current.sign_wanted = None;
            now
        };
        let give_up = decision == Decision::Sign && !(written && signed_this_run) && now.saturating_duration_since(wanted) >= FALLBACK && !std::mem::replace(&mut current.gave_up, true);
        self.signing = sign;
        Step { sign, sign_started: sign && !applied, sign_stopped: !sign && applied, drop_follow_up, give_up }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watching(run: u64, follow_up: bool, confirmed: Option<Instant>) -> Option<Observation> {
        Some(Observation { run, follow_up, confirmed, left: 0, display_awake: true, streaming: true })
    }

    fn after(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    fn signed(gate: &mut Gate, start: Instant, run: u64) {
        gate.step(start, watching(run, false, None));
        let step = gate.step(after(start, 500), watching(run, false, None));
        assert!(step.sign_started);
        gate.sign_written(after(start, 501));
    }

    #[test]
    fn nothing_is_admitted_until_the_run_is_confirmed() {
        let start = Instant::now();
        let mut gate = Gate::default();
        for millis in [0, 32, 200, 499] {
            assert_eq!(gate.step(after(start, millis), watching(5, false, None)), Step::default(), "{millis} ms");
            assert!(!gate.admits(after(start, millis), true));
        }
        assert!(!gate.confirmed());
        let step = gate.step(after(start, 520), watching(5, false, Some(after(start, 120))));
        assert_eq!(step, Step::default());
        assert!(gate.confirmed());
        assert!(gate.admits(after(start, 152), false));
        assert!(!gate.admits(after(start, 151), false));
    }

    #[test]
    fn a_backlog_captured_before_the_confirmation_is_not_admitted_after_it() {
        let start = Instant::now();
        let mut gate = Gate::default();
        gate.step(start, watching(5, false, None));
        let backlog: Vec<Instant> = (0..4).map(|block| after(start, 100 + block * 32)).collect();
        gate.step(after(start, 400), watching(5, false, Some(after(start, 230))));
        let admitted: Vec<bool> = backlog.iter().map(|captured| gate.admits(*captured, false)).collect();
        assert_eq!(admitted, [false, false, false, false]);
        assert!(!gate.admits(after(start, 261), false));
        assert!(gate.admits(after(start, 262), false));
    }

    #[test]
    fn a_backlog_captured_before_the_sign_was_written_is_not_admitted_after_it() {
        let start = Instant::now();
        let mut gate = Gate::default();
        signed(&mut gate, start, 5);
        assert!(!gate.admits(after(start, 400), true));
        assert!(!gate.admits(after(start, 532), true));
        assert!(gate.admits(after(start, 533), true));
        assert!(gate.admits(after(start, 560), true));
    }

    #[test]
    fn the_sign_admits_only_while_it_is_really_active() {
        let start = Instant::now();
        let mut gate = Gate::default();
        signed(&mut gate, start, 5);
        assert!(gate.admits(after(start, 600), true));
        assert!(!gate.admits(after(start, 600), false));
    }

    #[test]
    fn blocks_of_the_sign_stay_admitted_after_a_late_confirmation() {
        let start = Instant::now();
        let mut gate = Gate::default();
        signed(&mut gate, start, 5);
        let late = gate.step(after(start, 800), watching(5, false, Some(after(start, 790))));
        assert_eq!(late, Step { sign_stopped: true, ..Step::default() });
        assert!(gate.admits(after(start, 600), false));
        assert!(gate.admits(after(start, 795), false));
    }

    #[test]
    fn a_confirmation_for_an_earlier_run_never_counts() {
        let start = Instant::now();
        let mut gate = Gate::default();
        gate.step(start, watching(5, false, Some(start)));
        gate.step(after(start, 40), watching(6, false, None));
        assert!(!gate.confirmed());
        assert!(!gate.admits(after(start, 50), true));
        gate.step(after(start, 80), watching(6, false, Some(after(start, 70))));
        assert!(gate.admits(after(start, 102), false));
    }

    #[test]
    fn a_run_a_person_started_gets_the_sign_after_500_ms() {
        let start = Instant::now();
        let mut gate = Gate::default();
        gate.step(start, watching(5, false, None));
        let first = gate.step(after(start, 500), watching(5, false, None));
        assert_eq!(first, Step { sign: true, sign_started: true, ..Step::default() });
        gate.sign_written(after(start, 501));
        let second = gate.step(after(start, 532), watching(5, false, None));
        assert_eq!(second, Step { sign: true, ..Step::default() });
        assert!(gate.signing());
    }

    #[test]
    fn a_sign_that_cannot_be_written_is_retried_and_after_another_500_ms_the_run_gives_up_once() {
        let start = Instant::now();
        let mut gate = Gate::default();
        gate.step(start, watching(5, false, None));
        for millis in [500, 550, 700, 999] {
            let step = gate.step(after(start, millis), watching(5, false, None));
            assert!(step.sign_started && !step.give_up, "{millis} ms");
            gate.sign_failed();
            assert!(!gate.admits(after(start, millis + 1), true));
        }
        let step = gate.step(after(start, 1000), watching(5, false, None));
        assert!(step.give_up);
        gate.sign_failed();
        assert!(!gate.step(after(start, 1050), watching(5, false, None)).give_up);
    }

    #[test]
    fn a_sign_that_restarts_after_a_late_confirmation_and_a_closed_connection_keeps_the_run_alive() {
        let start = Instant::now();
        let mut gate = Gate::default();
        signed(&mut gate, start, 5);
        gate.step(after(start, 800), watching(5, false, Some(after(start, 790))));
        let closed = Some(Observation { left: 1, ..watching(5, false, None).unwrap() });
        for millis in [1500, 1532, 1900] {
            let step = gate.step(after(start, millis), closed);
            assert!(!step.give_up, "{millis} ms");
            if step.sign_started {
                gate.sign_written(after(start, millis + 1));
            }
        }
        assert!(gate.signing());
        assert!(!gate.step(after(start, 2500), closed).give_up);
    }

    #[test]
    fn the_run_gives_up_only_once_the_pipeline_is_streaming() {
        let start = Instant::now();
        let mut gate = Gate::default();
        let starting = Some(Observation { display_awake: false, streaming: false, ..watching(5, false, None).unwrap() });
        gate.step(start, starting);
        assert_eq!(gate.step(after(start, 2000), starting), Step::default());
        let streaming = Some(Observation { display_awake: false, ..watching(5, false, None).unwrap() });
        assert_eq!(gate.step(after(start, 2100), streaming), Step::default());
        assert_eq!(gate.step(after(start, 2599), streaming), Step::default());
        assert_eq!(gate.step(after(start, 2600), streaming), Step { give_up: true, ..Step::default() });
    }

    #[test]
    fn a_dark_display_gives_the_run_up_after_500_ms_more() {
        let start = Instant::now();
        let mut gate = Gate::default();
        let dark = Some(Observation { display_awake: false, ..watching(5, false, None).unwrap() });
        gate.step(start, dark);
        assert_eq!(gate.step(after(start, 600), dark), Step::default());
        assert_eq!(gate.step(after(start, 999), dark), Step::default());
        assert_eq!(gate.step(after(start, 1100), dark), Step { give_up: true, ..Step::default() });
    }

    fn dark(observation: Option<Observation>) -> Option<Observation> {
        observation.map(|observation| Observation { display_awake: false, ..observation })
    }

    #[test]
    fn a_confirmation_on_a_dark_display_does_not_count_and_the_run_gives_up() {
        let start = Instant::now();
        let mut gate = Gate::default();
        let shown = dark(watching(5, false, Some(start)));
        for millis in [0, 200, 500, 999] {
            assert_eq!(gate.step(after(start, millis), shown), Step::default(), "{millis} ms");
            assert!(!gate.confirmed());
            assert!(!gate.admits(after(start, millis + 40), true));
        }
        assert_eq!(gate.step(after(start, 1000), shown), Step { give_up: true, ..Step::default() });
    }

    #[test]
    fn a_confirmation_from_the_dark_counts_from_when_the_display_is_seen_awake() {
        let start = Instant::now();
        let mut gate = Gate::default();
        let shown = watching(5, false, Some(after(start, 50)));
        gate.step(after(start, 100), dark(shown));
        gate.step(after(start, 300), shown);
        assert!(gate.confirmed());
        assert!(!gate.admits(after(start, 250), false));
        assert!(!gate.admits(after(start, 331), false));
        assert!(gate.admits(after(start, 332), false));
    }

    #[test]
    fn a_follow_up_confirmed_on_a_dark_display_is_dropped() {
        let start = Instant::now();
        let mut gate = Gate::default();
        let shown = dark(watching(9, true, Some(start)));
        assert_eq!(gate.step(start, shown), Step::default());
        assert!(!gate.confirmed());
        assert_eq!(gate.step(after(start, 500), shown), Step { drop_follow_up: true, ..Step::default() });
    }

    #[test]
    fn a_blink_keeps_the_confirmation_but_nothing_from_the_dark_is_admitted() {
        let start = Instant::now();
        let mut gate = Gate::default();
        let shown = watching(9, true, Some(start));
        gate.step(start, shown);
        for blink in [600, 1400, 2200] {
            assert_eq!(gate.step(after(start, blink), dark(shown)), Step::default(), "{blink} ms");
            assert_eq!(gate.step(after(start, blink + 399), dark(shown)), Step::default(), "{blink} ms");
            assert!(gate.confirmed());
            assert!(!gate.admits(after(start, blink + 399), false));
            assert_eq!(gate.step(after(start, blink + 400), shown), Step::default(), "{blink} ms");
            assert!(!gate.admits(after(start, blink + 431), false));
            assert!(gate.admits(after(start, blink + 432), false));
        }
    }

    #[test]
    fn a_confirmed_run_whose_display_stays_dark_gives_up() {
        let start = Instant::now();
        let mut gate = Gate::default();
        let shown = watching(5, false, Some(start));
        gate.step(start, shown);
        assert_eq!(gate.step(after(start, 600), dark(shown)), Step::default());
        assert!(gate.confirmed());
        assert_eq!(gate.step(after(start, 1100), dark(shown)), Step::default());
        assert!(!gate.confirmed());
        assert!(!gate.admits(after(start, 1140), true));
        assert_eq!(gate.step(after(start, 1600), dark(shown)), Step { give_up: true, ..Step::default() });
    }

    #[test]
    fn a_confirmation_lost_to_the_dark_counts_again_from_when_the_display_is_back() {
        let start = Instant::now();
        let mut gate = Gate::default();
        let shown = watching(5, false, Some(start));
        gate.step(start, shown);
        gate.step(after(start, 100), dark(shown));
        gate.step(after(start, 600), dark(shown));
        assert!(!gate.confirmed());
        gate.step(after(start, 700), shown);
        assert!(gate.confirmed());
        assert!(!gate.admits(after(start, 731), false));
        assert!(gate.admits(after(start, 732), false));
    }

    #[test]
    fn a_new_instant_during_a_blink_does_not_count_until_the_display_is_back() {
        let start = Instant::now();
        let mut gate = Gate::default();
        gate.step(start, watching(5, false, Some(start)));
        let newer = watching(5, false, Some(after(start, 190)));
        gate.step(after(start, 200), dark(newer));
        assert!(!gate.confirmed());
        gate.step(after(start, 300), newer);
        assert!(gate.confirmed());
        assert!(!gate.admits(after(start, 331), false));
        assert!(gate.admits(after(start, 332), false));
    }

    #[test]
    fn a_new_confirmation_replaces_the_earlier_instant() {
        let start = Instant::now();
        let mut gate = Gate::default();
        gate.step(start, watching(5, false, Some(start)));
        gate.step(after(start, 300), watching(5, false, Some(after(start, 280))));
        assert!(!gate.admits(after(start, 311), false));
        assert!(gate.admits(after(start, 312), false));
    }

    #[test]
    fn a_sign_in_use_keeps_going_when_the_display_goes_dark() {
        let start = Instant::now();
        let mut gate = Gate::default();
        signed(&mut gate, start, 5);
        let dark = Some(Observation { display_awake: false, ..watching(5, false, None).unwrap() });
        assert_eq!(gate.step(after(start, 700), dark), Step { sign: true, ..Step::default() });
        assert_eq!(gate.step(after(start, 1600), dark), Step { sign: true, ..Step::default() });
    }

    #[test]
    fn a_follow_up_without_its_confirmation_is_dropped_once_and_never_signs() {
        let start = Instant::now();
        let mut gate = Gate::default();
        assert_eq!(gate.step(start, watching(9, true, None)), Step::default());
        let dropped = gate.step(after(start, 500), watching(9, true, None));
        assert_eq!(dropped, Step { drop_follow_up: true, ..Step::default() });
        assert_eq!(gate.step(after(start, 532), watching(9, true, None)), Step::default());
        assert!(!gate.signing());
    }

    #[test]
    fn a_follow_up_with_its_confirmation_is_admitted() {
        let start = Instant::now();
        let mut gate = Gate::default();
        gate.step(start, watching(9, true, None));
        assert_eq!(gate.step(after(start, 300), watching(9, true, Some(after(start, 290)))), Step::default());
        assert!(gate.confirmed());
        assert!(gate.admits(after(start, 322), false));
    }

    #[test]
    fn the_close_of_the_ui_connection_starts_the_sign_at_once_even_after_a_confirmation() {
        let start = Instant::now();
        let mut gate = Gate::default();
        gate.step(start, watching(5, false, Some(start)));
        let closed = Some(Observation { left: 1, ..watching(5, false, None).unwrap() });
        let first = gate.step(after(start, 100), closed);
        assert_eq!(first, Step { sign: true, sign_started: true, ..Step::default() });
    }

    #[test]
    fn a_connection_that_closed_before_the_run_does_not_count_for_it() {
        let start = Instant::now();
        let mut gate = Gate::default();
        let earlier = Some(Observation { left: 3, ..watching(5, false, None).unwrap() });
        assert_eq!(gate.step(start, earlier), Step::default());
        assert_eq!(gate.step(after(start, 100), earlier), Step::default());
    }

    #[test]
    fn the_close_of_the_connection_ends_a_confirmed_follow_up() {
        let start = Instant::now();
        let mut gate = Gate::default();
        gate.step(start, watching(9, true, Some(start)));
        let closed = Some(Observation { left: 1, ..watching(9, true, None).unwrap() });
        assert_eq!(gate.step(after(start, 100), closed), Step { drop_follow_up: true, ..Step::default() });
    }

    #[test]
    fn the_end_of_the_speech_stage_ends_the_sign() {
        let start = Instant::now();
        let mut gate = Gate::default();
        signed(&mut gate, start, 6);
        assert!(gate.signing());
        let over = gate.step(after(start, 1500), None);
        assert_eq!(over, Step { sign_stopped: true, ..Step::default() });
        assert!(!gate.signing() && !gate.confirmed());
        assert!(!gate.admits(after(start, 1600), true));
    }

    #[test]
    fn a_new_run_starts_its_own_wait() {
        let start = Instant::now();
        let mut gate = Gate::default();
        signed(&mut gate, start, 5);
        let next = gate.step(after(start, 520), watching(6, false, None));
        assert_eq!(next, Step { sign_stopped: true, ..Step::default() });
        assert!(!gate.admits(after(start, 530), true));
        assert_eq!(gate.step(after(start, 1000), watching(6, false, None)), Step::default());
        assert!(gate.step(after(start, 1020), watching(6, false, None)).sign_started);
    }

    #[test]
    fn a_block_before_the_confirmation_is_dropped_in_button_only_and_zeroed_in_the_wake_word_modes() {
        let dropped = treat(false, true, false, false);
        assert_eq!(dropped, Treatment { send: false, zeroed: true, analysed: false, reported: false });
        let zeroed = treat(false, false, false, false);
        assert_eq!(zeroed, Treatment { send: true, zeroed: true, analysed: false, reported: false });
        for button_only in [true, false] {
            for silenced in [true, false] {
                for held in [true, false] {
                    let treatment = treat(false, button_only, silenced, held);
                    assert!(!treatment.analysed && !treatment.reported && treatment.zeroed);
                }
            }
        }
    }

    #[test]
    fn a_block_after_the_confirmation_is_kept_unless_a_cue_or_the_hold_off_silences_it() {
        assert_eq!(treat(true, true, false, false), Treatment { send: true, zeroed: false, analysed: true, reported: true });
        assert_eq!(treat(true, false, false, false), Treatment { send: true, zeroed: false, analysed: true, reported: true });
        assert_eq!(treat(true, false, true, false), Treatment { send: true, zeroed: true, analysed: false, reported: true });
        assert_eq!(treat(true, false, false, true), Treatment { send: true, zeroed: false, analysed: false, reported: true });
    }

    #[test]
    fn decide_waits_500_ms_unless_the_connection_closed() {
        assert_eq!(decide(false, false, Duration::from_millis(499), false), Decision::Waiting);
        assert_eq!(decide(false, false, FALLBACK, false), Decision::Sign);
        assert_eq!(decide(true, false, FALLBACK, false), Decision::Dropped);
        assert_eq!(decide(false, false, Duration::ZERO, true), Decision::Sign);
        assert_eq!(decide(true, true, FALLBACK * 4, true), Decision::Confirmed);
    }
}
