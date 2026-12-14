#![cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]

use std::time::Duration;

use serde_json::Value;

const THINKING_CHIP_AFTER: u64 = 4_000;
const THINKING_LONG_AFTER: u64 = 15_000;
const WORDS_FOR: u64 = 3_000;
const REFUSAL_CHIP_FOR: u64 = 2_000;
const HOLD_ANSWER: u64 = 500;
const HOLD_ANNOUNCEMENT: u64 = 500;
const HOLD_TIMER: u64 = 2_000;
const HOLD_ERROR: u64 = 2_500;
const HOLD_UNREACHABLE: u64 = 3_000;
const MAX_FILLER_BLOCKS: usize = 256;
const MAX_WORDS: usize = 256;
const ELLIPSIS: char = '\u{2026}';

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Microphone {
    Speech,
    Wake,
}

impl Microphone {
    fn from_key(key: &str) -> Option<Microphone> {
        match key {
            "speech" => Some(Microphone::Speech),
            "wake" => Some(Microphone::Wake),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    Idle,
    Waking,
    Listening,
    Thinking,
    Speaking,
    Announcing,
    Timer,
}

impl Phase {
    fn from_key(key: &str) -> Phase {
        match key {
            "waking" => Phase::Waking,
            "listening" => Phase::Listening,
            "thinking" => Phase::Thinking,
            "speaking" => Phase::Speaking,
            "announcing" => Phase::Announcing,
            "timer" => Phase::Timer,
            _ => Phase::Idle,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Finish {
    Ok,
    Stopped,
    NoSpeech,
    NotUnderstood,
    Unreachable,
    Failed,
    RefusedMicrophone,
    Muted,
    Off,
    Interrupted,
}

impl Finish {
    fn from_key(key: &str) -> Option<Finish> {
        match key {
            "ok" => Some(Finish::Ok),
            "stopped" => Some(Finish::Stopped),
            "no-speech" => Some(Finish::NoSpeech),
            "not-understood" => Some(Finish::NotUnderstood),
            "unreachable" => Some(Finish::Unreachable),
            "failed" => Some(Finish::Failed),
            "refused:microphone" => Some(Finish::RefusedMicrophone),
            "muted" => Some(Finish::Muted),
            "off" => Some(Finish::Off),
            "interrupted" => Some(Finish::Interrupted),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Outcome {
    pub run: u64,
    pub finish: Finish,
    pub ended_at: u64,
}

impl Outcome {
    fn from_value(value: &Value) -> Option<Outcome> {
        Some(Outcome {
            run: value.get("run")?.as_u64()?,
            finish: Finish::from_key(value.get("result")?.as_str()?)?,
            ended_at: value.get("ended_at")?.as_u64()?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    Busy,
    Muted,
    Off,
    NoSession,
}

impl Refusal {
    fn from_key(key: &str) -> Option<Refusal> {
        match key {
            "refused:busy" => Some(Refusal::Busy),
            "refused:muted" => Some(Refusal::Muted),
            "refused:off" => Some(Refusal::Off),
            "refused:no-session" => Some(Refusal::NoSession),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Line {
    pub microphone: Option<Microphone>,
    pub run: u64,
    pub follow_up: bool,
    pub phase: Phase,
    pub outcome: Option<Outcome>,
    pub badge: Option<u64>,
}

impl Line {
    fn from_value(value: &Value) -> Line {
        Line {
            microphone: value.get("microphone").and_then(Value::as_str).and_then(Microphone::from_key),
            run: value.get("run").and_then(Value::as_u64).unwrap_or(0),
            follow_up: value.get("follow_up").and_then(Value::as_bool).unwrap_or(false),
            phase: value.get("phase").and_then(Value::as_str).map_or(Phase::Idle, Phase::from_key),
            outcome: value.get("outcome").and_then(Outcome::from_value),
            badge: value.get("badge").and_then(Value::as_u64),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Message {
    Line(Line),
    Outcome(Outcome),
    Refused(Refusal, u64),
    Heard { run: u64, text: String },
    Level { run: u64, microphone: Option<u8>, speech: Option<u8>, at: u64 },
    Filler { run: u64, at: u64, until: u64, levels: Vec<u8> },
}

impl Message {
    pub fn parse(text: &str) -> Option<Message> {
        let value: Value = serde_json::from_str(text).ok()?;
        match value.get("type")?.as_str()? {
            "voice" => Some(Message::Line(Line::from_value(&value))),
            "voice_outcome" => Outcome::from_value(&value).map(Message::Outcome),
            "voice_refused" => Some(Message::Refused(Refusal::from_key(value.get("result")?.as_str()?)?, value.get("at")?.as_u64()?)),
            "voice_heard" => Some(Message::Heard { run: value.get("run")?.as_u64()?, text: kept_words(value.get("text")?.as_str()?) }),
            "voice_level" => Some(Message::Level {
                run: value.get("run")?.as_u64()?,
                microphone: value.get("in").and_then(level),
                speech: value.get("out").and_then(level),
                at: value.get("at")?.as_u64()?,
            }),
            "voice_filler" => Some(Message::Filler {
                run: value.get("run")?.as_u64()?,
                at: value.get("at")?.as_u64()?,
                until: value.get("until")?.as_u64()?,
                levels: value.get("levels")?.as_array()?.iter().take(MAX_FILLER_BLOCKS).map(level).collect::<Option<_>>()?,
            }),
            _ => None,
        }
    }
}

fn level(value: &Value) -> Option<u8> {
    value.as_u64().and_then(|level| u8::try_from(level).ok())
}

fn kept_words(text: &str) -> String {
    let count = text.chars().count();
    if count <= MAX_WORDS {
        return text.to_string();
    }
    text.chars().skip(count - MAX_WORDS + 1).fold(ELLIPSIS.to_string(), |mut cut, character| {
        cut.push(character);
        cut
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pose {
    Wake,
    Listening,
    Thinking,
    Speaking,
    Announcement,
    Timer,
    Error,
    Unreachable,
    MicrophoneOff,
    VoiceOff,
    Busy,
}

impl Pose {
    fn has_words(self) -> bool {
        matches!(self, Pose::Thinking | Pose::Speaking)
    }

    fn of_run(self) -> bool {
        matches!(self, Pose::Wake | Pose::Listening | Pose::Thinking | Pose::Speaking)
    }

    fn chip(self) -> Option<Chip> {
        match self {
            Pose::Announcement => Some(Chip::Announcement),
            Pose::Timer => Some(Chip::Timer),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chip {
    Listening,
    ListeningAgain,
    Thinking,
    ThinkingLong,
    Announcement,
    Timer,
    NoSpeech,
    NotUnderstood,
    Failed,
    Unreachable,
    MicrophoneOff,
    MicrophoneFailed,
    VoiceOff,
    Busy,
}

impl Chip {
    pub fn listens(self) -> bool {
        matches!(self, Chip::Listening | Chip::ListeningAgain)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Badge {
    pub id: Option<u64>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Look {
    pub pose: Pose,
    pub chip: Option<Chip>,
    pub words: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Overlay {
    pub look: Option<Look>,
    pub badge: Option<Badge>,
    pub listening_run: Option<u64>,
}

impl Overlay {
    pub const NONE: Overlay = Overlay { look: None, badge: None, listening_run: None };

    pub fn over_clock(&self) -> Overlay {
        Overlay { look: None, listening_run: None, ..self.clone() }
    }
}

#[derive(Clone, Copy, Debug)]
struct Hold {
    run: u64,
    pose: Pose,
    chip: Option<Chip>,
    until: u64,
}

#[derive(Clone, Copy, Debug)]
struct Cover {
    chip: Chip,
    until: u64,
}

#[derive(Clone, Debug)]
struct Words {
    text: String,
    until: u64,
}

#[derive(Default, Debug)]
pub struct Voice {
    line: Option<Line>,
    last_pose: Option<(u64, Pose)>,
    hold: Option<Hold>,
    cover: Option<Cover>,
    words: Option<Words>,
    thinking_since: Option<u64>,
    seen_outcome: Option<(u64, u64)>,
    resolved_run: Option<u64>,
    released: bool,
    dismissed: bool,
    stop_sent: bool,
}

fn pose_of(line: &Line) -> Option<Pose> {
    match line.phase {
        Phase::Announcing => Some(Pose::Announcement),
        Phase::Speaking => Some(Pose::Speaking),
        Phase::Timer => Some(Pose::Timer),
        Phase::Thinking => Some(Pose::Thinking),
        Phase::Listening => Some(Pose::Listening),
        Phase::Waking => Some(Pose::Wake),
        Phase::Idle => (line.microphone == Some(Microphone::Speech)).then_some(Pose::Wake),
    }
}

fn announced_span(pose: Pose) -> Option<u64> {
    match pose {
        Pose::Announcement => Some(HOLD_ANNOUNCEMENT),
        Pose::Timer => Some(HOLD_TIMER),
        _ => None,
    }
}

fn refusal_look(refusal: Refusal) -> (Pose, Chip, u64) {
    match refusal {
        Refusal::Busy => (Pose::Busy, Chip::Busy, HOLD_ERROR),
        Refusal::Muted => (Pose::MicrophoneOff, Chip::MicrophoneOff, HOLD_ERROR),
        Refusal::Off => (Pose::VoiceOff, Chip::VoiceOff, HOLD_ERROR),
        Refusal::NoSession => (Pose::Unreachable, Chip::Unreachable, HOLD_UNREACHABLE),
    }
}

fn outcome_look(finish: Finish) -> Option<(Pose, Chip, u64)> {
    match finish {
        Finish::NoSpeech => Some((Pose::Error, Chip::NoSpeech, HOLD_ERROR)),
        Finish::NotUnderstood => Some((Pose::Error, Chip::NotUnderstood, HOLD_ERROR)),
        Finish::Failed => Some((Pose::Error, Chip::Failed, HOLD_ERROR)),
        Finish::Unreachable => Some((Pose::Unreachable, Chip::Unreachable, HOLD_UNREACHABLE)),
        Finish::RefusedMicrophone => Some((Pose::MicrophoneOff, Chip::MicrophoneFailed, HOLD_ERROR)),
        Finish::Muted => Some((Pose::MicrophoneOff, Chip::MicrophoneOff, HOLD_ERROR)),
        Finish::Off => Some((Pose::VoiceOff, Chip::VoiceOff, HOLD_ERROR)),
        Finish::Ok | Finish::Stopped | Finish::Interrupted => None,
    }
}

impl Voice {
    pub fn reset(&mut self) {
        *self = Voice::default();
    }

    pub fn apply(&mut self, message: Message, now: u64, awake: bool) {
        match message {
            Message::Line(line) => self.line(line, now),
            Message::Outcome(outcome) => {
                let ending = if self.line.is_some_and(|line| pose_of(&line).is_none()) { self.held(now) } else { None };
                self.outcome(outcome, ending, now);
                if self.line.is_some_and(|line| self.ringing(line.phase)) {
                    self.hold = None;
                }
            }
            Message::Refused(refusal, at) => self.refused(refusal, at, now, awake),
            Message::Heard { run, text } => self.heard(run, text, now),
            Message::Level { .. } | Message::Filler { .. } => {}
        }
    }

    fn line(&mut self, line: Line, now: u64) {
        let before = self.line;
        let before_pose = before.as_ref().and_then(pose_of);
        let pose = pose_of(&line);
        let new_run = before.is_none_or(|before| before.run != line.run);
        let announced = matches!(line.phase, Phase::Announcing | Phase::Timer);
        if self.hold.is_some_and(|hold| hold.run != line.run) {
            self.hold = None;
        }
        if new_run || line.microphone == Some(Microphone::Speech) {
            self.words = None;
        }
        let appears = pose.is_some() && before_pose.is_none();
        let starts = appears || pose.is_some() && (new_run || before.is_some_and(|before| before.phase != line.phase));
        if new_run || appears || announced && starts {
            self.cover = None;
        }
        if new_run || announced && starts {
            self.dismissed = false;
            self.stop_sent = false;
        }
        if announced && starts {
            self.words = None;
        }
        if pose == Some(Pose::Thinking) {
            if before_pose != Some(Pose::Thinking) || new_run {
                self.thinking_since = Some(now);
            }
        } else {
            self.thinking_since = None;
        }
        if let Some(outcome) = line.outcome {
            let ending = if pose.is_none() { before_pose.or_else(|| self.held(now)) } else { None };
            self.outcome(outcome, ending, now);
        }
        if self.ringing(line.phase) {
            self.hold = None;
        }
        if starts {
            self.released = false;
        }
        if pose.is_none() && self.hold.is_none() && !self.released {
            self.hold = self.implicit_hold(before_pose, &line, now);
        }
        if let Some(pose) = pose {
            self.last_pose = Some((line.run, pose));
        }
        self.line = Some(line);
    }

    fn ringing(&self, phase: Phase) -> bool {
        match phase {
            Phase::Timer => true,
            Phase::Announcing => self.hold.is_none_or(|hold| hold.chip != Some(Chip::Failed)),
            _ => false,
        }
    }

    fn implicit_hold(&self, before: Option<Pose>, line: &Line, now: u64) -> Option<Hold> {
        let pose = before?;
        let span = match announced_span(pose) {
            Some(span) => span,
            None if pose.of_run() && self.resolved_run != Some(line.run) => HOLD_ANSWER,
            None => return None,
        };
        Some(Hold { run: line.run, pose, chip: None, until: now + span })
    }

    fn held(&self, now: u64) -> Option<Pose> {
        self.hold.filter(|hold| now < hold.until).map(|hold| hold.pose)
    }

    fn outcome(&mut self, outcome: Outcome, ending: Option<Pose>, now: u64) {
        let key = (outcome.run, outcome.ended_at);
        if self.seen_outcome == Some(key) {
            return;
        }
        self.seen_outcome = Some(key);
        self.resolved_run = Some(outcome.run);
        let (pose, chip, span) = match (outcome.finish, outcome_look(outcome.finish)) {
            (Finish::Stopped, _) => {
                self.hold = None;
                self.released = true;
                return;
            }
            (Finish::Ok, _) => {
                let Some((_, last)) = self.last_pose.filter(|(run, _)| *run == outcome.run) else {
                    return;
                };
                match ending.and_then(|pose| Some((pose, announced_span(pose)?))) {
                    Some((pose, span)) => {
                        self.released = true;
                        self.hold = None;
                        (pose, None, span)
                    }
                    None if last.of_run() => (last, None, HOLD_ANSWER),
                    None => return,
                }
            }
            (_, Some((pose, chip, span))) => (pose, Some(chip), span),
            (_, None) => return,
        };
        let until = (outcome.ended_at + span).min(now + span);
        if until > now {
            self.hold = Some(Hold { run: outcome.run, pose, chip, until });
        } else if self.hold.is_some_and(|hold| hold.run == outcome.run && hold.chip.is_none()) {
            self.hold = None;
        }
    }

    fn refused(&mut self, refusal: Refusal, at: u64, now: u64, awake: bool) {
        if !awake || self.line.is_none() {
            return;
        }
        let (pose, chip, span) = refusal_look(refusal);
        if self.showing(now) {
            let until = (at + REFUSAL_CHIP_FOR).min(now + REFUSAL_CHIP_FOR);
            if until > now {
                self.cover = Some(Cover { chip, until });
                self.words = None;
            }
        } else {
            let until = (at + span).min(now + span);
            if until > now {
                if self.line.is_some_and(|line| pose_of(&line).is_none()) {
                    self.dismissed = false;
                }
                self.hold = Some(Hold { run: self.line.map_or(0, |line| line.run), pose, chip: Some(chip), until });
            }
        }
    }

    fn heard(&mut self, run: u64, text: String, now: u64) {
        let Some(line) = &self.line else {
            return;
        };
        if line.run != run || line.microphone == Some(Microphone::Speech) || text.is_empty() {
            return;
        }
        self.words = Some(Words { text, until: now + WORDS_FOR });
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn tap(&mut self, now: u64) -> Option<u64> {
        if self.dismissed || !self.showing(now) {
            return None;
        }
        let run = self.line?.run;
        self.dismissed = true;
        self.released = true;
        self.hold = None;
        self.cover = None;
        self.words = None;
        (!std::mem::replace(&mut self.stop_sent, true)).then_some(run)
    }

    fn hidden(&self) -> bool {
        self.dismissed && self.line.is_some_and(|line| line.microphone != Some(Microphone::Speech))
    }

    fn showing(&self, now: u64) -> bool {
        let live = self.line.as_ref().is_some_and(|line| pose_of(line).is_some());
        !self.hidden() && (live || self.hold.is_some_and(|hold| now < hold.until))
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn run(&self) -> Option<u64> {
        self.line.map(|line| line.run)
    }

    pub fn shows(&self, now: u64) -> bool {
        self.showing(now)
    }

    fn visible_words(&self, pose: Pose, now: u64) -> Option<&str> {
        self.words.as_ref().filter(|words| now < words.until && pose.has_words()).map(|words| words.text.as_str())
    }

    fn thinking_chip(&self, now: u64) -> Option<Chip> {
        match now.saturating_sub(self.thinking_since?) {
            elapsed if elapsed >= THINKING_LONG_AFTER => Some(Chip::ThinkingLong),
            elapsed if elapsed >= THINKING_CHIP_AFTER => Some(Chip::Thinking),
            _ => None,
        }
    }

    pub fn look(&self, now: u64) -> Option<Look> {
        let line = self.line.as_ref().filter(|_| !self.hidden())?;
        let (pose, held_chip) = match pose_of(line) {
            Some(pose) => (pose, None),
            None => {
                let hold = self.hold.filter(|hold| now < hold.until)?;
                (hold.pose, hold.chip)
            }
        };
        let words = self.visible_words(pose, now).map(str::to_string);
        let chip = if line.microphone == Some(Microphone::Speech) {
            Some(if line.follow_up { Chip::ListeningAgain } else { Chip::Listening })
        } else if let Some(cover) = self.cover.filter(|cover| now < cover.until) {
            Some(cover.chip)
        } else if words.is_some() {
            None
        } else if pose == Pose::Thinking {
            self.thinking_chip(now)
        } else {
            held_chip.or(pose.chip())
        };
        let words = words.filter(|_| chip.is_none_or(|chip| !chip.listens()));
        Some(Look { pose, chip, words })
    }

    pub fn overlay(&self, now: u64) -> Overlay {
        let look = self.look(now);
        let listening_run = look.as_ref().and_then(|look| look.chip).filter(|chip| chip.listens()).and(self.line.map(|line| line.run));
        let badge = self.line.filter(|line| line.microphone == Some(Microphone::Wake)).map(|line| Badge { id: line.badge });
        Overlay { look, badge, listening_run }
    }

    pub fn next_change(&self, now: u64) -> Option<Duration> {
        let thinking = self.thinking_since.into_iter().flat_map(|since| [since + THINKING_CHIP_AFTER, since + THINKING_LONG_AFTER]);
        let due = [self.hold.map(|hold| hold.until), self.cover.map(|cover| cover.until), self.words.as_ref().map(|words| words.until)]
            .into_iter()
            .flatten()
            .chain(thinking)
            .filter(|at| *at > now)
            .min()?;
        Some(Duration::from_millis(due - now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEECH: Option<Microphone> = Some(Microphone::Speech);
    const NOW: u64 = 100_000;

    fn line(phase: Phase, microphone: Option<Microphone>, run: u64) -> Line {
        Line { phase, microphone, run, ..Line::default() }
    }

    fn outcome(run: u64, finish: Finish, ended_at: u64) -> Outcome {
        Outcome { run, finish, ended_at }
    }

    fn voice(lines: &[Line]) -> Voice {
        let mut voice = Voice::default();
        for line in lines {
            voice.apply(Message::Line(*line), NOW, true);
        }
        voice
    }

    fn pose(voice: &Voice, now: u64) -> Option<Pose> {
        voice.look(now).map(|look| look.pose)
    }

    fn chip(voice: &Voice, now: u64) -> Option<Chip> {
        voice.look(now).and_then(|look| look.chip)
    }

    fn words(voice: &Voice, now: u64) -> Option<String> {
        voice.look(now).and_then(|look| look.words)
    }

    #[test]
    fn reads_the_voice_line_and_the_events() {
        let text = r#"{"type":"voice","mode":"button","muted":false,"microphone":"speech","run":12,"follow_up":true,"phase":"listening","outcome":{"run":11,"result":"ok","ended_at":812345}}"#;
        let Some(Message::Line(parsed)) = Message::parse(text) else {
            panic!("a voice line");
        };
        assert_eq!(parsed.microphone, SPEECH);
        assert_eq!((parsed.run, parsed.follow_up, parsed.phase, parsed.badge), (12, true, Phase::Listening, None));
        assert_eq!(parsed.outcome, Some(outcome(11, Finish::Ok, 812345)));
        let idle = r#"{"type":"voice","microphone":null,"run":0,"follow_up":false,"phase":"idle","outcome":null,"badge":7}"#;
        assert_eq!(Message::parse(idle), Some(Message::Line(Line { badge: Some(7), ..Line::default() })));
        assert_eq!(
            Message::parse(r#"{"type":"voice_outcome","run":3,"result":"no-speech","ended_at":9}"#),
            Some(Message::Outcome(outcome(3, Finish::NoSpeech, 9)))
        );
        assert_eq!(
            Message::parse(r#"{"type":"voice_refused","result":"refused:no-session","at":812345}"#),
            Some(Message::Refused(Refusal::NoSession, 812345))
        );
        assert_eq!(
            Message::parse(r#"{"type":"voice_heard","run":12,"text":"Turn on the light"}"#),
            Some(Message::Heard { run: 12, text: "Turn on the light".into() })
        );
        assert_eq!(
            Message::parse(r#"{"type":"voice_level","run":12,"in":143,"out":null,"at":1}"#),
            Some(Message::Level { run: 12, microphone: Some(143), speech: None, at: 1 })
        );
        assert_eq!(
            Message::parse(r#"{"type":"voice_filler","run":12,"at":1,"until":2,"levels":[1,255]}"#),
            Some(Message::Filler { run: 12, at: 1, until: 2, levels: vec![1, 255] })
        );
        assert_eq!(Message::parse(r#"{"type":"voice_filler","run":12,"at":1,"until":2,"levels":[256]}"#), None);
        assert_eq!(Message::parse(r#"{"type":"state"}"#), None);
        assert_eq!(Message::parse(r#"{"type":"voice_outcome","run":3,"result":"mystery","ended_at":9}"#), None);
        assert_eq!(Message::parse("not json"), None);
    }

    #[test]
    fn a_long_heard_text_keeps_its_end() {
        let long = format!("start {}", "word ".repeat(80));
        let Some(Message::Heard { text, .. }) = Message::parse(&format!(r#"{{"type":"voice_heard","run":1,"text":"{long}"}}"#)) else {
            panic!("heard");
        };
        assert_eq!(text.chars().count(), MAX_WORDS);
        assert!(text.starts_with(ELLIPSIS) && text.ends_with("word "));
    }

    #[test]
    fn the_listening_chip_follows_the_microphone_alone() {
        let mut voice = voice(&[line(Phase::Waking, SPEECH, 5)]);
        assert_eq!((pose(&voice, NOW), chip(&voice, NOW)), (Some(Pose::Wake), Some(Chip::Listening)));
        voice.apply(Message::Line(line(Phase::Listening, SPEECH, 5)), NOW, true);
        assert_eq!((pose(&voice, NOW), chip(&voice, NOW)), (Some(Pose::Listening), Some(Chip::Listening)));
        voice.apply(Message::Line(line(Phase::Speaking, SPEECH, 5)), NOW, true);
        assert_eq!((pose(&voice, NOW), chip(&voice, NOW)), (Some(Pose::Speaking), Some(Chip::Listening)));
        voice.apply(Message::Line(line(Phase::Idle, SPEECH, 5)), NOW, true);
        assert_eq!((pose(&voice, NOW), chip(&voice, NOW)), (Some(Pose::Wake), Some(Chip::Listening)));
        voice.apply(Message::Line(line(Phase::Thinking, None, 5)), NOW, true);
        assert_eq!((pose(&voice, NOW), chip(&voice, NOW)), (Some(Pose::Thinking), None));
        let follow = Line { follow_up: true, ..line(Phase::Waking, SPEECH, 6) };
        voice.apply(Message::Line(follow), NOW, true);
        assert_eq!(chip(&voice, NOW), Some(Chip::ListeningAgain));
        assert_eq!(voice.overlay(NOW).listening_run, Some(6));
    }

    #[test]
    fn only_the_speech_microphone_marks_a_listening_run() {
        assert_eq!(voice(&[line(Phase::Thinking, None, 5)]).overlay(NOW).listening_run, None);
        assert_eq!(voice(&[line(Phase::Idle, Some(Microphone::Wake), 5)]).overlay(NOW).look, None);
        assert_eq!(voice(&[line(Phase::Waking, SPEECH, 9)]).overlay(NOW).listening_run, Some(9));
    }

    #[test]
    fn the_badge_follows_the_wake_microphone_and_echoes_its_id() {
        let wake = Some(Microphone::Wake);
        assert_eq!(voice(&[line(Phase::Idle, wake, 0)]).overlay(NOW).badge, Some(Badge { id: None }));
        assert_eq!(voice(&[Line { badge: Some(4), ..line(Phase::Idle, wake, 0) }]).overlay(NOW).badge, Some(Badge { id: Some(4) }));
        assert_eq!(voice(&[line(Phase::Idle, None, 0)]).overlay(NOW).badge, None);
        assert_eq!(voice(&[line(Phase::Waking, SPEECH, 1)]).overlay(NOW).badge, None);
        let over_voice = voice(&[line(Phase::Speaking, wake, 1)]).overlay(NOW);
        assert!(over_voice.badge.is_some() && over_voice.look.is_some());
        assert!(over_voice.over_clock().look.is_none() && over_voice.over_clock().badge.is_some());
    }

    #[test]
    fn a_run_shows_each_phase_and_nothing_when_idle() {
        let mut voice = voice(&[line(Phase::Idle, None, 0)]);
        assert_eq!(pose(&voice, NOW), None);
        assert!(!voice.shows(NOW));
        for (phase, expected) in [
            (Phase::Thinking, Pose::Thinking),
            (Phase::Speaking, Pose::Speaking),
            (Phase::Announcing, Pose::Announcement),
            (Phase::Timer, Pose::Timer),
        ] {
            voice.apply(Message::Line(line(phase, None, 3)), NOW, true);
            assert_eq!(pose(&voice, NOW), Some(expected));
            assert!(voice.shows(NOW));
        }
    }

    #[test]
    fn announcement_and_timer_carry_their_chips() {
        let announcing = voice(&[line(Phase::Announcing, None, 3)]);
        assert_eq!(chip(&announcing, NOW), Some(Chip::Announcement));
        let timer = voice(&[line(Phase::Timer, None, 3)]);
        assert_eq!(chip(&timer, NOW), Some(Chip::Timer));
        assert_eq!(chip(&voice(&[line(Phase::Speaking, None, 3)]), NOW), None);
    }

    #[test]
    fn thinking_says_one_moment_after_four_seconds_and_still_working_after_fifteen() {
        let voice = voice(&[line(Phase::Thinking, None, 3)]);
        assert_eq!(chip(&voice, NOW + 3_999), None);
        assert_eq!(chip(&voice, NOW + 4_000), Some(Chip::Thinking));
        assert_eq!(chip(&voice, NOW + 14_999), Some(Chip::Thinking));
        assert_eq!(chip(&voice, NOW + 15_000), Some(Chip::ThinkingLong));
        assert_eq!(voice.next_change(NOW), Some(Duration::from_millis(4_000)));
        assert_eq!(voice.next_change(NOW + 4_000), Some(Duration::from_millis(11_000)));
        assert_eq!(voice.next_change(NOW + 15_000), None);
    }

    #[test]
    fn words_show_for_three_seconds_and_hold_the_thinking_chips_back() {
        let mut voice = voice(&[line(Phase::Thinking, None, 3)]);
        voice.apply(Message::Heard { run: 3, text: "Turn on the light".into() }, NOW + 3_500, true);
        assert_eq!(words(&voice, NOW + 3_500).as_deref(), Some("Turn on the light"));
        assert_eq!(chip(&voice, NOW + 5_000), None);
        assert_eq!(words(&voice, NOW + 6_499).as_deref(), Some("Turn on the light"));
        assert_eq!((words(&voice, NOW + 6_500), chip(&voice, NOW + 6_500)), (None, Some(Chip::Thinking)));
        voice.apply(Message::Line(line(Phase::Speaking, None, 3)), NOW + 6_600, true);
        assert_eq!(words(&voice, NOW + 6_600), None);
    }

    #[test]
    fn words_show_during_speaking_until_their_time_is_up() {
        let mut voice = voice(&[line(Phase::Thinking, None, 3)]);
        voice.apply(Message::Heard { run: 3, text: "hello there".into() }, NOW + 200, true);
        voice.apply(Message::Line(line(Phase::Speaking, None, 3)), NOW + 700, true);
        assert_eq!(words(&voice, NOW + 701).as_deref(), Some("hello there"));
        assert_eq!(words(&voice, NOW + 3_200), None);
    }

    #[test]
    fn words_never_show_with_the_listening_chip_and_are_dropped_by_the_next_run() {
        let mut voice = voice(&[line(Phase::Thinking, None, 3)]);
        voice.apply(Message::Heard { run: 3, text: "hello".into() }, NOW, true);
        voice.apply(Message::Line(Line { follow_up: true, ..line(Phase::Waking, SPEECH, 4) }), NOW + 100, true);
        assert_eq!((words(&voice, NOW + 100), chip(&voice, NOW + 100)), (None, Some(Chip::ListeningAgain)));
        voice.apply(Message::Line(line(Phase::Thinking, None, 4)), NOW + 200, true);
        assert_eq!(words(&voice, NOW + 200), None);
        voice.apply(Message::Heard { run: 3, text: "old".into() }, NOW + 300, true);
        assert_eq!(words(&voice, NOW + 300), None);
        let mut listening = Voice::default();
        listening.apply(Message::Line(line(Phase::Listening, SPEECH, 4)), NOW, true);
        listening.apply(Message::Heard { run: 4, text: "early".into() }, NOW, true);
        listening.apply(Message::Line(line(Phase::Thinking, None, 4)), NOW + 10, true);
        assert_eq!(words(&listening, NOW + 10), None);
    }

    #[test]
    fn words_are_not_shown_in_error_poses_or_when_empty() {
        let mut voice = voice(&[line(Phase::Thinking, None, 3)]);
        voice.apply(Message::Heard { run: 3, text: String::new() }, NOW, true);
        assert_eq!(words(&voice, NOW), None);
        voice.apply(Message::Heard { run: 3, text: "hello".into() }, NOW, true);
        voice.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 50, true);
        voice.apply(Message::Outcome(outcome(3, Finish::NotUnderstood, NOW + 50)), NOW + 60, true);
        assert_eq!((pose(&voice, NOW + 60), words(&voice, NOW + 60)), (Some(Pose::Error), None));
    }

    #[test]
    fn an_answer_holds_half_a_second_then_leaves() {
        let mut voice = voice(&[line(Phase::Speaking, None, 3)]);
        voice.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 1_000, true);
        voice.apply(Message::Outcome(outcome(3, Finish::Ok, NOW + 1_000)), NOW + 1_005, true);
        assert_eq!((pose(&voice, NOW + 1_499), chip(&voice, NOW + 1_499)), (Some(Pose::Speaking), None));
        assert_eq!(pose(&voice, NOW + 1_500), None);
        assert_eq!(voice.next_change(NOW + 1_005), Some(Duration::from_millis(495)));
    }

    #[test]
    fn the_hold_counts_from_the_outcome_and_an_older_outcome_is_ignored() {
        let mut fresh = voice(&[line(Phase::Speaking, None, 3)]);
        fresh.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 100, true);
        fresh.apply(Message::Outcome(outcome(3, Finish::Ok, NOW)), NOW + 100, true);
        assert_eq!(pose(&fresh, NOW + 499), Some(Pose::Speaking));
        assert_eq!(pose(&fresh, NOW + 500), None);
        let mut stale = voice(&[line(Phase::Idle, None, 3)]);
        stale.apply(Message::Outcome(outcome(3, Finish::Failed, NOW - 2_501)), NOW, true);
        assert_eq!(pose(&stale, NOW), None);
        stale.apply(Message::Outcome(outcome(3, Finish::Unreachable, NOW - 2_900)), NOW, true);
        assert_eq!((pose(&stale, NOW), chip(&stale, NOW)), (Some(Pose::Unreachable), Some(Chip::Unreachable)));
        assert_eq!(pose(&stale, NOW + 99), Some(Pose::Unreachable));
        assert_eq!(pose(&stale, NOW + 100), None);
    }

    #[test]
    fn every_outcome_has_its_pose_chip_and_hold() {
        let cases = [
            (Finish::NoSpeech, Pose::Error, Chip::NoSpeech, 2_500),
            (Finish::NotUnderstood, Pose::Error, Chip::NotUnderstood, 2_500),
            (Finish::Failed, Pose::Error, Chip::Failed, 2_500),
            (Finish::Unreachable, Pose::Unreachable, Chip::Unreachable, 3_000),
            (Finish::RefusedMicrophone, Pose::MicrophoneOff, Chip::MicrophoneFailed, 2_500),
            (Finish::Muted, Pose::MicrophoneOff, Chip::MicrophoneOff, 2_500),
            (Finish::Off, Pose::VoiceOff, Chip::VoiceOff, 2_500),
        ];
        for (finish, expected, expected_chip, hold) in cases {
            let mut voice = voice(&[line(Phase::Listening, SPEECH, 3), line(Phase::Idle, None, 3)]);
            voice.apply(Message::Outcome(outcome(3, finish, NOW)), NOW, true);
            assert_eq!((pose(&voice, NOW), chip(&voice, NOW)), (Some(expected), Some(expected_chip)), "{finish:?}");
            assert_eq!(pose(&voice, NOW + hold - 1), Some(expected), "{finish:?}");
            assert_eq!(pose(&voice, NOW + hold), None, "{finish:?}");
        }
    }

    #[test]
    fn stopped_leaves_at_once_and_interrupted_has_no_pose() {
        let mut voice = voice(&[line(Phase::Thinking, None, 3), line(Phase::Idle, None, 3)]);
        voice.apply(Message::Outcome(outcome(3, Finish::Stopped, NOW)), NOW, true);
        assert_eq!(pose(&voice, NOW), None);
        let mut interrupted = voice_with_run_over();
        interrupted.apply(Message::Outcome(outcome(3, Finish::Interrupted, NOW)), NOW, true);
        interrupted.apply(Message::Line(line(Phase::Announcing, None, 3)), NOW + 1, true);
        assert_eq!(pose(&interrupted, NOW + 1), Some(Pose::Announcement));
    }

    fn voice_with_run_over() -> Voice {
        voice(&[line(Phase::Thinking, None, 3)])
    }

    #[test]
    fn a_stopped_timer_or_announcement_leaves_at_once() {
        for phase in [Phase::Timer, Phase::Announcing] {
            let stopped = Line { outcome: Some(outcome(3, Finish::Stopped, NOW)), ..line(Phase::Idle, None, 3) };
            assert_eq!(pose(&voice(&[line(phase, None, 3), stopped]), NOW), None, "{phase:?}");
            let mut early = voice(&[line(phase, None, 3)]);
            early.apply(Message::Outcome(outcome(3, Finish::Stopped, NOW)), NOW, true);
            early.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 10, true);
            assert_eq!(pose(&early, NOW + 10), None, "{phase:?}");
        }
        let mut next = voice(&[line(Phase::Thinking, None, 3), line(Phase::Idle, None, 3)]);
        next.apply(Message::Outcome(outcome(3, Finish::Stopped, NOW)), NOW, true);
        next.apply(Message::Line(line(Phase::Timer, None, 3)), NOW + 100, true);
        next.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 200, true);
        assert_eq!(pose(&next, NOW + 2_199), Some(Pose::Timer));
        assert_eq!(pose(&next, NOW + 2_200), None);
    }

    #[test]
    fn an_ok_outcome_counts_a_timer_or_announcement_hold_from_its_end() {
        for (phase, shown, span) in [(Phase::Timer, Pose::Timer, 2_000), (Phase::Announcing, Pose::Announcement, 500)] {
            let ended = |at| Line { outcome: Some(outcome(3, Finish::Ok, at)), ..line(Phase::Idle, None, 3) };
            let held = voice(&[line(phase, None, 3), ended(NOW - 100)]);
            assert_eq!(pose(&held, NOW + span - 101), Some(shown));
            assert_eq!(pose(&held, NOW + span - 100), None);
            assert_eq!(pose(&voice(&[line(phase, None, 3), ended(NOW - span)]), NOW), None);
            let mut late = voice(&[line(phase, None, 3), line(Phase::Idle, None, 3)]);
            late.apply(Message::Outcome(outcome(3, Finish::Ok, NOW - span)), NOW, true);
            assert_eq!(pose(&late, NOW), None);
        }
    }

    #[test]
    fn an_outcome_that_arrives_as_a_timer_starts_leaves_the_timer_its_hold() {
        for finish in [Finish::Ok, Finish::Failed] {
            let ringing = Line { outcome: Some(outcome(3, finish, NOW)), ..line(Phase::Timer, None, 3) };
            let mut early = voice(&[line(Phase::Speaking, None, 3), line(Phase::Timer, None, 3)]);
            early.apply(Message::Outcome(outcome(3, finish, NOW)), NOW, true);
            for mut voice in [voice(&[line(Phase::Speaking, None, 3), ringing]), early] {
                voice.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 100, true);
                assert_eq!(pose(&voice, NOW + 2_099), Some(Pose::Timer), "{finish:?}");
                assert_eq!(pose(&voice, NOW + 2_100), None, "{finish:?}");
            }
        }
    }

    #[test]
    fn an_announcement_that_interrupts_a_run_still_holds_after_it() {
        let interrupted = Line { outcome: Some(outcome(3, Finish::Interrupted, NOW)), ..line(Phase::Announcing, None, 3) };
        let voice = voice(&[line(Phase::Thinking, None, 3), interrupted, line(Phase::Idle, None, 3)]);
        assert_eq!(pose(&voice, NOW + 499), Some(Pose::Announcement));
        assert_eq!(pose(&voice, NOW + 500), None);
    }

    #[test]
    fn a_timer_or_announcement_that_starts_drops_the_refusal_chip_of_before() {
        for (phase, label) in [(Phase::Timer, Chip::Timer), (Phase::Announcing, Chip::Announcement)] {
            for before in [&[line(Phase::Speaking, None, 3)][..], &[line(Phase::Speaking, None, 3), line(Phase::Idle, None, 3)]] {
                let mut voice = voice(before);
                voice.apply(Message::Refused(Refusal::Busy, NOW), NOW, true);
                voice.apply(Message::Line(line(phase, None, 3)), NOW + 100, true);
                assert_eq!(chip(&voice, NOW + 100), Some(label));
                voice.apply(Message::Refused(Refusal::Muted, NOW + 200), NOW + 200, true);
                voice.apply(Message::Line(line(phase, None, 3)), NOW + 300, true);
                assert_eq!(chip(&voice, NOW + 300), Some(Chip::MicrophoneOff));
            }
        }
    }

    #[test]
    fn a_new_run_or_a_phase_cancels_a_pending_exit() {
        let mut voice = voice(&[line(Phase::Speaking, None, 3), line(Phase::Idle, None, 3)]);
        voice.apply(Message::Outcome(outcome(3, Finish::Ok, NOW)), NOW + 5, true);
        assert_eq!(pose(&voice, NOW + 10), Some(Pose::Speaking));
        voice.apply(Message::Line(Line { follow_up: true, ..line(Phase::Waking, SPEECH, 4) }), NOW + 200, true);
        assert_eq!((pose(&voice, NOW + 200), chip(&voice, NOW + 200)), (Some(Pose::Wake), Some(Chip::ListeningAgain)));
        voice.apply(Message::Line(line(Phase::Thinking, None, 4)), NOW + 900, true);
        voice.apply(Message::Line(line(Phase::Idle, None, 4)), NOW + 1_000, true);
        voice.apply(Message::Outcome(outcome(4, Finish::Ok, NOW + 1_000)), NOW + 1_000, true);
        voice.apply(Message::Line(line(Phase::Timer, None, 4)), NOW + 1_200, true);
        assert_eq!(pose(&voice, NOW + 1_200), Some(Pose::Timer));
        voice.apply(Message::Line(line(Phase::Idle, None, 4)), NOW + 4_000, true);
        assert_eq!((pose(&voice, NOW + 5_999), chip(&voice, NOW + 5_999)), (Some(Pose::Timer), Some(Chip::Timer)));
        assert_eq!(pose(&voice, NOW + 6_000), None);
    }

    #[test]
    fn an_announcement_holds_half_a_second() {
        let mut voice = voice(&[line(Phase::Announcing, None, 3)]);
        voice.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 2_000, true);
        assert_eq!((pose(&voice, NOW + 2_499), chip(&voice, NOW + 2_499)), (Some(Pose::Announcement), Some(Chip::Announcement)));
        assert_eq!(pose(&voice, NOW + 2_500), None);
    }

    #[test]
    fn a_run_that_ends_without_an_outcome_yet_holds_its_pose_until_one_arrives() {
        let mut voice = voice(&[line(Phase::Listening, SPEECH, 3)]);
        voice.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 100, true);
        assert_eq!((pose(&voice, NOW + 100), chip(&voice, NOW + 100)), (Some(Pose::Listening), None));
        voice.apply(Message::Outcome(outcome(3, Finish::NoSpeech, NOW + 100)), NOW + 110, true);
        assert_eq!((pose(&voice, NOW + 110), chip(&voice, NOW + 110)), (Some(Pose::Error), Some(Chip::NoSpeech)));
    }

    #[test]
    fn the_outcome_in_the_line_and_the_event_count_once() {
        let mut voice = voice(&[line(Phase::Speaking, None, 3)]);
        let ended = Some(outcome(3, Finish::Ok, NOW));
        voice.apply(Message::Line(Line { outcome: ended, ..line(Phase::Speaking, None, 3) }), NOW + 10, true);
        voice.apply(Message::Outcome(outcome(3, Finish::Ok, NOW)), NOW + 20, true);
        voice.apply(Message::Line(Line { outcome: ended, ..line(Phase::Idle, None, 3) }), NOW + 30, true);
        assert_eq!(pose(&voice, NOW + 499), Some(Pose::Speaking));
        assert_eq!(pose(&voice, NOW + 500), None);
    }

    #[test]
    fn an_outcome_that_arrives_before_the_idle_line_is_still_held() {
        let mut voice = voice(&[line(Phase::Speaking, None, 3)]);
        voice.apply(Message::Outcome(outcome(3, Finish::Failed, NOW)), NOW + 5, true);
        voice.apply(Message::Line(line(Phase::Speaking, None, 3)), NOW + 6, true);
        voice.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 50, true);
        assert_eq!((pose(&voice, NOW + 50), chip(&voice, NOW + 50)), (Some(Pose::Error), Some(Chip::Failed)));
    }

    #[test]
    fn a_failed_announcement_shows_its_error_after_it() {
        for in_line in [false, true] {
            let mut voice = voice(&[line(Phase::Announcing, None, 3)]);
            if in_line {
                let ended = Some(outcome(3, Finish::Failed, NOW));
                voice.apply(Message::Line(Line { outcome: ended, ..line(Phase::Announcing, None, 3) }), NOW, true);
            } else {
                voice.apply(Message::Outcome(outcome(3, Finish::Failed, NOW)), NOW, true);
            }
            voice.apply(Message::Line(line(Phase::Announcing, None, 3)), NOW + 10, true);
            assert_eq!(pose(&voice, NOW + 10), Some(Pose::Announcement), "{in_line}");
            voice.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 50, true);
            assert_eq!((pose(&voice, NOW + 50), chip(&voice, NOW + 50)), (Some(Pose::Error), Some(Chip::Failed)), "{in_line}");
        }
    }

    #[test]
    fn an_expired_ok_ends_the_hold_of_its_run() {
        let mut voice = voice(&[line(Phase::Speaking, None, 3), line(Phase::Idle, None, 3)]);
        assert_eq!(pose(&voice, NOW + 10), Some(Pose::Speaking));
        voice.apply(Message::Outcome(outcome(3, Finish::Ok, NOW - HOLD_ANSWER)), NOW + 10, true);
        assert_eq!(pose(&voice, NOW + 10), None);
    }

    #[test]
    fn a_refusal_shows_its_pose_only_when_nothing_shows_and_the_display_is_awake() {
        let cases = [
            (Refusal::Busy, Pose::Busy, Chip::Busy, 2_500),
            (Refusal::Muted, Pose::MicrophoneOff, Chip::MicrophoneOff, 2_500),
            (Refusal::Off, Pose::VoiceOff, Chip::VoiceOff, 2_500),
            (Refusal::NoSession, Pose::Unreachable, Chip::Unreachable, 3_000),
        ];
        for (refusal, expected, expected_chip, hold) in cases {
            let mut voice = voice(&[line(Phase::Idle, None, 3)]);
            voice.apply(Message::Refused(refusal, NOW), NOW + 20, true);
            assert_eq!((pose(&voice, NOW + 20), chip(&voice, NOW + 20)), (Some(expected), Some(expected_chip)), "{refusal:?}");
            assert_eq!(pose(&voice, NOW + hold - 1), Some(expected), "{refusal:?}");
            assert_eq!(pose(&voice, NOW + hold), None, "{refusal:?}");
            let mut dark = voice_idle();
            dark.apply(Message::Refused(refusal, NOW), NOW + 20, false);
            assert_eq!(pose(&dark, NOW + 20), None, "{refusal:?} must not wake a dark display");
        }
    }

    fn voice_idle() -> Voice {
        voice(&[line(Phase::Idle, None, 3)])
    }

    #[test]
    fn a_refusal_before_the_first_line_shows_nothing() {
        let mut voice = Voice::default();
        voice.apply(Message::Refused(Refusal::Busy, NOW), NOW, true);
        assert!(!voice.shows(NOW));
        assert_eq!(voice.look(NOW), None);
    }

    #[test]
    fn a_stale_refusal_is_ignored() {
        let mut voice = voice_idle();
        voice.apply(Message::Refused(Refusal::Busy, NOW - 2_500), NOW, true);
        assert_eq!(pose(&voice, NOW), None);
    }

    #[test]
    fn a_refusal_while_something_shows_changes_only_the_chip_for_two_seconds() {
        let mut voice = voice(&[line(Phase::Timer, None, 3)]);
        voice.apply(Message::Refused(Refusal::Muted, NOW + 100), NOW + 100, true);
        assert_eq!((pose(&voice, NOW + 100), chip(&voice, NOW + 100)), (Some(Pose::Timer), Some(Chip::MicrophoneOff)));
        assert_eq!(chip(&voice, NOW + 2_099), Some(Chip::MicrophoneOff));
        assert_eq!((pose(&voice, NOW + 2_100), chip(&voice, NOW + 2_100)), (Some(Pose::Timer), Some(Chip::Timer)));
        let mut listening = Voice::default();
        listening.apply(Message::Line(line(Phase::Listening, SPEECH, 3)), NOW, true);
        listening.apply(Message::Refused(Refusal::Busy, NOW), NOW, true);
        assert_eq!(chip(&listening, NOW), Some(Chip::Listening));
    }

    #[test]
    fn a_refusal_over_a_hold_keeps_the_pose_and_drops_the_words() {
        let mut voice = voice(&[line(Phase::Thinking, None, 3)]);
        voice.apply(Message::Heard { run: 3, text: "hello".into() }, NOW, true);
        voice.apply(Message::Refused(Refusal::Off, NOW + 10), NOW + 10, true);
        assert_eq!(
            (pose(&voice, NOW + 10), chip(&voice, NOW + 10), words(&voice, NOW + 10)),
            (Some(Pose::Thinking), Some(Chip::VoiceOff), None)
        );
        voice.apply(Message::Line(line(Phase::Idle, None, 3)), NOW + 20, true);
        voice.apply(Message::Outcome(outcome(3, Finish::Failed, NOW + 20)), NOW + 20, true);
        voice.apply(Message::Refused(Refusal::Busy, NOW + 30), NOW + 30, true);
        assert_eq!((pose(&voice, NOW + 30), chip(&voice, NOW + 30)), (Some(Pose::Error), Some(Chip::Busy)));
        assert_eq!((pose(&voice, NOW + 2_520), chip(&voice, NOW + 2_520)), (None, None));
    }

    #[test]
    fn a_new_run_clears_a_refusal_chip_and_a_refusal_pose() {
        let mut voice = voice_idle();
        voice.apply(Message::Refused(Refusal::Busy, NOW), NOW, true);
        voice.apply(Message::Line(line(Phase::Waking, SPEECH, 4)), NOW + 10, true);
        assert_eq!((pose(&voice, NOW + 10), chip(&voice, NOW + 10)), (Some(Pose::Wake), Some(Chip::Listening)));
        voice.apply(Message::Line(line(Phase::Idle, None, 4)), NOW + 20, true);
        voice.apply(Message::Outcome(outcome(4, Finish::Stopped, NOW + 20)), NOW + 20, true);
        assert_eq!(pose(&voice, NOW + 20), None);
    }

    #[test]
    fn next_change_waits_for_the_nearest_deadline_only() {
        let mut voice = voice_idle();
        assert_eq!(voice.next_change(NOW), None);
        voice.apply(Message::Refused(Refusal::NoSession, NOW), NOW, true);
        assert_eq!(voice.next_change(NOW), Some(Duration::from_millis(3_000)));
        assert_eq!(voice.next_change(NOW + 3_000), None);
    }

    #[test]
    fn a_reset_forgets_everything() {
        let mut voice = voice(&[line(Phase::Speaking, SPEECH, 3)]);
        voice.reset();
        assert_eq!(voice.overlay(NOW), Overlay::NONE);
        assert_eq!(voice.next_change(NOW), None);
    }

    #[test]
    fn a_tap_leaves_at_once_and_stops_the_run_once() {
        let mut voice = voice(&[line(Phase::Speaking, None, 7)]);
        assert_eq!(voice.tap(NOW), Some(7));
        assert!(!voice.shows(NOW));
        assert_eq!(voice.look(NOW), None);
        assert_eq!(voice.tap(NOW), None);
        voice.apply(Message::Line(line(Phase::Speaking, None, 7)), NOW + 1, true);
        assert!(!voice.shows(NOW + 1));
        voice.apply(Message::Line(line(Phase::Idle, None, 7)), NOW + 2, true);
        assert!(!voice.shows(NOW + 2));
        voice.apply(Message::Line(line(Phase::Listening, SPEECH, 8)), NOW + 3, true);
        assert!(voice.shows(NOW + 3));
        voice.apply(Message::Line(line(Phase::Thinking, None, 8)), NOW + 4, true);
        assert!(voice.shows(NOW + 4));
        assert_eq!(voice.tap(NOW + 4), Some(8));
    }

    #[test]
    fn a_tap_while_listening_keeps_the_indicator_until_the_microphone_closes() {
        let mut voice = voice(&[line(Phase::Listening, SPEECH, 7)]);
        assert_eq!(voice.tap(NOW), Some(7));
        assert_eq!(voice.overlay(NOW).listening_run, Some(7));
        assert_eq!(voice.tap(NOW), None);
        voice.apply(Message::Line(line(Phase::Thinking, None, 7)), NOW + 1, true);
        assert!(!voice.shows(NOW + 1));
        assert_eq!(voice.overlay(NOW + 1).listening_run, None);
    }

    #[test]
    fn a_tap_dismisses_a_hold() {
        let mut voice = voice(&[line(Phase::Speaking, None, 7), line(Phase::Idle, None, 7)]);
        assert!(voice.shows(NOW));
        assert_eq!(voice.tap(NOW), Some(7));
        assert!(!voice.shows(NOW));
        voice.apply(Message::Outcome(outcome(7, Finish::Failed, NOW)), NOW, true);
        assert!(!voice.shows(NOW));
        voice.apply(Message::Refused(Refusal::Muted, NOW + 1), NOW + 1, true);
        assert!(voice.shows(NOW + 1));
        assert_eq!(voice.tap(NOW + 1), None);
        assert!(!voice.shows(NOW + 1));
    }

    #[test]
    fn a_chime_after_a_stopped_answer_shows_and_stops_once_more() {
        let mut voice = voice(&[line(Phase::Speaking, None, 7)]);
        assert_eq!(voice.tap(NOW), Some(7));
        voice.apply(Message::Line(line(Phase::Idle, None, 7)), NOW + 1, true);
        voice.apply(Message::Line(line(Phase::Timer, None, 7)), NOW + 2, true);
        assert!(voice.shows(NOW + 2));
        assert_eq!(voice.tap(NOW + 3), Some(7));
        voice.apply(Message::Line(line(Phase::Idle, None, 7)), NOW + 4, true);
        assert!(!voice.shows(NOW + 4));
    }

    #[test]
    fn a_tap_on_nothing_stops_nothing() {
        assert_eq!(Voice::default().tap(NOW), None);
        assert_eq!(voice(&[line(Phase::Idle, None, 7)]).tap(NOW), None);
    }
}
