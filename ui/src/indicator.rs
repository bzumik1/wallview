use std::time::Duration;

use crate::voice::Badge;

const RETRY_AFTER: u64 = 50;
const LOST_AFTER: u64 = 1_000;
const MAX_IN_FLIGHT: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Contents {
    pub speech: Option<u64>,
    pub badge: Option<Badge>,
}

impl Contents {
    fn is_empty(&self) -> bool {
        self.speech.is_none() && self.badge.is_none()
    }
}

#[derive(Clone, Copy, Debug)]
struct InFlight {
    serial: u64,
    contents: Contents,
    at: u64,
}

#[derive(Default, Debug)]
pub struct Indicator {
    wanted: Contents,
    in_flight: Vec<InFlight>,
    speech_sent: Option<u64>,
    badge_sent: Option<Badge>,
    retry_at: Option<u64>,
}

pub fn speech_message(run: u64) -> String {
    serde_json::json!({"type": "voice_shown", "run": run, "microphone": "speech"}).to_string()
}

pub fn badge_message(badge: Badge) -> String {
    match badge.id {
        Some(id) => serde_json::json!({"type": "voice_shown", "run": null, "microphone": "wake", "badge": id}),
        None => serde_json::json!({"type": "voice_shown", "run": null, "microphone": "wake"}),
    }
    .to_string()
}

impl Indicator {
    pub fn reset(&mut self) {
        *self = Indicator::default();
    }

    pub fn want(&mut self, wanted: Contents) {
        self.wanted = wanted;
        if wanted.badge.is_none() {
            self.badge_sent = None;
        }
    }

    pub fn committed(&mut self, serial: u64, contents: Contents, now: u64) {
        if contents.is_empty() {
            return;
        }
        if self.in_flight.len() >= MAX_IN_FLIGHT {
            self.in_flight.remove(0);
        }
        self.in_flight.push(InFlight { serial, contents, at: now });
    }

    pub fn presented(&mut self, serial: u64) -> Vec<String> {
        let Some(index) = self.in_flight.iter().position(|entry| entry.serial == serial) else {
            return Vec::new();
        };
        let entry = self.in_flight[index];
        self.in_flight.drain(..=index);
        let mut messages = Vec::new();
        if let Some(run) = entry.contents.speech.filter(|run| self.wanted.speech == Some(*run) && self.speech_sent != Some(*run)) {
            self.speech_sent = Some(run);
            messages.push(speech_message(run));
        }
        if let Some(badge) = entry.contents.badge.filter(|badge| self.wanted.badge == Some(*badge) && self.badge_sent != Some(*badge)) {
            self.badge_sent = Some(badge);
            messages.push(badge_message(badge));
        }
        messages
    }

    pub fn discarded(&mut self, serial: u64, now: u64) {
        let Some(index) = self.in_flight.iter().position(|entry| entry.serial == serial) else {
            return;
        };
        let entry = self.in_flight.remove(index);
        self.retry_for(entry.contents, now);
    }

    fn retry_for(&mut self, contents: Contents, now: u64) {
        let speech = contents.speech.is_some() && contents.speech == self.wanted.speech;
        let badge = contents.badge.is_some() && contents.badge == self.wanted.badge;
        if speech || badge {
            self.retry_at.get_or_insert(now + RETRY_AFTER);
        }
    }

    fn unconfirmed(&self) -> bool {
        self.wanted.speech.is_some_and(|run| self.speech_sent != Some(run))
            || self.wanted.badge.is_some_and(|badge| self.badge_sent != Some(badge))
    }

    pub fn retry(&mut self, now: u64) -> bool {
        let lost: Vec<InFlight> = self.in_flight.iter().filter(|entry| now.saturating_sub(entry.at) >= LOST_AFTER).copied().collect();
        self.in_flight.retain(|entry| now.saturating_sub(entry.at) < LOST_AFTER);
        for entry in lost {
            self.retry_for(entry.contents, now);
        }
        match self.retry_at {
            Some(at) if at <= now => {
                self.retry_at = None;
                self.unconfirmed()
            }
            _ => false,
        }
    }

