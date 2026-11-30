use std::time::{Duration, Instant};

use super::Mode;

pub const FLAG_USE_WAKE_WORD: u32 = 1 << 1;
const START_TIMEOUT: Duration = Duration::from_secs(5);
const SPEECH_LIMIT: Duration = Duration::from_secs(30);
const RESULT_TIMEOUT: Duration = Duration::from_secs(60);
const NEXT_RUN: Duration = Duration::from_millis(200);
const LONGEST_BACKOFF: Duration = Duration::from_secs(60);
const NO_WAKE_WORD: &str = "no_wake_word";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Error { code: String },
    RunEnd,
    WakeWordEnd,
    SpeechEnd,
    IntentEnd { conversation_id: String, continue_conversation: bool },
    TtsStreamStart,
    TtsStreamEnd,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Start { flags: u32, conversation_id: String },
    Stop,
    EndAudio,
    StartPlayback,
    EndPlayback,
    WakeDisplay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    WakeWord,
    Speech,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Starting { stage: Stage, since: Instant },
    Streaming { stage: Stage, since: Instant },
    Waiting { since: Instant },
}

pub struct Pipeline {
    phase: Phase,
    playing: bool,
    run_failed: bool,
    failures: u32,
    next_start: Instant,
    conversation_id: String,
    continue_conversation: bool,
}

impl Pipeline {
    pub fn new(now: Instant) -> Self {
        Pipeline {
            phase: Phase::Idle,
            playing: false,
            run_failed: false,
            failures: 0,
            next_start: now,
            conversation_id: String::new(),
            continue_conversation: false,
        }
    }

    pub fn streaming(&self) -> bool {
        matches!(self.phase, Phase::Streaming { .. })
    }

    pub fn wants_microphone(&self) -> bool {
        matches!(self.phase, Phase::Starting { .. } | Phase::Streaming { .. })
    }

    #[cfg(test)]
    fn busy(&self) -> bool {
        self.phase != Phase::Idle || self.playing
    }

    pub fn tick(&mut self, now: Instant, mode: Mode) -> Vec<Action> {
        match self.phase {
            Phase::Idle if self.playing => Vec::new(),
            Phase::Idle if self.continue_conversation && mode != Mode::Off => {
                self.continue_conversation = false;
                self.start(now, Stage::Speech)
            }
            Phase::Idle if mode == Mode::WakeWord && now >= self.next_start => self.start(now, Stage::WakeWord),
            Phase::Idle => Vec::new(),
            Phase::Starting { since, .. } if now.duration_since(since) >= START_TIMEOUT => self.abort(now),
            Phase::Streaming { stage: Stage::WakeWord, .. } if mode != Mode::WakeWord => {
                self.phase = Phase::Idle;
                vec![Action::Stop]
            }
            Phase::Streaming { stage: Stage::Speech, since } if now.duration_since(since) >= SPEECH_LIMIT => {
                self.phase = Phase::Waiting { since: now };
                vec![Action::EndAudio]
            }
            Phase::Waiting { since } if now.duration_since(since) >= RESULT_TIMEOUT => self.abort(now),
            _ => Vec::new(),
        }
    }

    pub fn listen(&mut self, now: Instant) -> Vec<Action> {
        match self.phase {
            Phase::Idle if !self.playing => {
                self.conversation_id.clear();
                self.start(now, Stage::Speech)
            }
            Phase::Streaming { stage: Stage::WakeWord, .. } => {
                self.phase = Phase::Idle;
                self.conversation_id.clear();
                let mut actions = vec![Action::Stop];
                actions.extend(self.start(now, Stage::Speech));
                actions
            }
            _ => Vec::new(),
        }
    }

    pub fn response(&mut self, now: Instant, error: bool) -> Vec<Action> {
        let Phase::Starting { stage, .. } = self.phase else {
            return Vec::new();
        };
        if error {
            self.fail(now);
            return Vec::new();
        }
        self.phase = Phase::Streaming { stage, since: now };
        if stage == Stage::Speech {
            vec![Action::WakeDisplay]
        } else {
            Vec::new()
        }
    }

