use std::time::{Duration, Instant};

use super::Mode;

pub const FLAG_USE_WAKE_WORD: u32 = 1 << 1;
const START_TIMEOUT: Duration = Duration::from_secs(5);
const ANSWER_WAIT: Duration = Duration::from_secs(5);
const SPEECH_LIMIT: Duration = Duration::from_secs(30);
const RESULT_TIMEOUT: Duration = Duration::from_secs(60);
const NEXT_RUN: Duration = Duration::from_millis(200);
const LONGEST_BACKOFF: Duration = Duration::from_secs(60);
const HARMLESS_WAKE_WORD_ERRORS: [&str; 2] = ["no_wake_word", "duplicate_wake_up_detected"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Error { code: String },
    RunStart,
    RunEnd,
    WakeWordEnd,
    SpeechEnd,
    IntentEnd { conversation_id: String, continue_conversation: bool },
    TtsEnd,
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
    Cue,
    AnswerFinished,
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
    Confirming { stage: Stage, since: Instant },
    Streaming { stage: Stage, since: Instant },
    Waiting { since: Instant },
}

pub struct Pipeline {
    phase: Phase,
    playing: bool,
    answer_expected: Option<Instant>,
    run_start_seen: bool,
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
            answer_expected: None,
            run_start_seen: false,
            run_failed: false,
            failures: 0,
            next_start: now,
            conversation_id: String::new(),
            continue_conversation: false,
        }
    }

    pub fn streaming(&self) -> bool {
        matches!(self.phase, Phase::Confirming { .. } | Phase::Streaming { .. })
    }

    pub fn wants_microphone(&self) -> bool {
        matches!(self.phase, Phase::Starting { .. } | Phase::Confirming { .. } | Phase::Streaming { .. })
    }

    #[cfg(test)]
    fn busy(&self) -> bool {
        self.phase != Phase::Idle || self.playing
    }

    fn answering(&mut self, now: Instant) -> bool {
        if self.answer_expected.is_some_and(|since| now.duration_since(since) >= ANSWER_WAIT) {
            self.answer_expected = None;
        }
        self.playing || self.answer_expected.is_some()
    }

    pub fn tick(&mut self, now: Instant, mode: Mode) -> Vec<Action> {
        if mode == Mode::Off && self.phase != Phase::Idle && !matches!(self.phase, Phase::Waiting { .. }) {
            self.phase = Phase::Idle;
            self.continue_conversation = false;
            return vec![Action::Stop];
        }
        let answering = self.answering(now);
        match self.phase {
            Phase::Idle if answering => Vec::new(),
            Phase::Idle if self.continue_conversation && mode != Mode::Off => {
                self.continue_conversation = false;
                self.start(now, Stage::Speech)
            }
            Phase::Idle if mode == Mode::WakeWord && now >= self.next_start => self.start(now, Stage::WakeWord),
            Phase::Idle => Vec::new(),
            Phase::Starting { since, .. } | Phase::Confirming { since, .. } if now.duration_since(since) >= START_TIMEOUT => self.abort(now),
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

    pub fn listen(&mut self, now: Instant, mode: Mode) -> Vec<Action> {
        if mode == Mode::Off {
            return Vec::new();
        }
        let answering = self.answering(now);
        match self.phase {
            Phase::Idle if !answering => {
                self.conversation_id.clear();
                self.start(now, Stage::Speech)
            }
            Phase::Streaming { stage: Stage::WakeWord, .. } => {
                self.conversation_id.clear();
                let mut actions = vec![Action::Stop];
                actions.extend(self.start(now, Stage::Speech));
                actions
            }
            _ => Vec::new(),
        }
    }

    pub fn response(&mut self, now: Instant, error: bool) -> Vec<Action> {
        let Phase::Starting { stage, since } = self.phase else {
            return Vec::new();
        };
        if error {
            self.fail(now);
            return Vec::new();
        }
        self.phase = Phase::Confirming { stage, since };
        if self.run_start_seen {
            return self.confirm(now);
        }
        Vec::new()
    }

    pub fn event(&mut self, now: Instant, event: Event) -> Vec<Action> {
        if let Phase::Starting { .. } | Phase::Confirming { .. } = self.phase {
            return match event {
                Event::RunStart if matches!(self.phase, Phase::Starting { .. }) => {
                    self.run_start_seen = true;
                    Vec::new()
                }
                Event::RunStart => self.confirm(now),
                Event::TtsStreamEnd => vec![Action::EndPlayback],
                _ => Vec::new(),
            };
        }
        match event {
            Event::RunStart => Vec::new(),
            Event::Error { code } => {
                let waiting_for_wake_word = matches!(self.phase, Phase::Streaming { stage: Stage::WakeWord, .. });
                if waiting_for_wake_word && !HARMLESS_WAKE_WORD_ERRORS.contains(&code.as_str()) {
                    self.run_failed = true;
                }
                self.continue_conversation = false;
                self.stop_streaming(now)
            }
            Event::WakeWordEnd => {
                let Phase::Streaming { stage: Stage::WakeWord, .. } = self.phase else {
                    return Vec::new();
                };
                self.failures = 0;
                self.phase = Phase::Streaming { stage: Stage::Speech, since: now };
                vec![Action::WakeDisplay, Action::Cue]
            }
            Event::SpeechEnd => self.stop_streaming(now),
            Event::IntentEnd { conversation_id, continue_conversation } => {
                self.conversation_id = conversation_id;
                self.continue_conversation = continue_conversation;
                Vec::new()
            }
            Event::TtsEnd => {
                if !self.playing {
                    self.answer_expected = Some(now);
                }
                Vec::new()
            }
            Event::TtsStreamStart => {
                self.answer_expected = None;
                self.playing = true;
                vec![Action::StartPlayback]
            }
            Event::TtsStreamEnd => vec![Action::EndPlayback],
            Event::RunEnd => {
                let mut actions = self.stop_streaming(now);
                if self.phase == Phase::Idle {
                    return actions;
                }
                if self.run_failed {
                    self.fail(now);
                } else {
                    self.phase = Phase::Idle;
                    self.next_start = now + NEXT_RUN;
                }
                self.run_failed = false;
                if !self.answering(now) {
                    actions.push(Action::AnswerFinished);
                }
                actions
            }
            Event::Other => Vec::new(),
        }
    }

    pub fn playback_finished(&mut self, now: Instant, answer: bool) -> Vec<Action> {
        if !answer {
            return Vec::new();
        }
        self.playing = false;
        if self.phase == Phase::Idle {
            self.next_start = self.next_start.max(now + NEXT_RUN);
        }
        vec![Action::AnswerFinished]
    }

    pub fn backoff(&self) -> Duration {
        if self.failures == 0 {
            NEXT_RUN
        } else {
            Duration::from_secs(1u64 << self.failures.min(6)).min(LONGEST_BACKOFF)
        }
    }

    fn confirm(&mut self, now: Instant) -> Vec<Action> {
        let Phase::Confirming { stage, .. } = self.phase else {
            return Vec::new();
        };
        self.phase = Phase::Streaming { stage, since: now };
        if stage == Stage::Speech {
            vec![Action::WakeDisplay, Action::Cue]
        } else {
            Vec::new()
        }
    }

    fn start(&mut self, now: Instant, stage: Stage) -> Vec<Action> {
        self.phase = Phase::Starting { stage, since: now };
        self.run_start_seen = false;
        self.run_failed = false;
        let flags = if stage == Stage::WakeWord { FLAG_USE_WAKE_WORD } else { 0 };
        let conversation_id = if stage == Stage::Speech { self.conversation_id.clone() } else { String::new() };
        vec![Action::Start { flags, conversation_id }]
    }

    fn stop_streaming(&mut self, now: Instant) -> Vec<Action> {
        match self.phase {
            Phase::Streaming { .. } => {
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

    fn speech_start(conversation_id: &str) -> Action {
        Action::Start { flags: 0, conversation_id: conversation_id.into() }
    }

    fn started(pipeline: &mut Pipeline, now: Instant) {
        assert!(pipeline.response(now, false).is_empty());
        pipeline.event(now, Event::RunStart);
    }

    #[test]
    fn a_wake_word_run_streams_until_speech_ends_and_restarts_after_the_answer() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
        assert!(!pipeline.streaming());
        assert!(pipeline.response(now, false).is_empty());
        assert!(pipeline.streaming());
        assert!(pipeline.event(now, Event::RunStart).is_empty());
        assert_eq!(pipeline.event(now, Event::WakeWordEnd), vec![Action::WakeDisplay, Action::Cue]);
        assert_eq!(pipeline.event(now, Event::SpeechEnd), vec![Action::EndAudio]);
        assert!(!pipeline.streaming());
        assert!(pipeline.event(now, Event::TtsEnd).is_empty());
        assert!(pipeline.event(now, Event::RunEnd).is_empty());
        assert!(pipeline.tick(now + Duration::from_secs(1), Mode::WakeWord).is_empty());
        assert_eq!(pipeline.event(now, Event::TtsStreamStart), vec![Action::StartPlayback]);
        assert_eq!(pipeline.event(now, Event::TtsStreamEnd), vec![Action::EndPlayback]);
        let later = now + Duration::from_secs(10);
        assert!(pipeline.tick(later, Mode::WakeWord).is_empty());
        assert_eq!(pipeline.playback_finished(later, true), vec![Action::AnswerFinished]);
        assert!(pipeline.tick(later, Mode::WakeWord).is_empty());
        assert_eq!(pipeline.tick(later + NEXT_RUN, Mode::WakeWord), vec![wake_word_start()]);
    }

    #[test]
    fn a_run_start_before_the_response_counts() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        assert!(pipeline.event(now, Event::RunStart).is_empty());
        assert_eq!(pipeline.response(now, false), vec![Action::WakeDisplay, Action::Cue]);
        assert!(pipeline.tick(now + START_TIMEOUT, Mode::Button).is_empty());
        assert!(pipeline.streaming());
    }

    #[test]
    fn an_answer_that_never_streams_is_given_up_after_five_seconds() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::TtsEnd);
        assert!(pipeline.event(now, Event::RunEnd).is_empty());
        assert!(pipeline.tick(now + ANSWER_WAIT - Duration::from_millis(1), Mode::WakeWord).is_empty());
        assert_eq!(pipeline.tick(now + ANSWER_WAIT, Mode::WakeWord), vec![wake_word_start()]);
    }

    #[test]
    fn a_run_without_an_answer_tells_home_assistant_it_is_finished() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        started(&mut pipeline, now);
        pipeline.event(now, Event::Error { code: "no_wake_word".into() });
        assert_eq!(pipeline.event(now, Event::RunEnd), vec![Action::AnswerFinished]);
    }

    #[test]
    fn a_chime_does_not_hold_runs_back() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert!(pipeline.playback_finished(now, false).is_empty());
        assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
    }

    #[test]
    fn button_mode_starts_only_on_request_and_at_speech_to_text() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert!(pipeline.tick(now + Duration::from_secs(10), Mode::Button).is_empty());
        assert_eq!(pipeline.listen(now, Mode::Button), vec![speech_start("")]);
        assert!(pipeline.response(now, false).is_empty());
        assert_eq!(pipeline.event(now, Event::RunStart), vec![Action::WakeDisplay, Action::Cue]);
        assert!(pipeline.streaming());
        assert!(pipeline.listen(now, Mode::Button).is_empty());
    }

    #[test]
    fn off_refuses_the_button_and_stops_a_run() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert!(pipeline.listen(now, Mode::Off).is_empty());
        assert!(pipeline.tick(now, Mode::Off).is_empty());
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        assert_eq!(pipeline.tick(now, Mode::Off), vec![Action::Stop]);
        assert!(!pipeline.busy());
    }

    #[test]
    fn the_button_interrupts_a_wake_word_run_and_ignores_its_late_run_end() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        started(&mut pipeline, now);
        assert_eq!(pipeline.listen(now, Mode::WakeWord), vec![Action::Stop, speech_start("")]);
        assert!(pipeline.event(now, Event::RunEnd).is_empty());
        assert!(pipeline.response(now, false).is_empty());
        assert!(pipeline.event(now, Event::RunEnd).is_empty());
        assert!(pipeline.event(now, Event::Error { code: "x".into() }).is_empty());
        assert!(pipeline.streaming());
        assert_eq!(pipeline.event(now, Event::RunStart), vec![Action::WakeDisplay, Action::Cue]);
        assert!(pipeline.streaming());
    }

    #[test]
    fn a_follow_up_question_continues_the_conversation_after_the_answer() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::TtsEnd);
        pipeline.event(now, Event::TtsStreamStart);
        pipeline.event(now, Event::RunEnd);
        assert!(pipeline.tick(now, Mode::Button).is_empty());
        pipeline.playback_finished(now, true);
        assert_eq!(pipeline.tick(now, Mode::Button), vec![speech_start("c1")]);
    }

    #[test]
    fn failing_runs_back_off_up_to_a_minute_and_a_wake_word_resets_it() {
        let mut now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        let mut delays = Vec::new();
        for _ in 0..8 {
            assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
            started(&mut pipeline, now);
            pipeline.event(now, Event::Error { code: "wake-provider-missing".into() });
            pipeline.event(now, Event::RunEnd);
            delays.push(pipeline.backoff().as_secs());
            now += pipeline.backoff();
            assert!(pipeline.tick(now - Duration::from_millis(1), Mode::WakeWord).is_empty());
        }
        assert_eq!(delays, vec![2, 4, 8, 16, 32, 60, 60, 60]);
        pipeline.tick(now, Mode::WakeWord);
        started(&mut pipeline, now);
        pipeline.event(now, Event::WakeWordEnd);
        assert_eq!(pipeline.backoff(), NEXT_RUN);
    }

    #[test]
    fn harmless_wake_word_and_speech_errors_do_not_back_off() {
        let mut now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        for code in HARMLESS_WAKE_WORD_ERRORS {
            pipeline.tick(now, Mode::WakeWord);
            started(&mut pipeline, now);
            pipeline.event(now, Event::Error { code: code.into() });
            pipeline.event(now, Event::RunEnd);
            assert_eq!(pipeline.backoff(), NEXT_RUN);
            now += NEXT_RUN;
        }
        pipeline.tick(now, Mode::WakeWord);
        started(&mut pipeline, now);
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
    fn a_run_that_home_assistant_never_starts_is_stopped_after_five_seconds() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        assert!(pipeline.response(now, false).is_empty());
        assert!(pipeline.streaming());
        assert!(pipeline.tick(now + START_TIMEOUT - Duration::from_millis(1), Mode::WakeWord).is_empty());
        assert_eq!(pipeline.tick(now + START_TIMEOUT, Mode::WakeWord), vec![Action::Stop]);
        assert!(!pipeline.streaming());
        assert_eq!(pipeline.backoff(), Duration::from_secs(2));
    }

    #[test]
    fn speech_is_cut_off_after_thirty_seconds_and_a_lost_result_is_given_up() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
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
        started(&mut pipeline, now);
        assert_eq!(pipeline.tick(now, Mode::Button), vec![Action::Stop]);
        assert!(!pipeline.busy());
        assert!(pipeline.tick(now + Duration::from_secs(5), Mode::Button).is_empty());
    }
}
