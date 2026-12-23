use std::time::{Duration, Instant};

use super::{FollowUp, Mode};

pub const FLAG_USE_WAKE_WORD: u32 = 1 << 1;
const START_TIMEOUT: Duration = Duration::from_secs(5);
const ANSWER_WAIT: Duration = Duration::from_secs(5);
const SPEECH_LIMIT: Duration = Duration::from_secs(30);
const RESULT_TIMEOUT: Duration = Duration::from_secs(120);
const NEXT_RUN: Duration = Duration::from_millis(200);
const LONGEST_BACKOFF: Duration = Duration::from_secs(300);
const UNAVAILABLE_AFTER: u32 = 2;
const HEALTHY_STREAM: Duration = Duration::from_secs(30);
pub const OPEN_MICROPHONE: Duration = Duration::from_millis(3500);
pub const TRAILING_QUIET: Duration = Duration::from_millis(1000);
const LONGEST_CONVERSATION: u32 = 5;
pub const NO_TEXT: &str = "stt-no-text-recognized";
const HARMLESS_WAKE_WORD_ERRORS: [&str; 2] = ["duplicate_wake_up_detected", "wake_word_detection_aborted"];
const SILENT_ERRORS: [&str; 3] = ["no_wake_word", "duplicate_wake_up_detected", "wake_word_detection_aborted"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Error { code: String },
    RunStart,
    RunEnd,
    WakeWordEnd,
    SpeechStart,
    SpeechEnd,
    IntentEnd { conversation_id: String, continue_conversation: bool },
    TtsEnd { has_audio: bool },
    TtsStreamStart,
    TtsStreamEnd,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Start { flags: u32, conversation_id: String },
    Stop,
    EndAudio,
    Thinking,
    StartPlayback,
    EndPlayback,
    WakeDisplay,
    Cue,
    FollowUpCue,
    ErrorTone,
    AnswerFinished,
    CheckSpeech,
    AnnouncementFinished { success: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SpeechGuard {
    listening_since: Option<Instant>,
    heard_by_home_assistant: bool,
    checked: bool,
    last_speech_on_the_panel: Option<Instant>,
}

impl SpeechGuard {
    fn deadline_passed(&self, now: Instant) -> bool {
        !self.checked && !self.heard_by_home_assistant && self.listening_since.is_some_and(|since| now.duration_since(since) >= OPEN_MICROPHONE)
    }

    fn quiet_after_speech(&self, now: Instant) -> bool {
        !self.heard_by_home_assistant && self.last_speech_on_the_panel.is_some_and(|last| now.duration_since(last) >= TRAILING_QUIET)
    }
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
    run_failed: bool,
    wake_word_ended: bool,
    previous_run_open: bool,
    failures: u32,
    unanswered: u32,
    failed_runs: u32,
    next_start: Instant,
    conversation_id: String,
    continue_conversation: bool,
    follow_up: FollowUp,
    follow_up_run: bool,
    follow_ups: u32,
    asked: bool,
    mode: Option<Mode>,
    guard: Option<SpeechGuard>,
    announcing: bool,
    wake_allowed: bool,
    stopped: bool,
}

impl Pipeline {
    pub fn new(now: Instant) -> Self {
        Pipeline {
            phase: Phase::Idle,
            playing: false,
            answer_expected: None,
            run_failed: false,
            wake_word_ended: false,
            previous_run_open: false,
            failures: 0,
            unanswered: 0,
            failed_runs: 0,
            next_start: now,
            conversation_id: String::new(),
            continue_conversation: false,
            follow_up: FollowUp::Off,
            follow_up_run: false,
            follow_ups: 0,
            asked: false,
            mode: None,
            guard: None,
            announcing: false,
            wake_allowed: true,
            stopped: false,
        }
    }

    pub fn set_wake_allowed(&mut self, allowed: bool) {
        self.wake_allowed = allowed;
    }

    pub fn set_follow_up(&mut self, now: Instant, choice: FollowUp) -> Vec<Action> {
        if self.follow_up == FollowUp::EveryAnswer && choice == FollowUp::Questions {
            self.continue_conversation &= self.asked;
        }
        self.follow_up = choice;
        if choice != FollowUp::Off {
            return Vec::new();
        }
        self.end_follow_up_run(now)
    }

    pub fn end_follow_up_run(&mut self, now: Instant) -> Vec<Action> {
        self.continue_conversation = false;
        if !self.follow_up_run {
            return Vec::new();
        }
        self.end_listening_run(now)
    }

    pub fn end_listening_run(&mut self, now: Instant) -> Vec<Action> {
        self.continue_conversation = false;
        let listening = matches!(self.phase, Phase::Starting { .. } | Phase::Confirming { .. } | Phase::Streaming { .. });
        if !listening {
            return Vec::new();
        }
        self.follow_up_run = false;
        self.phase = Phase::Idle;
        self.next_start = now + NEXT_RUN;
        vec![self.stop_run()]
    }

    pub fn stop(&mut self, now: Instant) -> Vec<Action> {
        self.continue_conversation = false;
        self.follow_up_run = false;
        self.stopped = true;
        let mut actions = Vec::new();
        if self.phase != Phase::Idle {
            self.phase = Phase::Idle;
            self.next_start = now + NEXT_RUN;
            actions.push(self.stop_run());
        }
        if self.answering() {
            self.answer_expected = None;
            actions.extend(self.playback_finished(now, true));
        }
        actions
    }

    pub fn cancel_follow_up(&mut self) -> bool {
        std::mem::take(&mut self.continue_conversation)
    }

    pub fn quiet(&self) -> bool {
        self.follow_up_run && self.follow_up == FollowUp::EveryAnswer
    }

    pub fn follow_up_run(&self) -> bool {
        self.follow_up_run
    }

    pub fn speech_starting(&self) -> bool {
        matches!(self.phase, Phase::Starting { stage: Stage::Speech, .. } | Phase::Confirming { stage: Stage::Speech, .. })
    }

    pub fn streaming(&self) -> bool {
        matches!(self.phase, Phase::Confirming { .. } | Phase::Streaming { .. })
    }

    pub fn streaming_stage(&self) -> Option<&'static str> {
        match self.phase {
            Phase::Confirming { stage, .. } | Phase::Streaming { stage, .. } => Some(if stage == Stage::WakeWord { "wake" } else { "speech" }),
            _ => None,
        }
    }

    pub fn awaiting_start(&self) -> bool {
        matches!(self.phase, Phase::Starting { .. } | Phase::Confirming { .. })
    }

    pub fn wants_microphone(&self) -> bool {
        matches!(self.phase, Phase::Starting { .. } | Phase::Confirming { .. } | Phase::Streaming { .. })
    }

    #[cfg(test)]
    fn busy(&self) -> bool {
        self.phase != Phase::Idle || self.playing
    }

    pub fn in_conversation(&self) -> bool {
        self.answering()
            || matches!(
                self.phase,
                Phase::Starting { stage: Stage::Speech, .. }
                    | Phase::Confirming { stage: Stage::Speech, .. }
                    | Phase::Streaming { stage: Stage::Speech, .. }
                    | Phase::Waiting { .. }
            )
    }

    pub fn press_answered(&self) -> bool {
        self.answering()
            || matches!(self.phase, Phase::Starting { stage: Stage::Speech, .. } | Phase::Confirming { stage: Stage::Speech, .. } | Phase::Streaming { stage: Stage::Speech, .. })
            || (matches!(self.phase, Phase::Waiting { .. }) && !self.wake_word_ended)
    }

    pub fn wake_word_unavailable(&self) -> bool {
        self.unanswered >= UNAVAILABLE_AFTER || self.failed_runs >= UNAVAILABLE_AFTER
    }

    fn answering(&self) -> bool {
        self.playing || self.answer_expected.is_some()
    }

    fn expire_answer(&mut self, now: Instant) -> Vec<Action> {
        if self.answer_expected.is_some_and(|since| now.duration_since(since) >= ANSWER_WAIT) {
            self.answer_expected = None;
            if !self.playing {
                self.continue_conversation &= self.follow_up != FollowUp::EveryAnswer;
                return vec![Action::AnswerFinished, Action::ErrorTone];
            }
        }
        Vec::new()
    }

    fn follow_mode(&mut self, now: Instant, mode: Mode) {
        if self.mode != Some(mode) {
            self.mode = Some(mode);
            self.failures = 0;
            self.unanswered = 0;
            self.failed_runs = 0;
            self.next_start = now;
            self.continue_conversation = false;
            self.conversation_id.clear();
        }
    }

    pub fn tick(&mut self, now: Instant, mode: Mode) -> Vec<Action> {
        self.follow_mode(now, mode);
        if mode == Mode::Off && self.phase != Phase::Idle && !matches!(self.phase, Phase::Waiting { .. }) {
            self.phase = Phase::Idle;
            self.continue_conversation = false;
            return vec![self.stop_run()];
        }
        let mut actions = self.expire_answer(now);
        let answering = self.answering();
        actions.extend(match self.phase {
            Phase::Idle if answering || self.announcing => Vec::new(),
            Phase::Idle if self.continue_conversation && self.follow_up != FollowUp::Off && mode != Mode::Off => {
                self.continue_conversation = false;
                let follow_ups = self.follow_ups + 1;
                let actions = self.start(now, Stage::Speech);
                self.follow_up_run = true;
                self.follow_ups = follow_ups;
                actions
            }
            Phase::Idle if mode == Mode::WakeWord && self.wake_allowed && now >= self.next_start => self.start(now, Stage::WakeWord),
            Phase::Idle => Vec::new(),
            Phase::Starting { stage, since } | Phase::Confirming { stage, since } if now.duration_since(since) >= START_TIMEOUT => {
                if stage == Stage::WakeWord {
                    self.unanswered = self.unanswered.saturating_add(1);
                }
                self.abort(now, stage)
            }
            Phase::Starting { stage: Stage::WakeWord, .. } | Phase::Confirming { stage: Stage::WakeWord, .. } | Phase::Streaming { stage: Stage::WakeWord, .. }
                if mode != Mode::WakeWord || !self.wake_allowed =>
            {
                self.phase = Phase::Idle;
                vec![self.stop_run()]
            }
            Phase::Streaming { stage: Stage::WakeWord, since } if (self.failures > 0 || self.failed_runs > 0) && now.duration_since(since) >= HEALTHY_STREAM => {
                self.failures = 0;
                self.failed_runs = 0;
                Vec::new()
            }
            Phase::Streaming { stage: Stage::Speech, .. } if self.guard.is_some_and(|guard| guard.deadline_passed(now)) => {
                if let Some(guard) = &mut self.guard {
                    guard.checked = true;
                }
                vec![Action::CheckSpeech]
            }
            Phase::Streaming { stage: Stage::Speech, .. } if self.guard.is_some_and(|guard| guard.quiet_after_speech(now)) => self.end_of_speech(now),
            Phase::Streaming { stage: Stage::Speech, since } if now.duration_since(since) >= SPEECH_LIMIT => self.end_of_speech(now),
            Phase::Waiting { since } if now.duration_since(since) >= RESULT_TIMEOUT && self.wake_word_ended => {
                self.continue_conversation = false;
                if self.run_failed {
                    self.failed_runs = self.failed_runs.saturating_add(1);
                    self.fail(now);
                } else {
                    self.phase = Phase::Idle;
                    self.next_start = now + NEXT_RUN;
                }
                vec![self.stop_run()]
            }
            Phase::Waiting { since } if now.duration_since(since) >= RESULT_TIMEOUT => self.abort(now, Stage::Speech),
            _ => Vec::new(),
        });
        actions
    }

    pub fn listening(&mut self, now: Instant) -> bool {
        match (self.phase, &mut self.guard) {
            (Phase::Streaming { stage: Stage::Speech, .. }, Some(guard)) if !guard.heard_by_home_assistant => {
                guard.listening_since.get_or_insert(now);
                true
            }
            _ => false,
        }
    }

    pub fn speech_on_the_panel(&mut self, now: Instant) {
        if let Some(last) = self.guard.as_mut().and_then(|guard| guard.last_speech_on_the_panel.as_mut()) {
            *last = (*last).max(now);
        }
    }

    pub fn speech_checked(&mut self, now: Instant, last_speech: Option<Instant>) -> Vec<Action> {
        if !matches!(self.phase, Phase::Streaming { stage: Stage::Speech, .. }) {
            return Vec::new();
        }
        let quiet = self.quiet();
        match (last_speech, &mut self.guard) {
            (Some(last), Some(guard)) => {
                guard.last_speech_on_the_panel = Some(last);
                Vec::new()
            }
            (Some(_), None) => Vec::new(),
            (None, _) if quiet => self.end_listening_run(now),
            (None, _) => self.abort(now, Stage::Speech),
        }
    }

    pub fn listen(&mut self, now: Instant, mode: Mode) -> Vec<Action> {
        self.follow_mode(now, mode);
        if mode == Mode::Off {
            return Vec::new();
        }
        let mut actions = self.expire_answer(now);
        let answering = self.answering();
        actions.extend(match self.phase {
            Phase::Idle if !answering && !self.announcing => {
                self.conversation_id.clear();
                self.start(now, Stage::Speech)
            }
            Phase::Streaming { stage: Stage::WakeWord, .. } => {
                self.conversation_id.clear();
                let mut actions = vec![self.stop_run()];
                actions.extend(self.start(now, Stage::Speech));
                actions
            }
            _ => Vec::new(),
        });
        actions
    }

    pub fn ready_for_wake_word(&self) -> bool {
        self.phase == Phase::Idle && !self.answering() && !self.continue_conversation && !self.announcing
    }

    pub fn announcing(&self) -> bool {
        self.announcing
    }

    pub fn announce(&mut self, now: Instant) -> Vec<Action> {
        self.announcing = true;
        self.continue_conversation = false;
        self.follow_up_run = false;
        self.answer_expected = None;
        self.playing = false;
        self.guard = None;
        if self.phase == Phase::Idle {
            return Vec::new();
        }
        self.phase = Phase::Idle;
        self.next_start = now + NEXT_RUN;
        vec![self.stop_run()]
    }

    pub fn announcement_finished(&mut self, now: Instant) {
        self.announcing = false;
        self.next_start = self.next_start.max(now + NEXT_RUN);
    }

    pub fn wake_word(&mut self, now: Instant, mode: Mode) -> Vec<Action> {
        self.follow_mode(now, mode);
        let panel_listens = mode == Mode::PanelWakeWord || (mode == Mode::WakeWord && !self.wake_allowed);
        if !panel_listens || !self.ready_for_wake_word() {
            return Vec::new();
        }
        self.conversation_id.clear();
        self.start(now, Stage::Speech)
    }

    pub fn response(&mut self, now: Instant, error: bool) -> Vec<Action> {
        let Phase::Starting { stage, since } = self.phase else {
            return Vec::new();
        };
        if error {
            if stage == Stage::Speech {
                self.phase = Phase::Idle;
                self.next_start = now + NEXT_RUN;
                self.continue_conversation = false;
                return vec![Action::ErrorTone];
            }
            self.fail(now);
            return Vec::new();
        }
        self.phase = Phase::Confirming { stage, since };
        Vec::new()
    }

    pub fn event(&mut self, now: Instant, event: Event) -> Vec<Action> {
        if self.announcing || self.stopped {
            return Vec::new();
        }
        if let Phase::Starting { stage, .. } | Phase::Confirming { stage, .. } = self.phase {
            return match event {
                Event::RunStart => self.confirm(now),
                Event::TtsStreamEnd => vec![Action::EndPlayback],
                Event::Error { code } if stage == Stage::Speech && !self.previous_run_open && !SILENT_ERRORS.contains(&code.as_str()) => {
                    let actions = self.abort(now, Stage::Speech);
                    self.previous_run_open = false;
                    actions
                }
                _ => Vec::new(),
            };
        }
        if let Phase::Waiting { .. } = self.phase {
            self.phase = Phase::Waiting { since: now };
        }
        match event {
            Event::RunStart => Vec::new(),
            Event::Error { code } => {
                let waiting_for_wake_word = matches!(self.phase, Phase::Streaming { stage: Stage::WakeWord, .. });
                let harmless = HARMLESS_WAKE_WORD_ERRORS.contains(&code.as_str());
                if waiting_for_wake_word && !harmless {
                    self.run_failed = true;
                }
                self.wake_word_ended |= waiting_for_wake_word;
                let in_speech = !self.wake_word_ended && matches!(self.phase, Phase::Streaming { stage: Stage::Speech, .. } | Phase::Waiting { .. });
                self.continue_conversation = false;
                let mut actions = self.stop_streaming(now);
                if in_speech && !SILENT_ERRORS.contains(&code.as_str()) && !(self.quiet() && code == NO_TEXT) {
                    actions.push(Action::ErrorTone);
                }
                actions
            }
            Event::WakeWordEnd => {
                let Phase::Streaming { stage: Stage::WakeWord, .. } = self.phase else {
                    return Vec::new();
                };
                self.failures = 0;
                self.failed_runs = 0;
                self.phase = Phase::Streaming { stage: Stage::Speech, since: now };
                vec![Action::WakeDisplay, Action::Cue]
            }
            Event::SpeechStart => {
                if let (Phase::Streaming { stage: Stage::Speech, .. }, Some(guard)) = (self.phase, &mut self.guard) {
                    guard.heard_by_home_assistant = true;
                }
                Vec::new()
            }
            Event::SpeechEnd => self.end_of_speech(now),
            Event::IntentEnd { conversation_id, continue_conversation } => {
                self.conversation_id = conversation_id;
                self.asked = continue_conversation;
                self.continue_conversation = match self.follow_up {
                    FollowUp::Off => false,
                    FollowUp::Questions => continue_conversation,
                    FollowUp::EveryAnswer => self.follow_ups < LONGEST_CONVERSATION,
                };
                Vec::new()
            }
            Event::TtsEnd { has_audio } => {
                if has_audio && !self.playing {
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
                    self.failed_runs = self.failed_runs.saturating_add(1);
                    self.fail(now);
                } else {
                    self.phase = Phase::Idle;
                    self.next_start = now + NEXT_RUN;
                }
                self.run_failed = false;
                if !self.answering() {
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
            Duration::from_secs(1u64 << self.failures.min(9)).min(LONGEST_BACKOFF)
        }
    }

    fn confirm(&mut self, now: Instant) -> Vec<Action> {
        let (Phase::Starting { stage, .. } | Phase::Confirming { stage, .. }) = self.phase else {
            return Vec::new();
        };
        self.phase = Phase::Streaming { stage, since: now };
        self.previous_run_open = false;
        if stage == Stage::WakeWord {
            self.unanswered = 0;
        }
        if stage == Stage::Speech {
            self.guard = Some(SpeechGuard::default());
            vec![Action::WakeDisplay, if self.follow_up_run { Action::FollowUpCue } else { Action::Cue }]
        } else {
            Vec::new()
        }
    }

    fn start(&mut self, now: Instant, stage: Stage) -> Vec<Action> {
        self.phase = Phase::Starting { stage, since: now };
        self.stopped = false;
        self.guard = None;
        self.run_failed = false;
        self.wake_word_ended = false;
        self.follow_up_run = false;
        self.follow_ups = 0;
        let flags = if stage == Stage::WakeWord { FLAG_USE_WAKE_WORD } else { 0 };
        let conversation_id = if stage == Stage::Speech { self.conversation_id.clone() } else { String::new() };
        vec![Action::Start { flags, conversation_id }]
    }

    fn stop_run(&mut self) -> Action {
        self.previous_run_open = true;
        Action::Stop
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

    fn end_of_speech(&mut self, now: Instant) -> Vec<Action> {
        let mut actions = self.stop_streaming(now);
        if actions.contains(&Action::EndAudio) {
            actions.push(Action::Thinking);
        }
        actions
    }

    pub fn microphone_failed(&mut self, now: Instant) -> Vec<Action> {
        match self.phase {
            Phase::Starting { stage: Stage::Speech, .. } | Phase::Confirming { stage: Stage::Speech, .. } | Phase::Streaming { stage: Stage::Speech, .. } => {
                self.phase = Phase::Idle;
                self.next_start = now + NEXT_RUN;
                self.continue_conversation = false;
                vec![self.stop_run(), Action::ErrorTone]
            }
            _ => Vec::new(),
        }
    }

    fn abort(&mut self, now: Instant, stage: Stage) -> Vec<Action> {
        self.continue_conversation = false;
        if stage == Stage::WakeWord {
            self.fail(now);
            vec![self.stop_run()]
        } else {
            self.phase = Phase::Idle;
            self.next_start = now + NEXT_RUN;
            vec![self.stop_run(), Action::ErrorTone]
        }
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
        assert_eq!(pipeline.event(now, Event::SpeechEnd), vec![Action::EndAudio, Action::Thinking]);
        assert!(!pipeline.streaming());
        assert!(pipeline.event(now, Event::TtsEnd { has_audio: true }).is_empty());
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
    fn the_panel_mode_starts_a_run_at_speech_only_after_a_detection() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        for second in 0..10 {
            assert!(pipeline.tick(now + Duration::from_secs(second), Mode::PanelWakeWord).is_empty());
        }
        assert!(!pipeline.wants_microphone());
        assert!(pipeline.ready_for_wake_word());
        assert!(pipeline.wake_word(now, Mode::WakeWord).is_empty());
        assert!(pipeline.wake_word(now, Mode::Button).is_empty());
        assert!(pipeline.wake_word(now, Mode::Off).is_empty());
        let later = now + Duration::from_secs(10);
        assert_eq!(pipeline.wake_word(later, Mode::PanelWakeWord), vec![speech_start("")]);
        assert!(!pipeline.ready_for_wake_word());
        assert!(pipeline.wake_word(later, Mode::PanelWakeWord).is_empty());
        assert!(pipeline.press_answered());
        started(&mut pipeline, later);
        assert_eq!(pipeline.streaming_stage(), Some("speech"));
        assert!(pipeline.in_conversation());
        assert_eq!(pipeline.event(later, Event::SpeechEnd), vec![Action::EndAudio, Action::Thinking]);
        pipeline.event(later, Event::TtsEnd { has_audio: true });
        assert_eq!(pipeline.event(later, Event::TtsStreamStart), vec![Action::StartPlayback]);
        assert!(pipeline.event(later, Event::RunEnd).is_empty());
        assert!(!pipeline.ready_for_wake_word());
        assert_eq!(pipeline.playback_finished(later, true), vec![Action::AnswerFinished]);
        assert!(pipeline.ready_for_wake_word());
        assert!(pipeline.tick(later + Duration::from_secs(60), Mode::PanelWakeWord).is_empty());
    }

    #[test]
    fn the_panel_mode_keeps_follow_up_behind_its_switch() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Off);
        pipeline.wake_word(now, Mode::PanelWakeWord);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c".into(), continue_conversation: true });
        pipeline.event(now, Event::RunEnd);
        assert!(pipeline.ready_for_wake_word());
        assert!(pipeline.tick(now + Duration::from_secs(1), Mode::PanelWakeWord).is_empty());
        assert_eq!(pipeline.wake_word(now + Duration::from_secs(2), Mode::PanelWakeWord), vec![speech_start("")]);
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.wake_word(now, Mode::PanelWakeWord);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c".into(), continue_conversation: true });
        pipeline.event(now, Event::RunEnd);
        assert!(!pipeline.ready_for_wake_word());
        assert_eq!(pipeline.tick(now + Duration::from_secs(1), Mode::PanelWakeWord), vec![speech_start("c")]);
        assert!(pipeline.follow_up_run());
    }

    fn answered(pipeline: &mut Pipeline, now: Instant, asks: bool) {
        started(pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c".into(), continue_conversation: asks });
        pipeline.event(now, Event::TtsStreamStart);
        pipeline.event(now, Event::RunEnd);
        pipeline.playback_finished(now, true);
    }

    fn conversing(now: Instant) -> Pipeline {
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::EveryAnswer);
        pipeline.wake_word(now, Mode::PanelWakeWord);
        pipeline
    }

    #[test]
    fn a_conversation_goes_on_without_a_question_up_to_its_limit_and_the_wake_word_starts_a_new_count() {
        let now = Instant::now();
        let mut pipeline = conversing(now);
        for _ in 0..2 {
            for _ in 0..LONGEST_CONVERSATION {
                answered(&mut pipeline, now, false);
                assert_eq!(pipeline.tick(now, Mode::PanelWakeWord), vec![speech_start("c")]);
                assert!(pipeline.follow_up_run() && pipeline.quiet());
            }
            answered(&mut pipeline, now, true);
            assert!(pipeline.tick(now, Mode::PanelWakeWord).is_empty());
            assert!(pipeline.ready_for_wake_word());
            assert_eq!(pipeline.wake_word(now, Mode::PanelWakeWord), vec![speech_start("")]);
            assert!(!pipeline.quiet());
        }
    }

    #[test]
    fn silence_and_unclear_speech_end_a_conversation_without_the_error_tone_and_a_first_run_with_it() {
        let now = Instant::now();
        let mut pipeline = conversing(now);
        started(&mut pipeline, now);
        assert_eq!(pipeline.speech_checked(now, None), vec![Action::Stop, Action::ErrorTone]);
        let mut pipeline = conversing(now);
        answered(&mut pipeline, now, false);
        pipeline.tick(now, Mode::PanelWakeWord);
        started(&mut pipeline, now);
        assert_eq!(pipeline.speech_checked(now, None), vec![Action::Stop]);
        assert!(pipeline.ready_for_wake_word());
        let mut pipeline = conversing(now);
        answered(&mut pipeline, now, false);
        pipeline.tick(now, Mode::PanelWakeWord);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        assert!(pipeline.event(now, Event::Error { code: NO_TEXT.into() }).is_empty());
        assert_eq!(pipeline.event(now, Event::RunEnd), vec![Action::AnswerFinished]);
        assert!(pipeline.ready_for_wake_word());
    }

    #[test]
    fn an_answer_that_never_plays_ends_a_conversation() {
        let now = Instant::now();
        let mut pipeline = conversing(now);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c".into(), continue_conversation: false });
        pipeline.event(now, Event::TtsEnd { has_audio: true });
        pipeline.event(now, Event::RunEnd);
        let later = now + ANSWER_WAIT;
        assert_eq!(pipeline.tick(later, Mode::PanelWakeWord), vec![Action::AnswerFinished, Action::ErrorTone]);
        assert!(pipeline.tick(later, Mode::PanelWakeWord).is_empty());
        assert!(pipeline.ready_for_wake_word());
    }

    #[test]
    fn choosing_after_questions_during_an_answer_keeps_only_a_question() {
        let now = Instant::now();
        for asks in [false, true] {
            let mut pipeline = conversing(now);
            answered(&mut pipeline, now, asks);
            pipeline.set_follow_up(now, FollowUp::Questions);
            assert_eq!(!pipeline.tick(now, Mode::PanelWakeWord).is_empty(), asks);
        }
    }

    #[test]
    fn a_stop_during_the_answer_or_while_listening_again_ends_the_whole_conversation() {
        let now = Instant::now();
        for listening_again in [false, true] {
            let mut pipeline = conversing(now);
            if listening_again {
                answered(&mut pipeline, now, false);
                pipeline.tick(now, Mode::PanelWakeWord);
                started(&mut pipeline, now);
                assert_eq!(pipeline.stop(now), vec![Action::Stop]);
            } else {
                started(&mut pipeline, now);
                pipeline.event(now, Event::SpeechEnd);
                pipeline.event(now, Event::IntentEnd { conversation_id: "c".into(), continue_conversation: true });
                pipeline.event(now, Event::TtsStreamStart);
                assert_eq!(pipeline.stop(now), vec![Action::Stop, Action::AnswerFinished]);
            }
            assert!(pipeline.tick(now + Duration::from_secs(1), Mode::PanelWakeWord).is_empty());
            assert!(pipeline.ready_for_wake_word());
        }
    }

    #[test]
    fn leaving_home_assistant_wake_word_mode_for_the_panel_stops_its_stream() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
        started(&mut pipeline, now);
        assert_eq!(pipeline.streaming_stage(), Some("wake"));
        assert_eq!(pipeline.tick(now, Mode::PanelWakeWord), vec![Action::Stop]);
        assert!(!pipeline.wants_microphone());
        assert!(pipeline.ready_for_wake_word());
        assert_eq!(pipeline.wake_word(now, Mode::PanelWakeWord), vec![speech_start("")]);
    }

    #[test]
    fn a_wake_run_starts_and_stays_only_while_the_stream_is_allowed_and_the_mode_is_not_followed_anew() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_wake_allowed(false);
        assert!(pipeline.tick(now, Mode::WakeWord).is_empty());
        assert!(pipeline.ready_for_wake_word());
        pipeline.set_wake_allowed(true);
        assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
        started(&mut pipeline, now);
        pipeline.set_wake_allowed(false);
        assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![Action::Stop]);
        assert!(!pipeline.wants_microphone());
    }

    #[test]
    fn a_panel_detection_is_accepted_in_the_home_assistant_mode_only_while_its_stream_is_not_allowed() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert!(pipeline.wake_word(now, Mode::WakeWord).is_empty());
        pipeline.set_wake_allowed(false);
        assert_eq!(pipeline.wake_word(now, Mode::WakeWord), vec![speech_start("")]);
    }

    #[test]
    fn a_speech_run_and_its_follow_up_survive_the_stream_being_withdrawn() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.tick(now, Mode::WakeWord);
        started(&mut pipeline, now);
        pipeline.event(now, Event::WakeWordEnd);
        pipeline.set_wake_allowed(false);
        assert!(pipeline.tick(now, Mode::WakeWord).is_empty());
        assert_eq!(pipeline.streaming_stage(), Some("speech"));
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c".into(), continue_conversation: true });
        pipeline.event(now, Event::RunEnd);
        assert!(pipeline.tick(now + Duration::from_secs(1), Mode::WakeWord).iter().any(|action| *action == speech_start("c")));
        assert!(pipeline.follow_up_run());
    }

    #[test]
    fn a_broken_wake_word_engine_is_counted_across_withdrawn_and_restored_streams() {
        let mut now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        for _ in 0..2 {
            assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
            now += START_TIMEOUT;
            pipeline.set_wake_allowed(false);
            pipeline.tick(now, Mode::WakeWord);
            now += Duration::from_secs(1);
            pipeline.set_wake_allowed(true);
            now += LONGEST_BACKOFF;
        }
        assert!(pipeline.wake_word_unavailable());
    }

    #[test]
    fn a_detection_while_a_listen_run_starts_is_dropped() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert_eq!(pipeline.listen(now, Mode::PanelWakeWord), vec![speech_start("")]);
        assert!(pipeline.wake_word(now, Mode::PanelWakeWord).is_empty());
        assert_eq!(pipeline.response(now, true), vec![Action::ErrorTone]);
        assert!(pipeline.ready_for_wake_word());
    }

    #[test]
    fn a_run_start_before_the_response_counts() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        assert_eq!(pipeline.event(now, Event::RunStart), vec![Action::WakeDisplay, Action::Cue]);
        assert!(pipeline.response(now, false).is_empty());
        assert!(pipeline.tick(now + START_TIMEOUT, Mode::Button).is_empty());
        assert!(pipeline.streaming());
        assert!(pipeline.event(now, Event::Error { code: "stt-stream-failed".into() }).contains(&Action::EndAudio));
    }

    #[test]
    fn an_answer_that_never_streams_is_given_up_after_five_seconds_with_the_error_tone() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::TtsEnd { has_audio: true });
        assert!(pipeline.event(now, Event::RunEnd).is_empty());
        assert!(pipeline.tick(now + ANSWER_WAIT - Duration::from_millis(1), Mode::WakeWord).is_empty());
        assert_eq!(pipeline.tick(now + ANSWER_WAIT, Mode::WakeWord), vec![Action::AnswerFinished, Action::ErrorTone, wake_word_start()]);
    }

    #[test]
    fn a_run_whose_answer_has_no_audio_is_finished_at_run_end() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::TtsEnd { has_audio: false });
        assert_eq!(pipeline.event(now, Event::RunEnd), vec![Action::AnswerFinished]);
    }

    #[test]
    fn an_error_after_speech_plays_the_error_tone_and_a_wake_word_timeout_does_not() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        assert_eq!(pipeline.event(now, Event::Error { code: "stt-no-text-recognized".into() }), vec![Action::ErrorTone]);
        pipeline.event(now, Event::RunEnd);
        pipeline.tick(now + NEXT_RUN, Mode::WakeWord);
        started(&mut pipeline, now);
        assert!(!pipeline.event(now, Event::Error { code: "duplicate_wake_up_detected".into() }).contains(&Action::ErrorTone));
    }

    #[test]
    fn editing_the_pipeline_restarts_the_wake_word_without_a_failure() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        for _ in 0..3 {
            pipeline.tick(now, Mode::WakeWord);
            started(&mut pipeline, now);
            pipeline.event(now, Event::Error { code: "wake_word_detection_aborted".into() });
            pipeline.event(now, Event::RunEnd);
            assert_eq!(pipeline.backoff(), NEXT_RUN);
        }
        assert!(!pipeline.wake_word_unavailable());
    }

    #[test]
    fn an_event_while_waiting_for_the_result_keeps_the_run_alive() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        let later = now + RESULT_TIMEOUT - Duration::from_secs(1);
        pipeline.event(later, Event::Other);
        assert!(pipeline.tick(now + RESULT_TIMEOUT, Mode::Button).is_empty());
        assert_eq!(pipeline.tick(later + RESULT_TIMEOUT, Mode::Button), vec![Action::Stop, Action::ErrorTone]);
    }

    #[test]
    fn a_wake_word_run_whose_end_is_lost_restarts_silently() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        started(&mut pipeline, now);
        pipeline.event(now, Event::Error { code: "wake_word_detection_aborted".into() });
        assert_eq!(pipeline.tick(now + RESULT_TIMEOUT, Mode::WakeWord), vec![Action::Stop]);
        assert_eq!(pipeline.backoff(), NEXT_RUN);
    }

    #[test]
    fn a_wake_word_start_is_stopped_when_the_mode_changes() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        assert_eq!(pipeline.tick(now, Mode::Button), vec![Action::Stop]);
        assert!(!pipeline.wants_microphone());
    }

    #[test]
    fn a_wake_word_engine_that_stops_at_once_backs_off_and_reports_it() {
        let mut now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        for _ in 0..2 {
            assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
            started(&mut pipeline, now);
            assert!(!pipeline.event(now, Event::Error { code: "no_wake_word".into() }).contains(&Action::ErrorTone));
            pipeline.event(now, Event::RunEnd);
            assert!(pipeline.backoff() > NEXT_RUN);
            now += pipeline.backoff();
        }
        assert!(pipeline.wake_word_unavailable());
    }

    #[test]
    fn a_follow_up_question_is_forgotten_when_the_mode_changes() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.tick(now, Mode::Button);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::RunEnd);
        assert!(pipeline.tick(now, Mode::Off).is_empty());
        assert!(pipeline.tick(now + NEXT_RUN, Mode::Button).is_empty());
    }

    #[test]
    fn a_slow_listen_run_does_not_count_against_the_wake_word() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::Button);
        pipeline.listen(now, Mode::Button);
        assert_eq!(pipeline.tick(now + START_TIMEOUT, Mode::Button), vec![Action::Stop, Action::ErrorTone]);
        pipeline.listen(now + START_TIMEOUT, Mode::Button);
        started(&mut pipeline, now + START_TIMEOUT);
        pipeline.event(now, Event::SpeechEnd);
        assert_eq!(pipeline.tick(now + START_TIMEOUT + RESULT_TIMEOUT, Mode::Button), vec![Action::Stop, Action::ErrorTone]);
        assert_eq!(pipeline.backoff(), NEXT_RUN);
        assert!(!pipeline.wake_word_unavailable());
    }

    #[test]
    fn a_wake_word_run_start_clears_the_unavailable_status_and_a_long_stream_the_backoff() {
        let mut now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        for _ in 0..2 {
            pipeline.tick(now, Mode::WakeWord);
            now += START_TIMEOUT;
            pipeline.tick(now, Mode::WakeWord);
            now += pipeline.backoff();
        }
        assert!(pipeline.wake_word_unavailable());
        assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
        started(&mut pipeline, now);
        assert!(!pipeline.wake_word_unavailable());
        assert!(pipeline.backoff() > NEXT_RUN);
        pipeline.tick(now + HEALTHY_STREAM, Mode::WakeWord);
        assert_eq!(pipeline.backoff(), NEXT_RUN);
    }

    #[test]
    fn a_withdrawn_stream_stops_in_the_same_tick_even_when_it_has_just_proved_healthy() {
        let mut now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        now += START_TIMEOUT;
        pipeline.tick(now, Mode::WakeWord);
        now += pipeline.backoff();
        assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
        started(&mut pipeline, now);
        pipeline.set_wake_allowed(false);
        assert_eq!(pipeline.tick(now + HEALTHY_STREAM, Mode::WakeWord), vec![Action::Stop]);
    }

    #[test]
    fn a_microphone_that_cannot_open_ends_a_listen_run_with_the_error_tone() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        assert_eq!(pipeline.microphone_failed(now), vec![Action::Stop, Action::ErrorTone]);
        assert!(pipeline.microphone_failed(now).is_empty());
    }

    #[test]
    fn changing_the_mode_forgets_the_backoff() {
        let mut now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        for _ in 0..3 {
            assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
            now += START_TIMEOUT;
            pipeline.tick(now, Mode::WakeWord);
            now += pipeline.backoff();
        }
        assert!(pipeline.wake_word_unavailable());
        pipeline.tick(now + START_TIMEOUT, Mode::Off);
        assert!(!pipeline.wake_word_unavailable());
        assert_eq!(pipeline.tick(now + START_TIMEOUT, Mode::WakeWord), vec![wake_word_start()]);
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
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::TtsEnd { has_audio: true });
        pipeline.event(now, Event::TtsStreamStart);
        pipeline.event(now, Event::RunEnd);
        assert!(pipeline.tick(now, Mode::Button).is_empty());
        pipeline.playback_finished(now, true);
        assert_eq!(pipeline.tick(now, Mode::Button), vec![speech_start("c1")]);
        assert!(pipeline.response(now, false).is_empty());
        assert_eq!(pipeline.event(now, Event::RunStart), vec![Action::WakeDisplay, Action::FollowUpCue]);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: false });
        pipeline.event(now, Event::RunEnd);
        assert!(pipeline.tick(now + NEXT_RUN, Mode::Button).is_empty());
        pipeline.listen(now + NEXT_RUN, Mode::Button);
        assert!(pipeline.response(now, false).is_empty());
        assert_eq!(pipeline.event(now, Event::RunStart), vec![Action::WakeDisplay, Action::Cue]);
    }

    #[test]
    fn turning_follow_up_off_ends_a_follow_up_run() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        assert!(pipeline.set_follow_up(now, FollowUp::Questions).is_empty());
        answered_with_a_question(&mut pipeline, now);
        assert_eq!(pipeline.tick(now, Mode::Button), vec![speech_start("c1")]);
        assert!(pipeline.follow_up_run() && pipeline.speech_starting());
        assert!(pipeline.response(now, false).is_empty());
        assert_eq!(pipeline.event(now, Event::RunStart), vec![Action::WakeDisplay, Action::FollowUpCue]);
        assert!(!pipeline.speech_starting());
        assert_eq!(pipeline.set_follow_up(now, FollowUp::Off), vec![Action::Stop]);
        assert!(!pipeline.wants_microphone() && !pipeline.follow_up_run());
        assert!(pipeline.event(now, Event::RunEnd).is_empty());
        assert!(pipeline.tick(now + NEXT_RUN, Mode::Button).is_empty());
    }

    #[test]
    fn turning_follow_up_off_keeps_a_pressed_run() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        assert!(pipeline.speech_starting() && !pipeline.follow_up_run());
        started(&mut pipeline, now);
        assert!(pipeline.set_follow_up(now, FollowUp::Off).is_empty());
        assert!(pipeline.wants_microphone());
    }

    fn answered_with_a_question(pipeline: &mut Pipeline, now: Instant) {
        started(pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::TtsEnd { has_audio: true });
        pipeline.event(now, Event::TtsStreamStart);
        pipeline.event(now, Event::RunEnd);
        pipeline.playback_finished(now, true);
    }

    #[test]
    fn a_stop_ends_a_listening_run_without_the_error_tone() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        assert_eq!(pipeline.stop(now), vec![Action::Stop]);
        assert!(!pipeline.wants_microphone() && !pipeline.in_conversation() && !pipeline.follow_up_run());
        assert!(pipeline.event(now, Event::RunEnd).is_empty());
        assert!(pipeline.tick(now + NEXT_RUN, Mode::Button).is_empty());
        assert!(pipeline.stop(now).is_empty());
    }

    #[test]
    fn a_stop_while_waiting_for_the_answer_ends_the_run_and_drops_a_question() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        assert!(pipeline.in_conversation());
        assert_eq!(pipeline.stop(now), vec![Action::Stop]);
        assert!(!pipeline.in_conversation());
        assert!(pipeline.event(now, Event::TtsEnd { has_audio: false }).is_empty());
        assert!(pipeline.tick(now + NEXT_RUN, Mode::Button).is_empty());
    }

    #[test]
    fn a_stop_while_the_answer_plays_ends_it_and_tells_home_assistant() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::TtsEnd { has_audio: true });
        pipeline.event(now, Event::TtsStreamStart);
        assert!(pipeline.answering());
        assert_eq!(pipeline.stop(now), vec![Action::Stop, Action::AnswerFinished]);
        assert!(!pipeline.answering());
        assert!(pipeline.event(now, Event::RunEnd).is_empty());
        assert!(pipeline.event(now, Event::TtsStreamStart).is_empty());
        assert!(!pipeline.answering());
        assert!(pipeline.tick(now + NEXT_RUN, Mode::Button).is_empty());
    }

    #[test]
    fn events_of_the_next_run_count_again_after_a_stop() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.stop(now);
        pipeline.listen(now + NEXT_RUN, Mode::Button);
        pipeline.response(now + NEXT_RUN, false);
        assert_eq!(pipeline.event(now + NEXT_RUN, Event::RunStart), vec![Action::WakeDisplay, Action::Cue]);
    }

    #[test]
    fn a_stop_after_the_run_ended_with_the_answer_still_playing_only_finishes_the_answer() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::TtsEnd { has_audio: true });
        pipeline.event(now, Event::TtsStreamStart);
        pipeline.event(now, Event::RunEnd);
        assert_eq!(pipeline.stop(now), vec![Action::AnswerFinished]);
        assert!(pipeline.tick(now + NEXT_RUN, Mode::Button).is_empty());
    }

    #[test]
    fn cancelling_a_follow_up_keeps_the_microphone_closed_once() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        answered_with_a_question(&mut pipeline, now);
        assert!(pipeline.cancel_follow_up());
        assert!(!pipeline.cancel_follow_up());
        for step in 1..40 {
            assert!(pipeline.tick(now + NEXT_RUN * step, Mode::Button).is_empty());
        }
        assert!(!pipeline.wants_microphone());
    }

    #[test]
    fn an_announcement_drops_a_pending_follow_up_and_opens_no_microphone() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        answered_with_a_question(&mut pipeline, now);
        assert!(pipeline.announce(now).is_empty());
        for step in 0..5 {
            assert!(pipeline.tick(now + NEXT_RUN * step, Mode::Button).is_empty());
        }
        pipeline.announcement_finished(now + NEXT_RUN * 5);
        for step in 5..12 {
            assert!(pipeline.tick(now + NEXT_RUN * step, Mode::Button).is_empty());
        }
        assert!(!pipeline.wants_microphone() && !pipeline.follow_up_run());
    }

    #[test]
    fn an_announcement_stops_a_running_run_and_ignores_its_late_events() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        assert!(pipeline.wants_microphone());
        assert_eq!(pipeline.announce(now), vec![Action::Stop]);
        assert!(!pipeline.wants_microphone() && !pipeline.in_conversation() && !pipeline.press_answered());
        for event in [
            Event::SpeechEnd,
            Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true },
            Event::TtsEnd { has_audio: true },
            Event::TtsStreamStart,
            Event::TtsStreamEnd,
            Event::RunEnd,
        ] {
            assert!(pipeline.event(now, event).is_empty());
        }
        let later = now + Duration::from_secs(10);
        assert!(pipeline.tick(later, Mode::Button).is_empty());
        pipeline.announcement_finished(later);
        assert!(pipeline.tick(later + NEXT_RUN, Mode::Button).is_empty());
        assert!(!pipeline.answering() && !pipeline.wants_microphone());
    }

    #[test]
    fn an_announcement_cuts_an_answer_without_a_finished_message_or_tone() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::TtsEnd { has_audio: true });
        assert!(pipeline.answering());
        assert_eq!(pipeline.announce(now), vec![Action::Stop]);
        assert!(!pipeline.answering());
        assert!(pipeline.tick(now + ANSWER_WAIT * 2, Mode::Button).is_empty());
    }

    #[test]
    fn nothing_listens_or_starts_during_an_announcement() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert!(pipeline.ready_for_wake_word());
        assert!(pipeline.announce(now).is_empty());
        assert!(pipeline.announcing() && !pipeline.ready_for_wake_word());
        assert!(pipeline.wake_word(now, Mode::PanelWakeWord).is_empty());
        assert!(pipeline.listen(now, Mode::Button).is_empty());
        assert!(pipeline.tick(now + Duration::from_secs(60), Mode::WakeWord).is_empty());
        let later = now + Duration::from_secs(61);
        pipeline.announcement_finished(later);
        assert!(!pipeline.announcing() && pipeline.ready_for_wake_word());
        assert!(pipeline.tick(later, Mode::WakeWord).is_empty());
        assert_eq!(pipeline.tick(later + NEXT_RUN, Mode::WakeWord), vec![wake_word_start()]);
        assert_eq!(pipeline.announce(later + NEXT_RUN), vec![Action::Stop]);
        assert!(!pipeline.wants_microphone());
        assert!(pipeline.response(later, false).is_empty());
        assert!(pipeline.event(later, Event::RunStart).is_empty());
        assert!(!pipeline.streaming());
    }

    #[test]
    fn without_follow_up_a_question_does_not_open_the_microphone_in_button_only() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        answered_with_a_question(&mut pipeline, now);
        for step in 0..5 {
            assert!(pipeline.tick(now + NEXT_RUN * step, Mode::Button).is_empty());
        }
        assert!(!pipeline.wants_microphone());
        assert!(!pipeline.in_conversation());
    }

    #[test]
    fn without_follow_up_a_question_returns_to_the_wake_word() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
        assert!(pipeline.response(now, false).is_empty());
        pipeline.event(now, Event::RunStart);
        pipeline.event(now, Event::WakeWordEnd);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::TtsEnd { has_audio: true });
        pipeline.event(now, Event::TtsStreamStart);
        pipeline.event(now, Event::RunEnd);
        pipeline.playback_finished(now, true);
        assert!(pipeline.tick(now, Mode::WakeWord).is_empty());
        assert_eq!(pipeline.tick(now + NEXT_RUN, Mode::WakeWord), vec![wake_word_start()]);
    }

    #[test]
    fn turning_follow_up_off_drops_a_pending_question() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::TtsEnd { has_audio: true });
        pipeline.event(now, Event::TtsStreamStart);
        pipeline.event(now, Event::RunEnd);
        pipeline.set_follow_up(now, FollowUp::Off);
        pipeline.playback_finished(now, true);
        pipeline.set_follow_up(now, FollowUp::Questions);
        assert!(pipeline.tick(now + NEXT_RUN, Mode::Button).is_empty());
        assert!(!pipeline.wants_microphone());
    }

    #[test]
    fn failing_runs_back_off_up_to_five_minutes_and_a_wake_word_resets_it() {
        let mut now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        let mut delays = Vec::new();
        for _ in 0..10 {
            assert_eq!(pipeline.tick(now, Mode::WakeWord), vec![wake_word_start()]);
            started(&mut pipeline, now);
            pipeline.event(now, Event::Error { code: "wake-provider-missing".into() });
            pipeline.event(now, Event::RunEnd);
            delays.push(pipeline.backoff().as_secs());
            now += pipeline.backoff();
            assert!(pipeline.tick(now - Duration::from_millis(1), Mode::WakeWord).is_empty());
        }
        assert_eq!(delays, vec![2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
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
        assert_eq!(pipeline.tick(now + SPEECH_LIMIT, Mode::Button), vec![Action::EndAudio, Action::Thinking]);
        let waiting = now + SPEECH_LIMIT;
        assert_eq!(pipeline.tick(waiting + RESULT_TIMEOUT, Mode::Button), vec![Action::Stop, Action::ErrorTone]);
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

    fn listening_run(now: Instant) -> Pipeline {
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        started(&mut pipeline, now);
        pipeline
    }

    #[test]
    fn the_deadline_counts_from_the_first_unmuted_block() {
        let now = Instant::now();
        let mut pipeline = listening_run(now);
        assert!(pipeline.tick(now + Duration::from_secs(10), Mode::Button).is_empty());
        let open = now + Duration::from_secs(10);
        pipeline.listening(open);
        pipeline.listening(open + Duration::from_secs(1));
        assert!(pipeline.tick(open + OPEN_MICROPHONE - Duration::from_millis(1), Mode::Button).is_empty());
        assert_eq!(pipeline.tick(open + OPEN_MICROPHONE, Mode::Button), vec![Action::CheckSpeech]);
        assert!(pipeline.tick(open + OPEN_MICROPHONE + Duration::from_secs(1), Mode::Button).is_empty());
    }

    #[test]
    fn a_run_nobody_spoke_in_is_aborted_with_the_error_tone() {
        let now = Instant::now();
        let mut pipeline = listening_run(now);
        pipeline.listening(now);
        assert_eq!(pipeline.tick(now + OPEN_MICROPHONE, Mode::Button), vec![Action::CheckSpeech]);
        assert_eq!(pipeline.speech_checked(now + OPEN_MICROPHONE, None), vec![Action::Stop, Action::ErrorTone]);
        assert!(!pipeline.busy());
        assert!(pipeline.event(now + OPEN_MICROPHONE, Event::RunEnd).is_empty());
        assert_eq!(pipeline.backoff(), NEXT_RUN);
    }

    #[test]
    fn a_short_word_only_the_panel_heard_ends_the_stream_at_the_deadline() {
        let now = Instant::now();
        let mut pipeline = listening_run(now);
        pipeline.listening(now);
        let deadline = now + OPEN_MICROPHONE;
        assert_eq!(pipeline.tick(deadline, Mode::Button), vec![Action::CheckSpeech]);
        assert!(pipeline.speech_checked(deadline, Some(now + Duration::from_secs(1))).is_empty());
        assert_eq!(pipeline.tick(deadline, Mode::Button), vec![Action::EndAudio, Action::Thinking]);
        assert!(!pipeline.streaming());
        assert!(pipeline.busy());
    }

    #[test]
    fn speech_that_starts_just_before_the_deadline_is_not_cut() {
        let now = Instant::now();
        let mut pipeline = listening_run(now);
        pipeline.listening(now);
        let deadline = now + OPEN_MICROPHONE;
        assert_eq!(pipeline.tick(deadline, Mode::Button), vec![Action::CheckSpeech]);
        assert!(pipeline.speech_checked(deadline, Some(deadline - Duration::from_millis(200))).is_empty());
        let mut at = deadline;
        while at < deadline + Duration::from_secs(2) {
            pipeline.speech_on_the_panel(at);
            assert!(pipeline.tick(at, Mode::Button).is_empty());
            at += Duration::from_millis(32);
        }
        let last = at - Duration::from_millis(32);
        assert!(pipeline.tick(last + TRAILING_QUIET - Duration::from_millis(1), Mode::Button).is_empty());
        assert!(pipeline.streaming());
        assert_eq!(pipeline.tick(last + TRAILING_QUIET, Mode::Button), vec![Action::EndAudio, Action::Thinking]);
    }

    #[test]
    fn late_speech_is_handed_to_home_assistant_once_it_reports_it() {
        let now = Instant::now();
        let mut pipeline = listening_run(now);
        pipeline.listening(now);
        let deadline = now + OPEN_MICROPHONE;
        assert_eq!(pipeline.tick(deadline, Mode::Button), vec![Action::CheckSpeech]);
        assert!(pipeline.speech_checked(deadline, Some(deadline - Duration::from_millis(400))).is_empty());
        assert!(pipeline.event(deadline, Event::SpeechStart).is_empty());
        assert!(!pipeline.listening(deadline));
        assert!(pipeline.tick(deadline + Duration::from_secs(10), Mode::Button).is_empty());
        assert!(pipeline.streaming());
        assert_eq!(pipeline.event(deadline, Event::SpeechEnd), vec![Action::EndAudio, Action::Thinking]);
    }

    #[test]
    fn speech_home_assistant_heard_is_left_to_its_end_of_speech() {
        let now = Instant::now();
        let mut pipeline = listening_run(now);
        pipeline.listening(now);
        assert!(pipeline.event(now, Event::SpeechStart).is_empty());
        assert!(pipeline.tick(now + OPEN_MICROPHONE, Mode::Button).is_empty());
        assert!(pipeline.tick(now + Duration::from_secs(20), Mode::Button).is_empty());
        assert!(pipeline.streaming());
        assert_eq!(pipeline.event(now, Event::SpeechEnd), vec![Action::EndAudio, Action::Thinking]);
    }

    #[test]
    fn an_end_of_speech_on_the_deadline_tick_wins() {
        let now = Instant::now();
        let mut pipeline = listening_run(now);
        pipeline.listening(now);
        assert_eq!(pipeline.event(now + OPEN_MICROPHONE, Event::SpeechEnd), vec![Action::EndAudio, Action::Thinking]);
        assert!(pipeline.tick(now + OPEN_MICROPHONE, Mode::Button).is_empty());
        assert!(pipeline.speech_checked(now + OPEN_MICROPHONE, None).is_empty());
        assert!(pipeline.busy());
    }

    #[test]
    fn a_wake_word_run_is_left_to_home_assistant_and_a_follow_up_is_guarded() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, FollowUp::Questions);
        pipeline.tick(now, Mode::WakeWord);
        started(&mut pipeline, now);
        assert_eq!(pipeline.event(now, Event::WakeWordEnd), vec![Action::WakeDisplay, Action::Cue]);
        pipeline.listening(now);
        assert!(pipeline.tick(now + Duration::from_secs(10), Mode::WakeWord).is_empty());
        assert!(pipeline.streaming());
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c".into(), continue_conversation: true });
        pipeline.event(now, Event::RunEnd);
        let later = now + Duration::from_secs(11);
        assert_eq!(pipeline.tick(later, Mode::WakeWord), vec![speech_start("c")]);
        started(&mut pipeline, later);
        pipeline.listening(later);
        assert_eq!(pipeline.tick(later + OPEN_MICROPHONE, Mode::WakeWord), vec![Action::CheckSpeech]);
    }

    #[test]
    fn a_refused_listen_run_plays_the_error_tone_at_once_without_a_backoff() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        assert_eq!(pipeline.response(now, true), vec![Action::ErrorTone]);
        assert!(!pipeline.busy());
        assert_eq!(pipeline.backoff(), NEXT_RUN);
        assert_eq!(pipeline.listen(now, Mode::Button), vec![speech_start("")]);
    }

    #[test]
    fn an_error_before_a_listen_run_starts_plays_the_error_tone_at_once() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        assert_eq!(pipeline.event(now, Event::Error { code: "stt-provider-missing".into() }), vec![Action::Stop, Action::ErrorTone]);
        assert!(!pipeline.busy());
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        assert!(pipeline.response(now, false).is_empty());
        assert_eq!(pipeline.event(now, Event::Error { code: "tts-not-supported".into() }), vec![Action::Stop, Action::ErrorTone]);
    }

    #[test]
    fn a_silent_error_or_one_from_an_interrupted_wake_word_run_does_not_end_a_starting_listen_run() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        assert!(pipeline.event(now, Event::Error { code: "wake_word_detection_aborted".into() }).is_empty());
        assert!(pipeline.awaiting_start());
        let mut pipeline = Pipeline::new(now);
        pipeline.tick(now, Mode::WakeWord);
        assert!(pipeline.event(now, Event::Error { code: "x".into() }).is_empty());
        started(&mut pipeline, now);
        pipeline.listen(now, Mode::WakeWord);
        assert!(pipeline.event(now, Event::Error { code: "x".into() }).is_empty());
        assert!(pipeline.awaiting_start());
    }

    #[test]
    fn a_press_is_answered_by_a_listen_run_or_its_answer_but_not_by_a_wake_word_run() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        assert!(!pipeline.press_answered());
        pipeline.tick(now, Mode::WakeWord);
        assert!(!pipeline.press_answered());
        assert!(pipeline.listen(now, Mode::WakeWord).is_empty());
        started(&mut pipeline, now);
        pipeline.event(now, Event::Error { code: "no_wake_word".into() });
        assert!(!pipeline.press_answered());
        pipeline.event(now, Event::RunEnd);
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        assert!(pipeline.press_answered());
        started(&mut pipeline, now);
        pipeline.event(now, Event::SpeechEnd);
        assert!(pipeline.press_answered());
        pipeline.event(now, Event::TtsStreamStart);
        pipeline.event(now, Event::RunEnd);
        assert!(pipeline.press_answered());
        pipeline.playback_finished(now, true);
        assert!(!pipeline.press_answered());
    }

    #[test]
    fn an_early_error_after_an_aborted_listen_run_waits_for_the_start_timeout() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        pipeline.listen(now, Mode::Button);
        assert_eq!(pipeline.tick(now + START_TIMEOUT, Mode::Button), vec![Action::Stop, Action::ErrorTone]);
        let later = now + START_TIMEOUT;
        pipeline.listen(later, Mode::Button);
        assert!(pipeline.event(later, Event::Error { code: "stt-stream-failed".into() }).is_empty());
        started(&mut pipeline, later);
        pipeline.event(later, Event::SpeechEnd);
        pipeline.event(later, Event::RunEnd);
        pipeline.listen(later, Mode::Button);
        assert_eq!(pipeline.event(later, Event::Error { code: "stt-provider-missing".into() }), vec![Action::Stop, Action::ErrorTone]);
    }

    #[test]
    fn a_pipeline_that_always_fails_early_gives_every_press_the_error_tone_at_once() {
        let now = Instant::now();
        let mut pipeline = Pipeline::new(now);
        for _ in 0..2 {
            assert_eq!(pipeline.listen(now, Mode::Button), vec![speech_start("")]);
            assert_eq!(pipeline.event(now, Event::Error { code: "stt-provider-missing".into() }), vec![Action::Stop, Action::ErrorTone]);
        }
    }

    #[test]
    fn a_late_error_after_a_no_speech_abort_plays_no_second_tone() {
        let now = Instant::now();
        let mut pipeline = listening_run(now);
        pipeline.listening(now);
        assert_eq!(pipeline.tick(now + OPEN_MICROPHONE, Mode::Button), vec![Action::CheckSpeech]);
        assert_eq!(pipeline.speech_checked(now + OPEN_MICROPHONE, None), vec![Action::Stop, Action::ErrorTone]);
        assert!(pipeline.event(now + OPEN_MICROPHONE, Event::Error { code: "stt-stream-failed".into() }).is_empty());
        assert!(pipeline.event(now + OPEN_MICROPHONE, Event::RunEnd).is_empty());
    }

    #[test]
    fn only_the_end_of_speech_starts_the_thinking_sound() {
        let now = Instant::now();
        let speaking = || {
            let mut pipeline = Pipeline::new(now);
            pipeline.listen(now, Mode::Button);
            started(&mut pipeline, now);
            pipeline
        };
        for event in [Event::Error { code: "stt-stream-failed".into() }, Event::RunEnd] {
            let actions = speaking().event(now, event);
            assert!(actions.contains(&Action::EndAudio) && !actions.contains(&Action::Thinking), "{actions:?}");
        }
        assert!(!speaking().speech_checked(now, None).contains(&Action::Thinking));
        assert!(!speaking().announce(now).contains(&Action::Thinking));
        assert!(!speaking().listen(now, Mode::Button).contains(&Action::Thinking));
        let mut pipeline = speaking();
        assert_eq!(pipeline.event(now, Event::SpeechEnd), vec![Action::EndAudio, Action::Thinking]);
        assert!(pipeline.event(now, Event::SpeechEnd).is_empty());
    }
}
