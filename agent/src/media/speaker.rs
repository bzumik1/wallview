use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const CLAIM_WAIT: Duration = Duration::from_secs(1);

#[derive(Default)]
struct State {
    voice: u32,
    media_open: bool,
}

#[derive(Default)]
pub struct Speaker {
    state: Mutex<State>,
    released: Condvar,
    untuned: AtomicBool,
}

pub struct Claim {
    speaker: Arc<Speaker>,
}

impl Speaker {
    pub fn hold(self: &Arc<Self>) -> Claim {
        self.state.lock().unwrap().voice += 1;
        Claim { speaker: self.clone() }
    }

    pub fn claim(self: &Arc<Self>) -> Claim {
        let claim = self.hold();
        let state = self.state.lock().unwrap();
        let (state, waited) = self.released.wait_timeout_while(state, CLAIM_WAIT, |state| state.media_open).unwrap();
        drop(state);
        if waited.timed_out() {
            crate::log_notice!("speaker: the media player did not release the speaker in time");
        }
        claim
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