    pub fn event(&mut self, now: Instant, event: Event) -> Vec<Action> {
        match event {
            Event::Error { code } => {
                let waiting_for_wake_word = matches!(
                    self.phase,
                    Phase::Starting { stage: Stage::WakeWord, .. } | Phase::Streaming { stage: Stage::WakeWord, .. }
                );
                if waiting_for_wake_word && code != NO_WAKE_WORD {
                    self.run_failed = true;
                }
                self.continue_conversation = false;
                self.stop_streaming(now)
            }
            Event::WakeWordEnd => {
                self.failures = 0;
                if let Phase::Streaming { stage: Stage::WakeWord, .. } = self.phase {
                    self.phase = Phase::Streaming { stage: Stage::Speech, since: now };
                }
                vec![Action::WakeDisplay]
            }
            Event::SpeechEnd => self.stop_streaming(now),
            Event::IntentEnd { conversation_id, continue_conversation } => {
                self.conversation_id = conversation_id;
                self.continue_conversation = continue_conversation;
                Vec::new()
            }
            Event::TtsStreamStart => {
                self.playing = true;
                vec![Action::StartPlayback]
            }
            Event::TtsStreamEnd => vec![Action::EndPlayback],
            Event::RunEnd => {
                let actions = self.stop_streaming(now);
                if self.phase != Phase::Idle {
                    if self.run_failed {
                        self.fail(now);
                    } else {
                        self.phase = Phase::Idle;
                        self.next_start = now + NEXT_RUN;
                    }
                }
                self.run_failed = false;
                actions
            }
            Event::Other => Vec::new(),
        }
    }

    pub fn playback_finished(&mut self, now: Instant) {
        self.playing = false;
        if self.phase == Phase::Idle {
            self.next_start = self.next_start.max(now + NEXT_RUN);
        }
    }

    pub fn backoff(&self) -> Duration {
        if self.failures == 0 {
            NEXT_RUN
        } else {
            Duration::from_secs(1u64 << self.failures.min(6)).min(LONGEST_BACKOFF)
        }
    }

    fn start(&mut self, now: Instant, stage: Stage) -> Vec<Action> {
        self.phase = Phase::Starting { stage, since: now };
        self.run_failed = false;
        let flags = if stage == Stage::WakeWord { FLAG_USE_WAKE_WORD } else { 0 };
        let conversation_id = if stage == Stage::Speech { self.conversation_id.clone() } else { String::new() };
        vec![Action::Start { flags, conversation_id }]
    }

    fn stop_streaming(&mut self, now: Instant) -> Vec<Action> {
        match self.phase {
            Phase::Streaming { .. } | Phase::Starting { .. } => {
                self.phase = Phase::Waiting { since: now };
                vec![Action::EndAudio]
            }
            _ => Vec::new(),
        }
    }

    fn abort(&mut self, now: Instant) -> Vec<Action> {
        self.continue_conversation = false;
        self.fail(now);
        vec![Action::Stop]
    }

    fn fail(&mut self, now: Instant) {
        self.phase = Phase::Idle;
        self.failures = self.failures.saturating_add(1);
        self.next_start = now + self.backoff();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wake_word_start() -> Action {
        Action::Start { flags: FLAG_USE_WAKE_WORD, conversation_id: String::new() }
    }

    #[test]
    fn a_wake_word_run_streams_until_speech_ends_and_restarts_after_the_answer() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
        assert!(!pipeline.streaming());
        assert!(pipeline.response(now, false).is_empty());
        assert!(pipeline.streaming());
        assert_eq!(pipeline.event(now, Event::WakeWordEnd), vec![Action::WakeDisplay]);
        assert_eq!(pipeline.event(now, Event::SpeechEnd), vec![Action::EndAudio]);
        assert!(!pipeline.streaming());
        assert_eq!(pipeline.event(now, Event::TtsStreamStart), vec![Action::StartPlayback]);
        assert!(pipeline.event(now, Event::RunEnd).is_empty());
        assert_eq!(pipeline.event(now, Event::TtsStreamEnd), vec![Action::EndPlayback]);
        let later = now + Duration::from_secs(1);
        assert!(pipeline.tick(later, Mode::WakeWord).is_empty());
        pipeline.playback_finished(later);
        assert!(pipeline.tick(later, Mode::WakeWord).is_empty());
        assert_eq!(pipeline.tick(later + NEXT_RUN, Mode::WakeWord), vec![wake_word_start()]);
    }

