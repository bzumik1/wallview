use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use prost::Message;

use crate::api::{
    VoiceAssistantAudio, VoiceAssistantAudioSettings, VoiceAssistantEventResponse, VoiceAssistantRequest, VoiceAssistantResponse,
    VoiceAssistantTimerEventResponse,
};
use crate::device::Device;
use crate::esphome::message_type;
use crate::esphome::Sender;

use super::audio::{self, Capture, Playback};
use super::pipeline::{Action, Event, Pipeline};
use super::Mode;

const TICK: Duration = Duration::from_millis(50);
const MICROPHONE_RETRY: Duration = Duration::from_secs(5);
const EVENT_ERROR: i32 = 0;
const EVENT_RUN_END: i32 = 2;
const EVENT_STT_END: i32 = 4;
const EVENT_INTENT_END: i32 = 6;
const EVENT_WAKE_WORD_END: i32 = 10;
const EVENT_STT_VAD_END: i32 = 12;
const EVENT_TTS_STREAM_START: i32 = 98;
const EVENT_TTS_STREAM_END: i32 = 99;
const TIMER_FINISHED: i32 = 3;

enum Inbound {
    Api(u16, Vec<u8>),
    Microphone(Vec<u8>),
    PlaybackFinished(u64),
    Stop,
}

pub struct Session {
    inbox: mpsc::Sender<Inbound>,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    pub fn start(sender: Sender, device: Device) -> Self {
        let (inbox, messages) = mpsc::channel();
        let worker_inbox = inbox.clone();
        let worker = thread::spawn(move || Worker::new(sender, device, worker_inbox).run(messages));
        Session { inbox, worker: Some(worker) }
    }

