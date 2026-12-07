use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const CLAIM_WAIT: Duration = Duration::from_secs(1);

#[derive(Default)]
struct State {
    voice: u32,
    media_open: bool,
    outputs: u32,
    waiting: u32,
}

#[derive(Default)]
pub struct Speaker {
    state: Mutex<State>,
    released: Condvar,
    untuned: AtomicBool,
}

pub struct Claim {
    speaker: Arc<Speaker>,
    output: bool,
}

impl Speaker {
    pub fn hold(self: &Arc<Self>) -> Claim {
        self.state.lock().unwrap().voice += 1;
        Claim { speaker: self.clone(), output: false }
    }

    pub fn claim(self: &Arc<Self>) -> Claim {
        let mut state = self.state.lock().unwrap();
        state.voice += 1;
        state.waiting += 1;
        let (mut state, waited) = self.released.wait_timeout_while(state, CLAIM_WAIT, |state| state.media_open || state.outputs > 0).unwrap();
        state.waiting -= 1;
        if waited.timed_out() {
            if state.media_open {
                crate::log_notice!("speaker: the media player did not release the speaker in time");
            } else {
                crate::log_notice!("speaker: another voice sound did not release the speaker in time");
            }
        }
        state.outputs += 1;
        Claim { speaker: self.clone(), output: true }
    }

    pub fn claim_unless_busy(self: &Arc<Self>) -> Option<Claim> {
        let mut state = self.state.lock().unwrap();
        state.voice += 1;
        state.waiting += 1;
        let (mut state, waited) = self.released.wait_timeout_while(state, CLAIM_WAIT, |state| state.media_open || state.outputs > 0).unwrap();
        state.waiting -= 1;
        if state.outputs > 0 || state.waiting > 0 {
            state.voice = state.voice.saturating_sub(1);
            return None;
        }
        if waited.timed_out() {
            crate::log_notice!("speaker: the media player did not release the speaker in time");
        }
        state.outputs += 1;
        Some(Claim { speaker: self.clone(), output: true })
    }

    pub fn wanted(&self) -> bool {
        self.state.lock().unwrap().waiting > 0
    }

    pub fn tuned(&self) -> bool {
        !self.untuned.load(Ordering::Relaxed)
    }

    pub fn set_tuned(&self, tuned: bool) {
        self.untuned.store(!tuned, Ordering::Relaxed);
    }

    pub fn voice_active(&self) -> bool {
        self.state.lock().unwrap().voice > 0
    }

    pub fn open_media(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.voice > 0 {
            return false;
        }
        state.media_open = true;
        true
    }

    pub fn close_media(&self) {
        self.state.lock().unwrap().media_open = false;
        self.released.notify_all();
    }
}

impl Claim {
    pub fn speaker(&self) -> Arc<Speaker> {
        self.speaker.clone()
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut state = self.speaker.state.lock().unwrap();
        state.voice = state.voice.saturating_sub(1);
        if self.output {
            state.outputs = state.outputs.saturating_sub(1);
            drop(state);
            self.speaker.released.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    #[test]
    fn tuning_is_on_until_switched_off() {
        let speaker = Speaker::default();
        assert!(speaker.tuned());
        speaker.set_tuned(false);
        assert!(!speaker.tuned());
    }

    #[test]
    fn media_opens_only_without_voice() {
        let speaker = Arc::new(Speaker::default());
        let hold = speaker.hold();
        assert!(speaker.voice_active());
        assert!(!speaker.open_media());
        drop(hold);
        assert!(!speaker.voice_active());
        assert!(speaker.open_media());
    }

    #[test]
    fn a_claim_waits_until_media_closes() {
        let speaker = Arc::new(Speaker::default());
        assert!(speaker.open_media());
        let media = speaker.clone();
        let closer = thread::spawn(move || {
            while !media.voice_active() {
                thread::yield_now();
            }
            thread::sleep(Duration::from_millis(100));
            media.close_media();
        });
        let started = Instant::now();
        let _claim = speaker.claim();
        let waited = started.elapsed();
        closer.join().unwrap();
        assert!(waited >= Duration::from_millis(100) && waited < CLAIM_WAIT, "{waited:?}");
    }

    #[test]
    fn a_claim_gives_up_after_a_second() {
        let speaker = Arc::new(Speaker::default());
        assert!(speaker.open_media());
        let started = Instant::now();
        let _claim = speaker.claim();
        assert!(started.elapsed() >= CLAIM_WAIT);
    }

    #[test]
    fn a_voice_sound_waits_for_the_previous_one() {
        let speaker = Arc::new(Speaker::default());
        let tone = speaker.claim_unless_busy().unwrap();
        let waiter = speaker.clone();
        let claimant = thread::spawn(move || {
            let started = Instant::now();
            let _claim = waiter.claim();
            started.elapsed()
        });
        while !speaker.wanted() {
            thread::yield_now();
        }
        thread::sleep(Duration::from_millis(100));
        drop(tone);
        let waited = claimant.join().unwrap();
        assert!(waited >= Duration::from_millis(100) && waited < CLAIM_WAIT, "{waited:?}");
        assert!(!speaker.wanted());
        assert!(!speaker.voice_active());
    }

    #[test]
    fn the_error_tone_waits_for_another_voice_sound_and_is_skipped_if_it_goes_on() {
        let speaker = Arc::new(Speaker::default());
        let playing = speaker.claim();
        let started = Instant::now();
        assert!(speaker.claim_unless_busy().is_none());
        assert!(started.elapsed() >= CLAIM_WAIT);
        assert!(speaker.voice_active());
        drop(playing);
        assert!(!speaker.voice_active());
        let tone = speaker.claim_unless_busy().unwrap();
        let waiter = speaker.clone();
        let next = thread::spawn(move || {
            let started = Instant::now();
            let _tone = waiter.claim_unless_busy().unwrap();
            started.elapsed()
        });
        while !speaker.wanted() {
            thread::yield_now();
        }
        thread::sleep(Duration::from_millis(100));
        drop(tone);
        let waited = next.join().unwrap();
        assert!(waited >= Duration::from_millis(100) && waited < CLAIM_WAIT, "{waited:?}");
    }

    #[test]
    fn the_error_tone_gives_way_to_a_voice_sound_that_waits_for_the_media_player() {
        let speaker = Arc::new(Speaker::default());
        assert!(speaker.open_media());
        let (release, released) = mpsc::channel::<()>();
        let waiter = speaker.clone();
        let claimant = thread::spawn(move || {
            let _claim = waiter.claim();
            released.recv().unwrap();
        });
        while !speaker.wanted() {
            thread::yield_now();
        }
        let media = speaker.clone();
        let closer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            media.close_media();
        });
        assert!(speaker.claim_unless_busy().is_none());
        release.send(()).unwrap();
        claimant.join().unwrap();
        closer.join().unwrap();
        assert!(!speaker.voice_active());
    }

    #[test]
    fn a_conversation_hold_does_not_delay_a_voice_sound() {
        let speaker = Arc::new(Speaker::default());
        let _hold = speaker.hold();
        let started = Instant::now();
        let _claim = speaker.claim();
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(!speaker.wanted());
    }
}