    pub fn next_change(&self, now: u64) -> Option<Duration> {
        let lost = self.in_flight.iter().map(|entry| entry.at + LOST_AFTER);
        let due = self.retry_at.into_iter().chain(lost).min()?;
        Some(Duration::from_millis(due.saturating_sub(now)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BADGE: Badge = Badge { id: None };

    fn speech(run: u64) -> Contents {
        Contents { speech: Some(run), badge: None }
    }

    fn wake(id: Option<u64>) -> Contents {
        Contents { speech: None, badge: Some(Badge { id }) }
    }

    #[test]
    fn a_run_is_confirmed_once_its_frame_is_presented() {
        let mut indicator = Indicator::default();
        indicator.want(speech(7));
        indicator.committed(1, speech(7), 100);
        assert_eq!(indicator.presented(1), vec![r#"{"microphone":"speech","run":7,"type":"voice_shown"}"#]);
        indicator.committed(2, speech(7), 200);
        assert!(indicator.presented(2).is_empty());
    }

    #[test]
    fn nothing_is_confirmed_before_the_feedback() {
        let mut indicator = Indicator::default();
        indicator.want(speech(7));
        indicator.committed(1, speech(7), 100);
        assert!(indicator.presented(9).is_empty());
        assert_eq!(indicator.presented(1).len(), 1);
    }

    #[test]
    fn a_discarded_frame_confirms_nothing_and_asks_for_another() {
        let mut indicator = Indicator::default();
        indicator.want(speech(7));
        indicator.committed(1, speech(7), 100);
        indicator.discarded(1, 110);
        assert!(indicator.presented(1).is_empty());
        assert!(!indicator.retry(159));
        assert!(indicator.retry(160));
        assert!(!indicator.retry(161));
        indicator.committed(2, speech(7), 170);
        assert_eq!(indicator.presented(2).len(), 1);
    }

    #[test]
    fn a_discarded_frame_of_an_ended_run_asks_for_nothing() {
        let mut indicator = Indicator::default();
        indicator.want(speech(7));
        indicator.committed(1, speech(7), 100);
        indicator.want(Contents::default());
        indicator.discarded(1, 110);
        assert!(!indicator.retry(1_000));
    }

    #[test]
    fn a_frame_of_a_run_that_is_no_longer_wanted_confirms_nothing() {
        let mut indicator = Indicator::default();
        indicator.want(speech(7));
        indicator.committed(1, speech(7), 100);
        indicator.want(speech(8));
        assert!(indicator.presented(1).is_empty());
        indicator.committed(2, speech(8), 120);
        assert_eq!(indicator.presented(2), vec![r#"{"microphone":"speech","run":8,"type":"voice_shown"}"#]);
    }

    #[test]
    fn frames_without_the_indicator_are_not_tracked() {
        let mut indicator = Indicator::default();
        indicator.want(speech(7));
        indicator.committed(1, Contents::default(), 100);
        assert!(indicator.presented(1).is_empty());
        indicator.discarded(1, 100);
        assert!(!indicator.retry(1_000));
        assert_eq!(indicator.next_change(100), None);
    }

    #[test]
    fn a_later_presented_frame_covers_the_earlier_ones() {
        let mut indicator = Indicator::default();
        indicator.want(speech(7));
        indicator.committed(1, speech(7), 100);
        indicator.committed(2, speech(7), 110);
        assert_eq!(indicator.presented(2).len(), 1);
        assert!(indicator.presented(1).is_empty());
    }

    #[test]
    fn the_badge_is_confirmed_once_per_wake_period() {
        let mut indicator = Indicator::default();
        indicator.want(wake(None));
        indicator.committed(1, wake(None), 100);
        assert_eq!(indicator.presented(1), vec![r#"{"microphone":"wake","run":null,"type":"voice_shown"}"#]);
        indicator.committed(2, wake(None), 200);
        assert!(indicator.presented(2).is_empty());
        indicator.want(Contents::default());
        indicator.want(wake(None));
        indicator.committed(3, wake(None), 300);
        assert_eq!(indicator.presented(3).len(), 1);
    }

    #[test]
    fn a_new_badge_id_is_confirmed_again_and_echoed() {
        let mut indicator = Indicator::default();
        indicator.want(wake(Some(4)));
        indicator.committed(1, wake(Some(4)), 100);
        assert_eq!(indicator.presented(1), vec![r#"{"badge":4,"microphone":"wake","run":null,"type":"voice_shown"}"#]);
        indicator.want(wake(Some(5)));
        indicator.committed(2, wake(Some(5)), 200);
        assert_eq!(indicator.presented(2), vec![r#"{"badge":5,"microphone":"wake","run":null,"type":"voice_shown"}"#]);
        indicator.committed(3, wake(Some(5)), 300);
        assert!(indicator.presented(3).is_empty());
    }

    #[test]
    fn a_badge_that_was_not_wanted_when_presented_is_not_confirmed() {
        let mut indicator = Indicator::default();
        indicator.want(wake(Some(4)));
        indicator.committed(1, wake(Some(4)), 100);
        indicator.want(Contents::default());
        assert!(indicator.presented(1).is_empty());
    }

    #[test]
    fn a_frame_with_both_confirms_both() {
        let mut indicator = Indicator::default();
        let both = Contents { speech: Some(3), badge: Some(BADGE) };
        indicator.want(both);
        indicator.committed(1, both, 100);
        assert_eq!(indicator.presented(1).len(), 2);
    }

    #[test]
    fn a_frame_without_feedback_is_given_up_after_a_second() {
        let mut indicator = Indicator::default();
        indicator.want(speech(7));
        indicator.committed(1, speech(7), 100);
        assert_eq!(indicator.next_change(100), Some(Duration::from_millis(1_000)));
        assert!(!indicator.retry(1_099));
        assert!(!indicator.retry(1_100));
        assert!(indicator.retry(1_150));
        assert!(indicator.presented(1).is_empty());
    }

    #[test]
    fn a_reset_forgets_what_was_sent() {
        let mut indicator = Indicator::default();
        indicator.want(speech(7));
        indicator.committed(1, speech(7), 100);
        assert_eq!(indicator.presented(1).len(), 1);
        indicator.reset();
        indicator.want(speech(7));
        indicator.committed(2, speech(7), 200);
        assert_eq!(indicator.presented(2).len(), 1);
    }
}