    pub fn deliver(&self, message_type: u16, data: &[u8]) {
        let _ = self.inbox.send(Inbound::Api(message_type, data.to_vec()));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.inbox.send(Inbound::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn event_from(response: &VoiceAssistantEventResponse) -> Event {
    let value = |name: &str| response.data.iter().find(|data| data.name == name).map(|data| data.value.clone()).unwrap_or_default();
    match response.event_type {
        EVENT_ERROR => Event::Error { code: value("code") },
        EVENT_RUN_END => Event::RunEnd,
        EVENT_WAKE_WORD_END => Event::WakeWordEnd,
        EVENT_STT_VAD_END | EVENT_STT_END => Event::SpeechEnd,
        EVENT_INTENT_END => Event::IntentEnd {
            conversation_id: value("conversation_id"),
            continue_conversation: value("continue_conversation") == "1",
        },
        EVENT_TTS_STREAM_START => Event::TtsStreamStart,
        EVENT_TTS_STREAM_END => Event::TtsStreamEnd,
        _ => Event::Other,
    }
}

struct Worker {
    sender: Sender,
    device: Device,
    inbox: mpsc::Sender<Inbound>,
    pipeline: Pipeline,
    capture: Option<Capture>,
    capture_retry: Instant,
    playback: Option<Playback>,
    generation: u64,
    listen_requests: u64,
}

impl Worker {
    fn new(sender: Sender, device: Device, inbox: mpsc::Sender<Inbound>) -> Self {
        let now = Instant::now();
        let listen_requests = device.voice.listen_requests();
        Worker {
            sender,
            device,
            inbox,
            pipeline: Pipeline::new(now),
            capture: None,
            capture_retry: now,
            playback: None,
            generation: 0,
            listen_requests,
        }
    }

    fn run(mut self, messages: mpsc::Receiver<Inbound>) {
        loop {
            let message = match messages.recv_timeout(TICK) {
                Ok(Inbound::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(message) => Some(message),
                Err(RecvTimeoutError::Timeout) => None,
            };
            let now = Instant::now();
            let mut actions = match message {
                Some(message) => self.receive(now, message),
                None => Vec::new(),
            };
            let mode = self.device.voice.mode();
            if self.device.voice.listen_requests() != self.listen_requests {
                self.listen_requests = self.device.voice.listen_requests();
                actions.extend(self.pipeline.listen(now));
            }
            actions.extend(self.pipeline.tick(now, mode));
            if actions.into_iter().any(|action| self.apply(action).is_err()) {
                break;
            }
            self.manage_microphone(now, mode);
        }
        if self.pipeline.streaming() {
            let _ = self.request(false, 0, String::new());
        }
    }

    fn receive(&mut self, now: Instant, message: Inbound) -> Vec<Action> {
        match message {
            Inbound::Api(message_type, data) => self.receive_api(now, message_type, &data),
            Inbound::Microphone(chunk) if chunk.is_empty() => {
                self.capture = None;
                self.capture_retry = now + MICROPHONE_RETRY;
                eprintln!("wallview-agent: voice: the microphone stopped");
                Vec::new()
            }
            Inbound::Microphone(chunk) => {
                if self.pipeline.streaming() {
                    let audio = VoiceAssistantAudio { data: chunk, end: false, ..Default::default() };
                    if self.sender.send(message_type::VOICE_ASSISTANT_AUDIO, &audio.encode_to_vec()).is_err() {
                        return vec![Action::Stop];
                    }
                }
                Vec::new()
            }
            Inbound::PlaybackFinished(generation) => {
                if generation == self.generation {
                    self.playback = None;
                    self.pipeline.playback_finished(now);
                }
                Vec::new()
            }
            Inbound::Stop => Vec::new(),
        }
    }

    fn receive_api(&mut self, now: Instant, message_type: u16, data: &[u8]) -> Vec<Action> {
        match message_type {
            message_type::VOICE_ASSISTANT_RESPONSE => match VoiceAssistantResponse::decode(data) {
                Ok(response) => self.pipeline.response(now, response.error),
                Err(_) => Vec::new(),
            },
            message_type::VOICE_ASSISTANT_EVENT_RESPONSE => match VoiceAssistantEventResponse::decode(data) {
                Ok(response) => {
                    let event = event_from(&response);
                    if let Event::Error { code } = &event {
                        eprintln!("wallview-agent: voice: Home Assistant reports {code}");
                    }
                    self.pipeline.event(now, event)
                }
                Err(_) => Vec::new(),
            },
            message_type::VOICE_ASSISTANT_AUDIO => {
                if let (Ok(audio), Some(playback)) = (VoiceAssistantAudio::decode(data), &self.playback) {
                    if !audio.data.is_empty() {
                        playback.write(audio.data);
                    }
                }
                Vec::new()
            }
            message_type::VOICE_ASSISTANT_TIMER_EVENT_RESPONSE => {
                if VoiceAssistantTimerEventResponse::decode(data).is_ok_and(|timer| timer.event_type == TIMER_FINISHED) {
                    self.ring(now);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn ring(&mut self, now: Instant) {
        self.device.set_backlight(true);
        if self.playback.is_some() {
            return;
        }
        if let Some(mut playback) = self.start_playback(now) {
            playback.write(audio::chime());
            playback.finish();
            self.playback = Some(playback);
        }
    }

    fn start_playback(&mut self, now: Instant) -> Option<Playback> {
        self.generation += 1;
        let generation = self.generation;
        let inbox = self.inbox.clone();
        match Playback::start(move || {
            let _ = inbox.send(Inbound::PlaybackFinished(generation));
        }) {
            Ok(playback) => Some(playback),
            Err(error) => {
                eprintln!("wallview-agent: voice: cannot start the speaker: {error}");
                self.pipeline.playback_finished(now);
                None
            }
        }
    }

    fn apply(&mut self, action: Action) -> std::io::Result<()> {
        match action {
            Action::Start { flags, conversation_id } => self.request(true, flags, conversation_id),
            Action::Stop => self.request(false, 0, String::new()),
            Action::EndAudio => {
                let audio = VoiceAssistantAudio { end: true, ..Default::default() };
                self.sender.send(message_type::VOICE_ASSISTANT_AUDIO, &audio.encode_to_vec())
            }
            Action::StartPlayback => {
                self.playback = None;
                self.playback = self.start_playback(Instant::now());
                Ok(())
            }
            Action::EndPlayback => {
                if let Some(playback) = &mut self.playback {
                    playback.finish();
                }
                Ok(())
            }
            Action::WakeDisplay => {
                self.device.set_backlight(true);
                Ok(())
            }
        }
    }

    fn request(&self, start: bool, flags: u32, conversation_id: String) -> std::io::Result<()> {
        let request = VoiceAssistantRequest {
            start,
            conversation_id,
            flags,
            audio_settings: start.then_some(VoiceAssistantAudioSettings { noise_suppression_level: 0, auto_gain: 0, volume_multiplier: 1.0 }),
            ..Default::default()
        };
        self.sender.send(message_type::VOICE_ASSISTANT_REQUEST, &request.encode_to_vec())
    }

    fn manage_microphone(&mut self, now: Instant, mode: Mode) {
        let wanted = mode == Mode::WakeWord || self.pipeline.wants_microphone();
        if !wanted {
            self.capture = None;
            return;
        }
        if self.capture.is_some() || now < self.capture_retry {
            return;
        }
        let voice = self.device.voice.clone();
        let inbox = self.inbox.clone();
        match Capture::open(move || voice.gain(), move |chunk| inbox.send(Inbound::Microphone(chunk)).is_ok()) {
            Ok(capture) => self.capture = Some(capture),
            Err(error) => {
                eprintln!("wallview-agent: voice: cannot open the microphone: {error}");
                self.capture_retry = now + MICROPHONE_RETRY;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::VoiceAssistantEventData;

    fn response(event_type: i32, data: &[(&str, &str)]) -> VoiceAssistantEventResponse {
        VoiceAssistantEventResponse {
            event_type,
            data: data.iter().map(|(name, value)| VoiceAssistantEventData { name: (*name).into(), value: (*value).into() }).collect(),
        }
    }

    #[test]
    fn maps_home_assistant_events() {
        assert_eq!(event_from(&response(0, &[("code", "no_wake_word"), ("message", "x")])), Event::Error { code: "no_wake_word".into() });
        assert_eq!(event_from(&response(2, &[])), Event::RunEnd);
        assert_eq!(event_from(&response(10, &[])), Event::WakeWordEnd);
        assert_eq!(event_from(&response(12, &[])), Event::SpeechEnd);
        assert_eq!(event_from(&response(4, &[("text", "hi")])), Event::SpeechEnd);
        assert_eq!(
            event_from(&response(6, &[("conversation_id", "abc"), ("continue_conversation", "1")])),
            Event::IntentEnd { conversation_id: "abc".into(), continue_conversation: true }
        );
        assert_eq!(
            event_from(&response(6, &[("conversation_id", "abc"), ("continue_conversation", "0")])),
            Event::IntentEnd { conversation_id: "abc".into(), continue_conversation: false }
        );
        assert_eq!(event_from(&response(98, &[])), Event::TtsStreamStart);
        assert_eq!(event_from(&response(99, &[])), Event::TtsStreamEnd);
        assert_eq!(event_from(&response(1, &[])), Event::Other);
    }
}