    #[test]
    fn button_mode_starts_only_on_request_and_at_speech_to_text() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert!(pipeline.tick(now + Duration::from_secs(10), Mode::Button).is_empty());
        let actions = pipeline.listen(now);
        assert_eq!(actions, vec![Action::Start { flags: 0, conversation_id: String::new() }]);
        assert_eq!(pipeline.response(now, false), vec![Action::WakeDisplay]);
        assert!(pipeline.streaming());
        assert!(pipeline.listen(now).is_empty());
    }

    #[test]
    fn the_button_interrupts_a_wake_word_run() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        pipeline.response(now, false);
        assert_eq!(pipeline.listen(now), vec![Action::Stop, Action::Start { flags: 0, conversation_id: String::new() }]);
    }

    #[test]
    fn a_follow_up_question_continues_the_conversation_after_the_answer() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now);
        pipeline.response(now, false);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::TtsStreamStart);
        pipeline.event(now, Event::RunEnd);
        assert!(pipeline.tick(now, Mode::Button).is_empty());
        pipeline.playback_finished(now);
        assert_eq!(pipeline.tick(now, Mode::Button), vec![Action::Start { flags: 0, conversation_id: "c1".into() }]);
    }

    #[test]
    fn failing_runs_back_off_up_to_a_minute_and_a_wake_word_resets_it() {
        let mut now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        let mut delays = Vec::new();
        for _ in 0..8 {
            assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
            pipeline.response(now, false);
            pipeline.event(now, Event::Error { code: "wake-engine-missing".into() });
            pipeline.event(now, Event::RunEnd);
            delays.push(pipeline.backoff().as_secs());
            now += pipeline.backoff();
            assert!(pipeline.tick(now - Duration::from_millis(1), Mode::WakeWord).is_empty());
        }
        assert_eq!(delays, vec![2, 4, 8, 16, 32, 60, 60, 60]);
        pipeline.tick(now, Mode::WakeWord);
        pipeline.response(now, false);
        pipeline.event(now, Event::WakeWordEnd);
        assert_eq!(pipeline.backoff(), NEXT_RUN);
    }

    #[test]
    fn no_wake_word_and_speech_errors_do_not_back_off() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        pipeline.response(now, false);
        pipeline.event(now, Event::Error { code: NO_WAKE_WORD.into() });
        pipeline.event(now, Event::RunEnd);
        assert_eq!(pipeline.backoff(), NEXT_RUN);
        pipeline.tick(now + NEXT_RUN, Mode::WakeWord);
        pipeline.response(now, false);
        pipeline.event(now, Event::WakeWordEnd);
        pipeline.event(now, Event::Error { code: "stt-no-text-recognized".into() });
        pipeline.event(now, Event::RunEnd);
        assert_eq!(pipeline.backoff(), NEXT_RUN);
    }

    #[test]
    fn a_refused_or_unanswered_start_backs_off() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        assert!(pipeline.response(now, true).is_empty());
        assert_eq!(pipeline.backoff(), Duration::from_secs(2));
        let later = now + Duration::from_secs(2);
        pipeline.tick(later, Mode::WakeWord);
        assert_eq!(pipeline.tick(later + START_TIMEOUT, Mode::WakeWord), vec![Action::Stop]);
        assert_eq!(pipeline.backoff(), Duration::from_secs(4));
    }

    #[test]
    fn speech_is_cut_off_after_thirty_seconds_and_a_lost_result_is_given_up() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now);
        pipeline.response(now, false);
        assert!(pipeline.tick(now + SPEECH_LIMIT - Duration::from_millis(1), Mode::Button).is_empty());
        assert_eq!(pipeline.tick(now + SPEECH_LIMIT, Mode::Button), vec![Action::EndAudio]);
        let waiting = now + SPEECH_LIMIT;
        assert_eq!(pipeline.tick(waiting + RESULT_TIMEOUT, Mode::Button), vec![Action::Stop]);
        assert!(!pipeline.busy());
    }

    #[test]
    fn leaving_wake_word_mode_stops_the_listening_run() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        pipeline.response(now, false);
        assert_eq!(pipeline.tick(now, Mode::Button), vec![Action::Stop]);
        assert!(!pipeline.busy());
        assert!(pipeline.tick(now + Duration::from_secs(5), Mode::Button).is_empty());
    }
}
