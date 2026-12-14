use serde_json::{json, Value};

use crate::clock;

use super::Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Microphone {
    Speech,
    Wake,
}

impl Microphone {
    pub fn of(speech_starting: bool, stage: Option<&str>) -> Option<Microphone> {
        if speech_starting || stage == Some("speech") {
            Some(Microphone::Speech)
        } else if stage == Some("wake") {
            Some(Microphone::Wake)
        } else {
            None
        }
    }

    pub fn from_key(key: &str) -> Option<Microphone> {
        match key {
            "speech" => Some(Microphone::Speech),
            "wake" => Some(Microphone::Wake),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Microphone::Speech => "speech",
            Microphone::Wake => "wake",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
    pub fn carries_out_levels(self) -> bool {
        matches!(self, Phase::Speaking | Phase::Announcing | Phase::Timer)
    }

    pub fn key(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Waking => "waking",
            Phase::Listening => "listening",
            Phase::Thinking => "thinking",
            Phase::Speaking => "speaking",
            Phase::Announcing => "announcing",
            Phase::Timer => "timer",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Activity {
    pub announcing: bool,
    pub answer_heard: bool,
    pub timer_chime: bool,
    pub microphone: Option<Microphone>,
    pub speech_starting: bool,
    pub block_sent: bool,
    pub in_conversation: bool,
}

impl Activity {
    pub fn phase(&self) -> Phase {
        if self.announcing {
            Phase::Announcing
        } else if self.answer_heard {
            Phase::Speaking
        } else if self.timer_chime {
            Phase::Timer
        } else if self.microphone == Some(Microphone::Speech) {
            if self.speech_starting || !self.block_sent {
                Phase::Waking
            } else {
                Phase::Listening
            }
        } else if self.microphone.is_none() && self.in_conversation {
            Phase::Thinking
        } else {
            Phase::Idle
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    pub fn of(ended_by: Option<Finish>, error: Option<&str>) -> Finish {
        ended_by.unwrap_or(Finish::from_error(error))
    }

    fn from_error(error: Option<&str>) -> Finish {
        match error {
            None => Finish::Ok,
            Some("no-speech") => Finish::NoSpeech,
            Some("stt-no-text-recognized") => Finish::NotUnderstood,
            Some("disconnected") => Finish::Unreachable,
            Some("microphone") => Finish::RefusedMicrophone,
            Some("announcement") => Finish::Interrupted,
            Some(_) => Finish::Failed,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Finish::Ok => "ok",
            Finish::Stopped => "stopped",
            Finish::NoSpeech => "no-speech",
            Finish::NotUnderstood => "not-understood",
            Finish::Unreachable => "unreachable",
            Finish::Failed => "failed",
            Finish::RefusedMicrophone => "refused:microphone",
            Finish::Muted => "muted",
            Finish::Off => "off",
            Finish::Interrupted => "interrupted",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub run: u64,
    pub finish: Finish,
    pub ended_at: u64,
}

impl Outcome {
    pub fn ended(run: u64, finish: Finish) -> Outcome {
        Outcome { run, finish, ended_at: clock::monotonic_ms() }
    }

    fn value(&self) -> Value {
        json!({"run": self.run, "result": self.finish.key(), "ended_at": self.ended_at})
    }

    pub fn event(&self) -> String {
        let mut line = self.value();
        line["type"] = json!("voice_outcome");
        line.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Busy,
    Muted,
    Off,
    NoSession,
}

impl Refusal {
    fn key(self) -> &'static str {
        match self {
            Refusal::Busy => "refused:busy",
            Refusal::Muted => "refused:muted",
            Refusal::Off => "refused:off",
            Refusal::NoSession => "refused:no-session",
        }
    }

    pub fn event(self) -> String {
        json!({"type": "voice_refused", "result": self.key(), "at": clock::monotonic_ms()}).to_string()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub microphone: Option<Microphone>,
    pub badge: Option<u64>,
    pub phase: Phase,
    pub run: u64,
    pub follow_up: bool,
    pub outcome: Option<Outcome>,
    pub audio_trouble: u64,
}

impl Facts {
    pub fn line(&self, mode: Mode, muted: bool) -> String {
        json!({
            "type": "voice",
            "mode": mode.key(),
            "muted": muted,
            "microphone": self.microphone.map(Microphone::key),
            "badge": self.badge,
            "run": self.run,
            "follow_up": self.follow_up,
            "phase": self.phase.key(),
            "outcome": self.outcome.map(|outcome| outcome.value()),
            "audio_trouble": self.audio_trouble,
        })
        .to_string()
    }

    pub fn resting(self) -> Facts {
        Facts { microphone: None, badge: None, phase: Phase::Idle, follow_up: false, ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEECH: Option<Microphone> = Some(Microphone::Speech);

    #[test]
    fn the_microphone_is_speech_while_a_run_starts_or_streams_and_wake_for_the_wake_word_stream() {
        assert_eq!(Microphone::of(true, None), SPEECH);
        assert_eq!(Microphone::of(false, Some("speech")), SPEECH);
        assert_eq!(Microphone::of(false, Some("wake")), Some(Microphone::Wake));
        assert_eq!(Microphone::of(false, None), None);
    }

    #[test]
    fn the_phase_follows_the_definitions_in_the_design() {
        let idle = Activity::default();
        assert_eq!(idle.phase(), Phase::Idle);
        let starting = Activity { microphone: SPEECH, speech_starting: true, ..idle };
        assert_eq!(starting.phase(), Phase::Waking);
        let cue = Activity { microphone: SPEECH, ..idle };
        assert_eq!(cue.phase(), Phase::Waking);
        let hearing = Activity { block_sent: true, ..cue };
        assert_eq!(hearing.phase(), Phase::Listening);
        let waiting = Activity { in_conversation: true, ..idle };
        assert_eq!(waiting.phase(), Phase::Thinking);
        assert_eq!(Activity { in_conversation: true, microphone: Some(Microphone::Wake), ..idle }.phase(), Phase::Idle);
        assert_eq!(Activity { answer_heard: true, ..waiting }.phase(), Phase::Speaking);
        assert_eq!(Activity { timer_chime: true, ..idle }.phase(), Phase::Timer);
        assert_eq!(Activity { announcing: true, answer_heard: true, timer_chime: true, ..hearing }.phase(), Phase::Announcing);
        assert_eq!(Activity { microphone: Some(Microphone::Wake), ..idle }.phase(), Phase::Idle);
    }

    #[test]
    fn only_the_phases_that_play_the_panels_speech_carry_output_levels() {
        let carrying: Vec<Phase> = [Phase::Idle, Phase::Waking, Phase::Listening, Phase::Thinking, Phase::Speaking, Phase::Announcing, Phase::Timer]
            .into_iter()
            .filter(|phase| phase.carries_out_levels())
            .collect();
        assert_eq!(carrying, [Phase::Speaking, Phase::Announcing, Phase::Timer]);
    }

    #[test]
    fn a_run_ends_with_the_result_the_design_maps_its_cause_to() {
        let cases = [
            (None, None, "ok"),
            (None, Some("no-speech"), "no-speech"),
            (None, Some("stt-no-text-recognized"), "not-understood"),
            (None, Some("disconnected"), "unreachable"),
            (None, Some("microphone"), "refused:microphone"),
            (None, Some("announcement"), "interrupted"),
            (None, Some("stt-stream-failed"), "failed"),
            (None, Some("timeout"), "failed"),
            (None, Some("start-refused"), "failed"),
            (None, Some("intent-failed"), "failed"),
            (Some(Finish::Stopped), None, "stopped"),
            (Some(Finish::Muted), Some("microphone"), "muted"),
            (Some(Finish::Off), Some("timeout"), "off"),
        ];
        for (ended_by, error, expected) in cases {
            assert_eq!(Finish::of(ended_by, error).key(), expected, "{ended_by:?} {error:?}");
        }
    }

    #[test]
    fn the_voice_line_carries_the_facts_and_the_audio_trouble_counter() {
        let outcome = Outcome { run: 12, finish: Finish::Ok, ended_at: 812345 };
        let facts = Facts { microphone: SPEECH, badge: None, phase: Phase::Listening, run: 12, follow_up: true, outcome: Some(outcome), audio_trouble: 7 };
        assert_eq!(
            facts.line(Mode::PanelWakeWord, false),
            r#"{"audio_trouble":7,"badge":null,"follow_up":true,"microphone":"speech","mode":"panel-wake-word","muted":false,"outcome":{"ended_at":812345,"result":"ok","run":12},"phase":"listening","run":12,"type":"voice"}"#
        );
        assert_eq!(
            Facts::default().line(Mode::Off, true),
            r#"{"audio_trouble":0,"badge":null,"follow_up":false,"microphone":null,"mode":"off","muted":true,"outcome":null,"phase":"idle","run":0,"type":"voice"}"#
        );
        let wake = Facts { microphone: Some(Microphone::Wake), badge: Some(41), ..Facts::default() };
        assert_eq!(
            wake.line(Mode::WakeWord, false),
            r#"{"audio_trouble":0,"badge":41,"follow_up":false,"microphone":"wake","mode":"wake-word","muted":false,"outcome":null,"phase":"idle","run":0,"type":"voice"}"#
        );
        assert_eq!(outcome.event(), r#"{"ended_at":812345,"result":"ok","run":12,"type":"voice_outcome"}"#);
    }

    #[test]
    fn a_refusal_event_names_its_source() {
        let keys: Vec<String> = [Refusal::Busy, Refusal::Muted, Refusal::Off, Refusal::NoSession]
            .into_iter()
            .map(|refusal| serde_json::from_str::<Value>(&refusal.event()).unwrap())
            .map(|event| {
                assert_eq!(event["type"], "voice_refused");
                assert!(event["at"].is_u64());
                event["result"].as_str().unwrap().to_string()
            })
            .collect();
        assert_eq!(keys, ["refused:busy", "refused:muted", "refused:off", "refused:no-session"]);
    }

    #[test]
    fn a_resting_voice_keeps_the_run_and_its_outcome() {
        let outcome = Outcome { run: 3, finish: Finish::Failed, ended_at: 1 };
        let busy = Facts { microphone: SPEECH, badge: None, phase: Phase::Thinking, run: 3, follow_up: true, outcome: Some(outcome), audio_trouble: 4 };
        assert_eq!(busy.resting(), Facts { run: 3, outcome: Some(outcome), audio_trouble: 4, ..Facts::default() });
    }
}
