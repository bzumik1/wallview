use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use prost::Message;

use crate::api::{
    VoiceAssistantAnnounceFinished, VoiceAssistantAnnounceRequest, VoiceAssistantAudio, VoiceAssistantAudioSettings, VoiceAssistantEventResponse, VoiceAssistantRequest, VoiceAssistantResponse,
    VoiceAssistantTimerEventResponse,
};
use crate::device::Device;
use crate::esphome::message_type;
use crate::esphome::Sender;
use crate::media::{Claim, Download, Format};

use super::announce::{self, Announcement, Part, Received, Source};
use super::audio::{self, Capture, Levels, Playback, SpeechDetector};
use super::listener::{self, Counter, Heard, Listener};
use super::measure::{self, Injection, Run, Stage, Trigger};
use super::microphone::SETTLE_SAMPLES;
use super::pipeline::{Action, Event, Pipeline, FLAG_USE_WAKE_WORD, OPEN_MICROPHONE, TRAILING_QUIET};
use super::wake::detector::Detection;
use super::{Mode, Voice, STATUS_BUTTON, STATUS_CONVERSATION, STATUS_DISCONNECTED, STATUS_MICROPHONE, STATUS_NO_PANEL_WAKE_WORD, STATUS_NO_WAKE_WORD, STATUS_OFF, STATUS_WAKE_WORD};

const TICK: Duration = Duration::from_millis(50);
const MICROPHONE_RETRY: Duration = Duration::from_secs(5);
const MICROPHONE_QUEUE: usize = 64;
const API_QUEUE_BYTES: usize = 1 << 20;
const SILENT_ANSWER: Duration = Duration::from_secs(60);
const PLAYBACK_GRACE: Duration = Duration::from_secs(5);
const LEVEL_HOLD_OFF: Duration = Duration::from_millis(150);
const TONE_POLL: Duration = Duration::from_millis(20);
const PREVIOUS_WAIT: Duration = Duration::from_secs(15);
const EVENT_ERROR: i32 = 0;
const EVENT_RUN_START: i32 = 1;
const EVENT_RUN_END: i32 = 2;
const EVENT_STT_END: i32 = 4;
const EVENT_INTENT_END: i32 = 6;
const EVENT_TTS_START: i32 = 7;
const EVENT_TTS_END: i32 = 8;
const EVENT_WAKE_WORD_END: i32 = 10;
const EVENT_STT_VAD_START: i32 = 11;
const EVENT_STT_VAD_END: i32 = 12;
const EVENT_TTS_STREAM_START: i32 = 98;
const EVENT_TTS_STREAM_END: i32 = 99;
const TIMER_FINISHED: i32 = 3;

enum Inbound {
    Api(u16, Vec<u8>),
    Microphone(u64, Vec<u8>),
    MicrophoneEnded(u64),
    PlaybackFinished(u64, bool),
}

#[derive(Default)]
struct Queued {
    microphone: AtomicUsize,
    api: AtomicUsize,
    dropping: AtomicBool,
    closed: Mutex<bool>,
}

#[derive(Clone)]
struct Inbox {
    messages: mpsc::Sender<Inbound>,
    queued: Arc<Queued>,
}

impl Inbox {
    fn new() -> (Self, mpsc::Receiver<Inbound>) {
        let (messages, received) = mpsc::channel();
        (Inbox { messages, queued: Arc::default() }, received)
    }

    fn post(&self, message: Inbound) {
        let _ = self.messages.send(message);
    }

    fn microphone(&self, generation: u64, chunk: Vec<u8>) -> bool {
        if !reserve(&self.queued.microphone, 1, MICROPHONE_QUEUE) {
            return true;
        }
        let sent = self.messages.send(Inbound::Microphone(generation, chunk)).is_ok();
        if !sent {
            self.queued.microphone.fetch_sub(1, Ordering::SeqCst);
        }
        sent
    }

    fn api(&self, message_type: u16, data: &[u8]) -> bool {
        let closed = self.queued.closed.lock().unwrap();
        if *closed {
            return false;
        }
        if !reserve(&self.queued.api, queued_size(data), API_QUEUE_BYTES) {
            if !self.queued.dropping.swap(true, Ordering::SeqCst) {
                crate::log_notice!("voice: the session is not keeping up, dropping Home Assistant messages");
            }
            return false;
        }
        let sent = self.messages.send(Inbound::Api(message_type, data.to_vec())).is_ok();
        if !sent {
            self.queued.api.fetch_sub(queued_size(data), Ordering::SeqCst);
        }
        sent
    }

    fn close(&self) {
        *self.queued.closed.lock().unwrap() = true;
    }

    fn taken(&self, message: &Inbound) {
        match message {
            Inbound::Api(_, data) => {
                let size = queued_size(data);
                if self.queued.api.fetch_sub(size, Ordering::SeqCst) - size <= API_QUEUE_BYTES / 2 {
                    self.queued.dropping.store(false, Ordering::SeqCst);
                }
            }
            Inbound::Microphone(..) => {
                self.queued.microphone.fetch_sub(1, Ordering::SeqCst);
            }
            Inbound::MicrophoneEnded(_) | Inbound::PlaybackFinished(..) => {}
        }
    }
}

fn queued_size(data: &[u8]) -> usize {
    data.len() + std::mem::size_of::<Inbound>()
}

fn reserve(queued: &AtomicUsize, amount: usize, limit: usize) -> bool {
    if queued.fetch_add(amount, Ordering::SeqCst) + amount <= limit {
        return true;
    }
    queued.fetch_sub(amount, Ordering::SeqCst);
    false
}

#[derive(Default)]
pub struct Control {
    stopping: AtomicBool,
    finished: Mutex<bool>,
    done: Condvar,
}

impl Control {
    fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    fn finish(&self) {
        *self.finished.lock().unwrap() = true;
        self.done.notify_all();
    }

    fn wait(&self, timeout: Duration) -> bool {
        let (_finished, waited) = self.done.wait_timeout_while(self.finished.lock().unwrap(), timeout, |finished| !*finished).unwrap();
        !waited.timed_out()
    }
}

struct Ending {
    voice: Voice,
    control: Arc<Control>,
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.voice.report_session(&self.control, STATUS_DISCONNECTED, false);
        self.voice.end_session(&self.control);
        self.control.finish();
    }
}

fn launch(voice: &Voice, body: impl FnOnce(Arc<Control>, bool) + Send + 'static) -> io::Result<(Arc<Control>, JoinHandle<()>)> {
    let control = Arc::new(Control::default());
    let previous = voice.replace_session(control.clone());
    voice.report_session(&control, STATUS_DISCONNECTED, false);
    if let Some(previous) = &previous {
        crate::log_notice!("voice: a new Home Assistant session replaces the previous one, stopping it");
        previous.stop();
    }
    let ending = Ending { voice: voice.clone(), control: control.clone() };
    let spawned = thread::Builder::new().name("voice".into()).spawn(move || {
        let ending = ending;
        if let Some(previous) = previous {
            if !previous.wait(PREVIOUS_WAIT) {
                crate::log_notice!("voice: the previous session did not end in time, starting anyway");
            }
        }
        body(ending.control.clone(), !ending.control.stopping());
    });
    spawned.map(|worker| (control, worker))
}

pub struct Session {
    inbox: Inbox,
    control: Arc<Control>,
}

impl Session {
    pub fn start(sender: Sender, device: Device) -> Option<Self> {
        let (inbox, messages) = Inbox::new();
        let worker_inbox = inbox.clone();
        let voice = device.voice.clone();
        let body = move |control, run| {
            if run {
                Worker::new(sender, device, worker_inbox, control).run(messages);
            } else {
                if refuse_queued_announcements(&sender, &worker_inbox, &messages).is_err() {
                    sender.close();
                }
            }
        };
        match launch(&voice, body) {
            Ok((control, _worker)) => Some(Session { inbox, control }),
            Err(error) => {
                crate::log_notice!("voice: cannot start: {error}");
                None
            }
        }
    }

    pub fn deliver(&self, message_type: u16, data: &[u8]) -> bool {
        !self.control.stopping() && self.inbox.api(message_type, data)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.control.stop();
    }
}

fn refuse_queued_announcements(sender: &Sender, inbox: &Inbox, messages: &mpsc::Receiver<Inbound>) -> io::Result<()> {
    inbox.close();
    for message in messages.try_iter() {
        if matches!(message, Inbound::Api(message_type::VOICE_ASSISTANT_ANNOUNCE_REQUEST, _)) {
            crate::log_info!("voice: announcement refused, the session ended");
            let finished = VoiceAssistantAnnounceFinished { success: false };
            sender.send(message_type::VOICE_ASSISTANT_ANNOUNCE_FINISHED, &finished.encode_to_vec())?;
        }
    }
    Ok(())
}

fn event_value(response: &VoiceAssistantEventResponse, name: &str) -> String {
    response.data.iter().find(|data| data.name == name).map(|data| data.value.clone()).unwrap_or_default()
}

pub fn event_from(response: &VoiceAssistantEventResponse) -> Event {
    let value = |name: &str| event_value(response, name);
    match response.event_type {
        EVENT_ERROR => Event::Error { code: value("code") },
        EVENT_RUN_START => Event::RunStart,
        EVENT_RUN_END => Event::RunEnd,
        EVENT_TTS_END => Event::TtsEnd { has_audio: !value("url").is_empty() },
        EVENT_WAKE_WORD_END => Event::WakeWordEnd,
        EVENT_STT_VAD_START => Event::SpeechStart,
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
    inbox: Inbox,
    control: Arc<Control>,
    pipeline: Pipeline,
    capture: Option<Capture>,
    capture_generation: u64,
    capture_ready: bool,
    capture_mode: Mode,
    listener: Option<Listener>,
    listener_for: Option<Vec<String>>,
    pending_wake: Option<(String, Instant)>,
    conversation_wake_word: String,
    levels: Levels,
    speech: SpeechDetector,
    levels_stage: Option<&'static str>,
    levels_held_until: Instant,
    capture_retry: Instant,
    microphone_failed: bool,
    mode: Option<Mode>,
    pending_cue: bool,
    playback: Option<Playback>,
    playback_answer: bool,
    announcement: Option<Announcement>,
    announcement_source: Option<Source>,
    playback_announcement: bool,
    playing_until: Instant,
    playback_finishing: bool,
    pending_chime: bool,
    pending_error_tone: bool,
    playback_chime: bool,
    chime_held: bool,
    cue_after_chime: bool,
    last_answer_audio: Instant,
    generation: u64,
    listen_requests: u64,
    conversation: Option<Claim>,
    run: Option<Run>,
    pending_press: Option<Instant>,
    levels_run: Option<u64>,
    mutings: u64,
}

impl Worker {
    fn new(sender: Sender, device: Device, inbox: Inbox, control: Arc<Control>) -> Self {
        let now = Instant::now();
        let listen_requests = device.voice.open_session();
        let mutings = device.voice.mutings();
        Worker {
            sender,
            device,
            inbox,
            control,
            pipeline: Pipeline::new(now),
            capture: None,
            capture_generation: 0,
            capture_ready: false,
            capture_mode: Mode::Off,
            listener: None,
            listener_for: None,
            pending_wake: None,
            conversation_wake_word: String::new(),
            levels: Levels::new(),
            speech: SpeechDetector::new(),
            levels_stage: None,
            levels_held_until: now,
            capture_retry: now,
            microphone_failed: false,
            mode: None,
            pending_cue: false,
            playback: None,
            playback_answer: false,
            announcement: None,
            announcement_source: None,
            playback_announcement: false,
            playing_until: now,
            playback_finishing: false,
            pending_chime: false,
            pending_error_tone: false,
            playback_chime: false,
            chime_held: false,
            cue_after_chime: false,
            last_answer_audio: now,
            generation: 0,
            listen_requests,
            conversation: None,
            run: None,
            pending_press: None,
            levels_run: None,
            mutings,
        }
    }

    fn run(mut self, messages: mpsc::Receiver<Inbound>) {
        let mut failed = false;
        loop {
            if self.control.stopping() {
                break;
            }
            let message = match messages.recv_timeout(TICK) {
                Err(RecvTimeoutError::Disconnected) => break,
                Ok(message) => {
                    self.inbox.taken(&message);
                    Some(message)
                }
                Err(RecvTimeoutError::Timeout) => None,
            };
            let now = Instant::now();
            if self.playback.is_some() {
                self.levels_held_until = now + LEVEL_HOLD_OFF;
            }
            let muted = muted_this_turn(self.device.voice.muted(), &mut self.mutings, self.device.voice.mutings());
            let mut actions = match message.map(|message| self.receive(now, message)) {
                Some(Ok(actions)) => actions,
                Some(Err(_)) => {
                    failed = true;
                    break;
                }
                None => Vec::new(),
            };
            let mode = if muted { Mode::Off } else { self.device.voice.mode() };
            actions.extend(self.pipeline.set_follow_up(now, self.device.voice.follow_up()));
            if self.mode.replace(mode) != Some(mode) {
                self.microphone_failed = false;
            }
            if self.device.voice.listen_requests() != self.listen_requests {
                self.listen_requests = self.device.voice.listen_requests();
                let started = self.pipeline.listen(now, mode);
                if started.iter().any(|action| matches!(action, Action::Start { .. })) {
                    self.chime_held = false;
                    self.pending_press = Some(self.device.voice.last_listen().unwrap_or(now));
                } else if muted {
                    crate::log_notice!("voice: Listen refused while muted");
                    self.error_tone();
                } else if mode == Mode::Off {
                    crate::log_info!("voice: Listen ignored while off");
                } else if self.pipeline.announcing() {
                    crate::log_info!("voice: Listen ignored during an announcement");
                } else if self.pipeline.press_answered() {
                    crate::log_info!("voice: Listen ignored, a Listen run is in progress");
                } else {
                    crate::log_notice!("voice: Listen refused while busy, playing the error tone");
                    self.error_tone();
                }
                actions.extend(started);
            }
            actions.extend(self.pipeline.tick(now, mode));
            actions.extend(self.feed_announcement(now));
            actions.extend(self.watch_playback(now));
            if actions.into_iter().any(|action| self.apply(action).is_err()) {
                failed = true;
                break;
            }
            self.manage_listener(mode);
            let actions = self.manage_microphone(now, mode);
            if actions.into_iter().any(|action| self.apply(action).is_err()) {
                failed = true;
                break;
            }
            let stage = self.pipeline.streaming_stage();
            if stage != self.levels_stage {
                self.report_levels();
                self.levels_stage = stage;
                self.levels_run = if stage == Some("speech") { self.run.as_ref().map(Run::id) } else { None };
            }
            if self.run.is_some() && !self.pipeline.in_conversation() {
                self.finish_run();
            }
            self.device.voice.report_session(&self.control, self.status(mode), self.pipeline.streaming());
            self.hold_speaker();
        }
        self.inbox.close();
        let unheard = self.device.voice.close_session() != self.listen_requests;
        let cut = self.pipeline.press_answered();
        self.release_devices();
        self.report_levels();
        if let Some(run) = &mut self.run {
            run.fail("disconnected");
        }
        self.finish_run();
        if !failed && self.announcement.take().is_some() {
            crate::log_info!("voice: announcement failed, the session ended");
            failed = self.apply(Action::AnnouncementFinished { success: false }).is_err();
        }
        if !failed {
            failed = refuse_queued_announcements(&self.sender, &self.inbox, &messages).is_err();
        }
        self.control.finish();
        self.device.voice.report_session(&self.control, STATUS_DISCONNECTED, false);
        if failed {
            if !self.control.stopping() {
                crate::log_notice!("voice: cannot reach Home Assistant, closing the connection");
            }
            self.sender.close();
        }
        if cut || unheard {
            crate::log_notice!("voice: Home Assistant left {}, playing the error tone", if cut { "during a Listen run" } else { "before a Listen press was seen" });
            play_error_tone(&self.device);
        }
    }

    fn release_devices(&mut self) {
        self.capture = None;
        self.playback = None;
        self.conversation = None;
        self.announcement_source = None;
    }

    fn report_levels(&mut self) {
        if let Some(summary) = self.levels.finish() {
            let id = self.levels_run.map_or_else(|| "-".to_string(), |id| id.to_string());
            crate::log_info!("voice: run levels id={id} {} {summary}", self.levels_stage.unwrap_or("speech"));
            if let Some(run) = self.run.as_mut().filter(|run| Some(run.id()) == self.levels_run) {
                run.set_levels(summary);
            }
        }
    }

    fn begin_run(&mut self, trigger: Trigger, origin: Instant) {
        self.finish_run();
        self.run = Some(Run::start(trigger, origin, measure::test_directory()));
    }

    fn finish_run(&mut self) {
        if let Some(run) = self.run.take() {
            crate::log_info!("voice: {}", run.finish());
        }
    }

    fn mark(&mut self, stage: Stage) {
        if let Some(run) = &mut self.run {
            run.mark(stage, Instant::now());
        }
    }

    fn fail_run(&mut self, code: &str) {
        if let Some(run) = &mut self.run {
            run.fail(code);
        }
    }

    fn note_event(&mut self, now: Instant, response: &VoiceAssistantEventResponse) {
        if self.pipeline.awaiting_start() && response.event_type != EVENT_RUN_START {
            return;
        }
        if response.event_type == EVENT_WAKE_WORD_END && self.pipeline.streaming_stage() == Some("wake") {
            self.begin_run(Trigger::WakeWord, now);
        }
        let Some(run) = &mut self.run else {
            return;
        };
        match response.event_type {
            EVENT_ERROR => run.fail(&event_value(response, "code")),
            EVENT_RUN_START => run.mark(Stage::RunStart, now),
            EVENT_STT_END => {
                run.mark(Stage::SttEnd, now);
                run.set_stt_text(event_value(response, "text"));
            }
            EVENT_INTENT_END => run.mark(Stage::IntentEnd, now),
            EVENT_TTS_START => {
                run.mark(Stage::TtsStart, now);
                run.set_response_text(event_value(response, "text"));
            }
            EVENT_TTS_STREAM_START => run.mark(Stage::TtsStream, now),
            EVENT_RUN_END => run.mark(Stage::RunEnd, now),
            _ => {}
        }
    }

    fn hold_speaker(&mut self) {
        let talking = self.pipeline.in_conversation() || self.pipeline.announcing();
        if talking != self.conversation.is_some() {
            self.conversation = talking.then(|| self.device.media.speaker().hold());
        }
    }

    fn status(&self, mode: Mode) -> &'static str {
        if mode == Mode::Off {
            STATUS_OFF
        } else if self.microphone_failed {
            STATUS_MICROPHONE
        } else if self.pipeline.in_conversation() {
            STATUS_CONVERSATION
        } else if mode == Mode::Button {
            STATUS_BUTTON
        } else if mode == Mode::PanelWakeWord {
            if self.listener.is_some() {
                STATUS_WAKE_WORD
            } else {
                STATUS_NO_PANEL_WAKE_WORD
            }
        } else if self.pipeline.wake_word_unavailable() {
            STATUS_NO_WAKE_WORD
        } else {
            STATUS_WAKE_WORD
        }
    }

    fn watch_playback(&mut self, now: Instant) -> Vec<Action> {
        let Some(playback) = &mut self.playback else {
            return Vec::new();
        };
        if self.playback_announcement && !self.playback_finishing {
            return Vec::new();
        }
        if self.playback_answer && !self.playback_finishing && now.duration_since(self.last_answer_audio) >= SILENT_ANSWER {
            playback.finish();
            self.playback_finishing = true;
            self.playing_until = self.playing_until.max(now);
        }
        let deadline = if self.playback_finishing { self.playing_until } else { self.playing_until.max(self.last_answer_audio + SILENT_ANSWER) };
        if now < deadline + PLAYBACK_GRACE {
            return Vec::new();
        }
        crate::log_notice!("voice: the speaker does not finish, stopping it");
        self.playback_ended(now, Some("the speaker did not finish"))
    }

    fn playback_ended(&mut self, now: Instant, failure: Option<&str>) -> Vec<Action> {
        self.playback = None;
        self.playback_chime = false;
        self.chime_held = false;
        if std::mem::take(&mut self.playback_announcement) {
            let source = self.announcement_source.take();
            if let (Some(announcement), Some(source)) = (&mut self.announcement, source) {
                if let Some(failure) = failure {
                    announcement.failed(source.part, failure);
                } else if !self.playback_finishing {
                    announcement.failed(source.part, "the speaker stopped");
                }
            }
            return self.feed_announcement(now);
        }
        let answer = std::mem::take(&mut self.playback_answer);
        if answer {
            self.mark(Stage::PlaybackEnd);
        }
        let actions = self.pipeline.playback_finished(now, answer);
        if std::mem::take(&mut self.pending_error_tone) {
            self.play_sound(audio::error_tone(), true);
        } else if std::mem::take(&mut self.pending_chime) {
            self.play_sound(audio::chime(), true);
            self.playback_chime = self.playback.is_some();
            self.chime_held = self.playback_chime;
        } else if std::mem::take(&mut self.cue_after_chime) && self.pipeline.streaming() {
            self.play_cue();
        }
        actions
    }

    fn receive(&mut self, now: Instant, message: Inbound) -> io::Result<Vec<Action>> {
        match message {
            Inbound::Api(message_type, data) => Ok(self.receive_api(now, message_type, &data)),
            Inbound::MicrophoneEnded(generation) => {
                if generation == self.capture_generation && self.capture.is_some() {
                    self.capture = None;
                    self.microphone_failed = true;
                    self.capture_retry = now + MICROPHONE_RETRY;
                    self.fail_run("microphone");
                    crate::log_notice!("voice: the microphone stopped");
                    return Ok(self.pipeline.microphone_failed(now));
                }
                Ok(Vec::new())
            }
            Inbound::Microphone(generation, mut chunk) => {
                if generation != self.capture_generation || self.capture.is_none() || self.device.voice.muted() {
                    return Ok(Vec::new());
                }
                self.capture_ready = true;
                self.microphone_failed = false;
                let actions = self.hear(now, &chunk);
                if std::mem::take(&mut self.pending_cue) {
                    self.cue();
                }
                if self.pipeline.streaming() {
                    let cue_due = self.pipeline.speech_starting() && cue_plays(self.pipeline.follow_up_run(), self.device.voice.wake_sound());
                    if self.playback.is_some() || cue_due {
                        chunk.fill(0);
                    } else if !self.pipeline.awaiting_start() {
                        if let Some(capture) = &self.capture {
                            capture.start_test_input();
                        }
                    }
                    if self.playback.is_some() || cue_due || now < self.levels_held_until {
                        self.levels.hold(&chunk, self.device.voice.gain());
                    } else {
                        self.levels.add(&chunk, self.device.voice.gain());
                        if self.pipeline.listening(now) && self.speech.add(now, &chunk) {
                            self.pipeline.speech_on_the_panel(now);
                        }
                    }
                    let audio = VoiceAssistantAudio { data: chunk, end: false, ..Default::default() };
                    self.sender.send(message_type::VOICE_ASSISTANT_AUDIO, &audio.encode_to_vec())?;
                }
                Ok(actions)
            }
            Inbound::PlaybackFinished(generation, played) => {
                if generation != self.generation || self.playback.is_none() {
                    return Ok(Vec::new());
                }
                if !played && !self.playback_announcement {
                    crate::log_notice!("voice: the speaker failed during {}", if self.playback_answer { "an answer" } else { "a sound" });
                }
                Ok(self.playback_ended(now, (!played).then_some("the speaker failed")))
            }
        }
    }

    fn receive_api(&mut self, now: Instant, message_type: u16, data: &[u8]) -> Vec<Action> {
        match message_type {
            message_type::VOICE_ASSISTANT_RESPONSE => match VoiceAssistantResponse::decode(data) {
                Ok(response) => {
                    if response.error && self.pipeline.awaiting_start() {
                        crate::log_notice!("voice: Home Assistant refused to start the run");
                        self.fail_run("start-refused");
                    }
                    self.pipeline.response(now, response.error)
                }
                Err(_) => Vec::new(),
            },
            message_type::VOICE_ASSISTANT_EVENT_RESPONSE => match VoiceAssistantEventResponse::decode(data) {
                Ok(response) => {
                    self.note_event(now, &response);
                    let event = event_from(&response);
                    let code = match &event {
                        Event::Error { code } => Some(code.clone()),
                        _ => None,
                    };
                    if let Some(code) = &code {
                        crate::log_notice!("voice: Home Assistant reports {code}");
                    }
                    let awaiting_start = self.pipeline.awaiting_start();
                    let actions = self.pipeline.event(now, event);
                    if let Some(code) = code.as_deref().filter(|_| awaiting_start && actions.contains(&Action::ErrorTone)) {
                        self.fail_run(code);
                    }
                    actions
                }
                Err(_) => Vec::new(),
            },
            message_type::VOICE_ASSISTANT_AUDIO => {
                if let (Ok(audio), Some(playback), true) = (VoiceAssistantAudio::decode(data), &self.playback, self.playback_answer) {
                    if !audio.data.is_empty() {
                        self.last_answer_audio = now;
                        self.playing_until = self.playing_until.max(now) + audio::duration(audio.data.len());
                        playback.write(audio.data);
                    }
                }
                Vec::new()
            }
            message_type::VOICE_ASSISTANT_ANNOUNCE_REQUEST => match VoiceAssistantAnnounceRequest::decode(data) {
                Ok(request) => self.announce(now, &request),
                Err(_) => vec![Action::AnnouncementFinished { success: false }],
            },
            message_type::VOICE_ASSISTANT_TIMER_EVENT_RESPONSE => {
                if VoiceAssistantTimerEventResponse::decode(data).is_ok_and(|timer| timer.event_type == TIMER_FINISHED) {
                    self.ring();
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn hear(&mut self, now: Instant, chunk: &[u8]) -> Vec<Action> {
        let armed = self.pipeline.ready_for_wake_word() && self.playback.is_none() && now >= self.levels_held_until;
        let Some(listener) = &mut self.listener else {
            return Vec::new();
        };
        if let (true, Some(capture)) = (self.pipeline.ready_for_wake_word(), &self.capture) {
            capture.start_test_input();
        }
        match listener.hear(&listener::samples(chunk), armed) {
            Heard::Nothing => Vec::new(),
            Heard::CountingEnded => {
                crate::log_notice!("voice: wake word counting ended, the test flag is gone");
                self.listener = None;
                self.listener_for = None;
                Vec::new()
            }
            Heard::WakeWord(detection) => self.wake_word_heard(now, detection),
        }
    }

    fn wake_word_heard(&mut self, now: Instant, detection: Detection) -> Vec<Action> {
        let actions = self.pipeline.wake_word(now, self.device.voice.active_mode());
        if !actions.iter().any(|action| matches!(action, Action::Start { .. })) {
            return actions;
        }
        crate::log_info!("voice: wake word {} heard on the panel, probability {:.2}, cutoff {:.2}", detection.id, detection.probability, detection.cutoff);
        self.chime_held = false;
        if let Some(capture) = &self.capture {
            capture.pause_test_input();
        }
        self.pending_wake = Some((detection.phrase, now));
        actions
    }

    fn manage_listener(&mut self, mode: Mode) {
        if mode != Mode::PanelWakeWord {
            self.listener = None;
            self.listener_for = None;
            return;
        }
        if self.listener.as_ref().is_some_and(Listener::counting) {
            return;
        }
        let active = self.device.voice.wake_words();
        if self.listener_for.as_ref() == Some(&active) {
            return;
        }
        self.listener_for = Some(active.clone());
        self.listener = None;
        let directory = Path::new(listener::MODEL_DIRECTORY);
        let counter = measure::wake_count_files().map(|(counts, flag)| Counter::new(counts, flag));
        let ids = match counter {
            Some(_) => listener::installed_wake_words(directory).into_iter().map(|word| word.id).collect(),
            None => active,
        };
        let (words, problems) = listener::load(directory, &ids);
        for problem in problems {
            crate::log_warning!("voice: cannot load the wake word {problem}");
        }
        if words.is_empty() {
            return;
        }
        if counter.is_some() {
            crate::log_notice!("voice: counting wake words only for a test, no run starts on a detection");
        }
        let mut listener = Listener::new(words, counter);
        crate::log_info!("voice: listening on the panel for {}", listener.ids().join(", "));
        if let Some(capture) = &self.capture {
            listener.restart(SETTLE_SAMPLES as u64, capture.injected());
        }
        self.listener = Some(listener);
    }

    fn cue(&mut self) {
        if self.chime_held {
            self.cue_after_chime = true;
        } else {
            self.play_cue();
        }
    }

    fn play_cue(&mut self) {
        self.play_sound(audio::cue(), true);
        if self.playback.is_some() && !self.playback_answer {
            self.mark(Stage::Cue);
        }
    }

    fn announce(&mut self, now: Instant, request: &VoiceAssistantAnnounceRequest) -> Vec<Action> {
        crate::log_info!("voice: announcement{}", if request.preannounce_media_id.is_empty() { "" } else { " with the chime" });
        self.device.screensaver.display_on(&self.device);
        if self.playback_chime {
            self.pending_chime = true;
        }
        self.playback = None;
        self.playback_answer = false;
        self.playback_announcement = false;
        self.playback_chime = false;
        self.chime_held = false;
        self.pending_cue = false;
        self.cue_after_chime = false;
        self.pending_error_tone = false;
        self.fail_run("announcement");
        self.announcement_source = None;
        self.announcement = Some(Announcement::new(now, request));
        let mut actions = self.pipeline.announce(now);
        actions.extend(self.feed_announcement(now));
        actions
    }

    fn feed_announcement(&mut self, now: Instant) -> Vec<Action> {
        let Some(mut announcement) = self.announcement.take() else {
            return Vec::new();
        };
        loop {
            if self.playback_announcement && self.playback_finishing {
                break;
            }
            if announcement.expire(now, self.announcement_source.as_ref().map(|source| source.part)) {
                self.announcement_source = None;
                if self.playback_announcement {
                    self.end_announcement_part();
                    break;
                }
            }
            if self.announcement_source.is_none() {
                self.announcement_source = announcement.next(now, Download::start);
                if self.announcement_source.is_none() {
                    return self.finish_announcement(now, announcement);
                }
            }
            if self.playback_announcement && self.playing_until >= now + announce::LEAD {
                break;
            }
            let Some(source) = &mut self.announcement_source else {
                break;
            };
            let part = source.part;
            match source.receive(now) {
                Received::Nothing => break,
                Received::Data(format, chunk) => self.play_announcement(&mut announcement, part, format, chunk),
                Received::End if !self.playback_announcement => {
                    announcement.failed(part, "no audio");
                    self.announcement_source = None;
                }
                Received::End => self.end_announcement_part(),
                Received::Failed(reason) => {
                    announcement.failed(part, &reason);
                    self.end_announcement_part();
                }
            }
        }
        self.announcement = Some(announcement);
        Vec::new()
    }

    fn play_announcement(&mut self, announcement: &mut Announcement, part: Part, format: Format, chunk: Vec<u8>) {
        if !self.playback_announcement {
            self.playback = None;
            self.playback_chime = false;
            self.chime_held = false;
            self.playback = self.start_playback(format, None);
            self.playback_announcement = self.playback.is_some();
            if !self.playback_announcement {
                announcement.failed(part, "the speaker did not start");
                self.announcement_source = None;
                return;
            }
        }
        self.playing_until = self.playing_until.max(Instant::now()) + audio::duration_in(format, chunk.len());
        if let Some(playback) = &self.playback {
            playback.write(chunk);
        }
    }

    fn end_announcement_part(&mut self) {
        match (&mut self.playback, self.playback_announcement) {
            (Some(playback), true) => {
                playback.finish();
                self.playback_finishing = true;
            }
            _ => self.announcement_source = None,
        }
    }

    fn finish_announcement(&mut self, now: Instant, announcement: Announcement) -> Vec<Action> {
        let success = announcement.succeeded();
        crate::log_info!("voice: announcement {}", if success { "played" } else { "failed" });
        self.pipeline.announcement_finished(now);
        if std::mem::take(&mut self.pending_chime) {
            self.play_sound(audio::chime(), true);
            self.playback_chime = self.playback.is_some();
            self.chime_held = self.playback_chime;
        } else if !success {
            self.play_sound(audio::error_tone(), true);
        }
        vec![Action::AnnouncementFinished { success }]
    }

    fn ring(&mut self) {
        self.device.screensaver.display_on(&self.device);
        if self.playback_answer || self.pipeline.announcing() {
            self.pending_chime = true;
        } else {
            self.play_sound(audio::chime(), true);
            self.playback_chime = self.playback.is_some();
        }
    }

    fn play_sound(&mut self, sound: Vec<u8>, replace: bool) {
        if self.pipeline.announcing() || (self.playback.is_some() && (self.playback_answer || !replace)) {
            return;
        }
        self.playback = None;
        self.playback_chime = false;
        self.chime_held = false;
        if let Some(mut playback) = self.start_playback(audio::VOICE_FORMAT, None) {
            self.playing_until = Instant::now() + audio::duration(sound.len());
            playback.write(sound);
            playback.finish();
            self.playback = Some(playback);
            self.playback_answer = false;
            self.playback_finishing = true;
        }
    }

    fn error_tone(&mut self) {
        let announcing = self.pipeline.announcing();
        match tone_timing(self.playback.is_some() || announcing, self.playback_answer || announcing) {
            ToneTiming::Now => self.play_sound(audio::error_tone(), false),
            ToneTiming::Skip => crate::log_info!("voice: error tone skipped, the answer of this run is playing"),
            ToneTiming::AfterSound => self.pending_error_tone = true,
        }
    }

    fn answer_tap(&self) -> Option<std::fs::File> {
        let path = self.run.as_ref()?.answer_file()?;
        std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|error| crate::log_warning!("voice: cannot create the test answer: {error}")).ok()
    }

    fn start_playback(&mut self, format: Format, tap: Option<std::fs::File>) -> Option<Playback> {
        self.generation += 1;
        let generation = self.generation;
        let inbox = self.inbox.clone();
        self.playing_until = Instant::now();
        self.playback_finishing = false;
        let speaker = self.device.media.speaker().claim();
        match Playback::start(speaker, format, tap, move |_: &AtomicBool, played: bool| inbox.post(Inbound::PlaybackFinished(generation, played))) {
            Ok(playback) => Some(playback),
            Err(error) => {
                crate::log_notice!("voice: cannot start the speaker: {error}");
                None
            }
        }
    }

    fn apply(&mut self, action: Action) -> std::io::Result<()> {
        match action {
            Action::Start { flags, conversation_id } => {
                self.speech.clear();
                self.pending_cue = false;
                self.cue_after_chime = false;
                let press = self.pending_press.take();
                let wake = self.pending_wake.take();
                let mut wake_word_phrase = String::new();
                if flags & FLAG_USE_WAKE_WORD == 0 {
                    self.pending_error_tone = false;
                    let (trigger, origin) = match (wake, press) {
                        (Some((phrase, heard)), _) => {
                            self.conversation_wake_word = phrase.clone();
                            wake_word_phrase = phrase;
                            (Trigger::PanelWakeWord, heard)
                        }
                        (None, Some(press)) => {
                            self.conversation_wake_word.clear();
                            (Trigger::Button, press)
                        }
                        (None, None) => {
                            wake_word_phrase = self.conversation_wake_word.clone();
                            (Trigger::Continue, Instant::now())
                        }
                    };
                    self.begin_run(trigger, origin);
                    if let (Some(run), Some(capture), Trigger::PanelWakeWord) = (&mut self.run, &self.capture, trigger) {
                        run.set_injected(capture.injected());
                    }
                } else {
                    self.finish_run();
                }
                self.request(true, flags, conversation_id, wake_word_phrase)
            }
            Action::Stop => {
                self.pending_cue = false;
                self.cue_after_chime = false;
                self.request(false, 0, String::new(), String::new())
            }
            Action::EndAudio => {
                self.mark(Stage::SpeechEnd);
                let audio = VoiceAssistantAudio { end: true, ..Default::default() };
                self.sender.send(message_type::VOICE_ASSISTANT_AUDIO, &audio.encode_to_vec())
            }
            Action::StartPlayback => {
                if std::mem::take(&mut self.playback_chime) {
                    self.pending_chime = true;
                }
                self.chime_held = false;
                self.playback = None;
                self.last_answer_audio = Instant::now();
                let tap = self.answer_tap();
                self.playback = self.start_playback(audio::VOICE_FORMAT, tap);
                self.playback_answer = self.playback.is_some();
                if let (Some(run), Some(playback)) = (&mut self.run, &self.playback) {
                    run.watch_first_audio(playback.first_written());
                }
                if self.playback.is_none() {
                    self.pending_chime = false;
                    for action in self.pipeline.playback_finished(Instant::now(), true) {
                        self.apply(action)?;
                    }
                }
                Ok(())
            }
            Action::Cue | Action::FollowUpCue => {
                if cue_plays(action == Action::FollowUpCue, self.device.voice.wake_sound()) {
                    if self.capture_ready {
                        self.cue();
                    } else {
                        self.pending_cue = true;
                    }
                } else if self.playback_chime && !self.chime_held {
                    self.playback = None;
                    self.playback_chime = false;
                }
                Ok(())
            }
            Action::ErrorTone => {
                self.fail_run("timeout");
                self.error_tone();
                Ok(())
            }
            Action::CheckSpeech => {
                let check = self.speech.check();
                if check.last_speech.is_some() {
                    crate::log_info!("voice: speech heard only on the panel ({check}), ending the stream after {:.1} s of quiet", TRAILING_QUIET.as_secs_f64());
                } else {
                    self.fail_run("no-speech");
                    crate::log_info!("voice: no speech in {:.1} s ({check}), ending the run", OPEN_MICROPHONE.as_secs_f64());
                }
                for action in self.pipeline.speech_checked(Instant::now(), check.last_speech) {
                    self.apply(action)?;
                }
                Ok(())
            }
            Action::AnswerFinished => {
                let finished = VoiceAssistantAnnounceFinished { success: true };
                self.sender.send(message_type::VOICE_ASSISTANT_ANNOUNCE_FINISHED, &finished.encode_to_vec())
            }
            Action::AnnouncementFinished { success } => {
                let finished = VoiceAssistantAnnounceFinished { success };
                self.sender.send(message_type::VOICE_ASSISTANT_ANNOUNCE_FINISHED, &finished.encode_to_vec())
            }
            Action::EndPlayback => {
                if let Some(playback) = &mut self.playback {
                    playback.finish();
                    self.playback_finishing = true;
                }
                Ok(())
            }
            Action::WakeDisplay => {
                self.device.screensaver.display_on(&self.device);
                Ok(())
            }
        }
    }

    fn request(&self, start: bool, flags: u32, conversation_id: String, wake_word_phrase: String) -> std::io::Result<()> {
        let request = VoiceAssistantRequest {
            start,
            conversation_id,
            flags,
            wake_word_phrase,
            audio_settings: start.then_some(VoiceAssistantAudioSettings { noise_suppression_level: 0, auto_gain: 0, volume_multiplier: 1.0 }),
            ..Default::default()
        };
        self.sender.send(message_type::VOICE_ASSISTANT_REQUEST, &request.encode_to_vec())
    }

    fn manage_microphone(&mut self, now: Instant, mode: Mode) -> Vec<Action> {
        let wanted = microphone_wanted(self.device.voice.muted(), mode, self.listener.is_some(), self.pipeline.wants_microphone());
        let injected_for_another_mode = self.capture_mode != mode && self.capture.as_ref().is_some_and(|capture| capture.injected());
        if !wanted || injected_for_another_mode {
            self.capture = None;
            return Vec::new();
        }
        if self.capture.is_some() {
            return Vec::new();
        }
        if now < self.capture_retry && mode.listens_continuously() {
            if !self.microphone_failed {
                return Vec::new();
            }
            self.fail_run("microphone");
            return self.pipeline.microphone_failed(now);
        }
        self.capture_generation += 1;
        self.capture_ready = false;
        let generation = self.capture_generation;
        let voice = self.device.voice.clone();
        let chunks = self.inbox.clone();
        let ends = self.inbox.clone();
        let gate = self.device.voice.clone();
        let deliver = move |chunk: Vec<u8>| gate.muted() || chunks.microphone(generation, chunk);
        let ended = move |_: &AtomicBool| ends.post(Inbound::MicrophoneEnded(generation));
        let echo_cancellation = voice.echo_cancellation();
        let injection = match mode {
            Mode::Button => Some(Injection::Command),
            Mode::PanelWakeWord if self.listener.is_some() => Some(Injection::WakeWord),
            _ => None,
        };
        let opened = self.device.voice.unless_muted(|| Capture::open(move || voice.gain(), echo_cancellation, injection, deliver, ended));
        match opened {
            None => Vec::new(),
            Some(Ok(capture)) => {
                if let Some(run) = &mut self.run {
                    run.set_injected(capture.injected());
                }
                if let Some(listener) = &mut self.listener {
                    listener.restart(SETTLE_SAMPLES as u64, capture.injected());
                }
                self.capture_mode = mode;
                self.capture = Some(capture);
                Vec::new()
            }
            Some(Err(error)) => {
                self.fail_run("microphone");
                crate::log_warning!("voice: cannot open the microphone: {error}");
                self.microphone_failed = true;
                self.capture_retry = now + MICROPHONE_RETRY;
                self.pipeline.microphone_failed(now)
            }
        }
    }
}

fn muted_this_turn(muted: bool, seen: &mut u64, mutings: u64) -> bool {
    muted || std::mem::replace(seen, mutings) != mutings
}

fn microphone_wanted(muted: bool, mode: Mode, listener: bool, run_wants_it: bool) -> bool {
    !muted && (mode == Mode::WakeWord || (mode == Mode::PanelWakeWord && listener) || run_wants_it)
}

pub fn play_error_tone(device: &Device) {
    play_aside(device, audio::error_tone());
}

pub fn play_aside(device: &Device, sound: Vec<u8>) {
    let speaker = device.media.speaker().clone();
    let spawned = thread::Builder::new().name("voice-tone".into()).spawn(move || {
        let Some(claim) = speaker.claim_unless_busy() else {
            crate::log_info!("voice: a sound was skipped, another voice sound is playing");
            return;
        };
        let deadline = Instant::now() + audio::duration(sound.len()) + PLAYBACK_GRACE;
        let (done, finished) = mpsc::channel();
        match Playback::start(claim, audio::VOICE_FORMAT, None, move |_: &AtomicBool, _: bool| {
            let _ = done.send(());
        }) {
            Ok(mut playback) => {
                playback.write(sound);
                playback.finish();
                while Instant::now() < deadline && !speaker.wanted() {
                    if !matches!(finished.recv_timeout(TONE_POLL), Err(RecvTimeoutError::Timeout)) {
                        break;
                    }
                }
            }
            Err(error) => crate::log_notice!("voice: cannot start the speaker: {error}"),
        }
    });
    if let Err(error) = spawned {
        crate::log_notice!("voice: cannot play a sound: {error}");
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ToneTiming {
    Now,
    Skip,
    AfterSound,
}

fn tone_timing(playing: bool, answer: bool) -> ToneTiming {
    match (playing, answer) {
        (false, _) => ToneTiming::Now,
        (true, true) => ToneTiming::Skip,
        (true, false) => ToneTiming::AfterSound,
    }
}

fn cue_plays(follow_up: bool, wake_sound: bool) -> bool {
    follow_up || wake_sound
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::VoiceAssistantEventData;

    fn listening(mode: Mode, now: Instant) -> Pipeline {
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, true);
        assert!(!pipeline.listen(now, mode).is_empty());
        assert!(pipeline.response(now, false).is_empty());
        pipeline.event(now, Event::RunStart);
        assert!(pipeline.wants_microphone());
        pipeline
    }

    fn turn(pipeline: &mut Pipeline, now: Instant, voice: &Voice, seen: &mut u64, mode: Mode) -> (Vec<Action>, bool) {
        let muted = muted_this_turn(voice.muted(), seen, voice.mutings());
        let mode = if muted { Mode::Off } else { mode };
        let actions = pipeline.tick(now, mode);
        (actions, microphone_wanted(voice.muted(), mode, true, pipeline.wants_microphone()))
    }

    #[test]
    fn a_mute_stops_a_listen_run_and_closes_the_microphone_in_every_mode() {
        let now = Instant::now();
        for mode in [Mode::Button, Mode::WakeWord, Mode::PanelWakeWord] {
            let voice = Voice::unmuted();
            let mut seen = voice.mutings();
            let mut pipeline = listening(mode, now);
            assert!(turn(&mut pipeline, now, &voice, &mut seen, mode).1);
            voice.choose_mute(true);
            assert_eq!(turn(&mut pipeline, now, &voice, &mut seen, mode), (vec![Action::Stop], false));
            assert_eq!(turn(&mut pipeline, now + Duration::from_secs(10), &voice, &mut seen, mode), (vec![], false));
            for listener in [false, true] {
                for run_wants_it in [false, true] {
                    assert!(!microphone_wanted(true, mode, listener, run_wants_it));
                }
            }
        }
    }

    #[test]
    fn a_quick_mute_and_unmute_between_two_turns_still_stops_the_run() {
        let now = Instant::now();
        let voice = Voice::unmuted();
        let mut seen = voice.mutings();
        let mut pipeline = listening(Mode::Button, now);
        voice.choose_mute(true);
        voice.choose_mute(false);
        assert!(!voice.muted());
        assert_eq!(turn(&mut pipeline, now, &voice, &mut seen, Mode::Button), (vec![Action::Stop], false));
        assert_eq!(turn(&mut pipeline, now, &voice, &mut seen, Mode::Button), (vec![], false));
        assert!(!pipeline.wants_microphone());
    }

    #[test]
    fn a_mute_ends_a_follow_up_and_no_new_one_starts() {
        let now = Instant::now();
        let voice = Voice::unmuted();
        let mut seen = voice.mutings();
        let mut pipeline = listening(Mode::Button, now);
        pipeline.event(now, Event::SpeechEnd);
        pipeline.event(now, Event::IntentEnd { conversation_id: "c1".into(), continue_conversation: true });
        pipeline.event(now, Event::RunEnd);
        voice.choose_mute(true);
        assert_eq!(turn(&mut pipeline, now, &voice, &mut seen, Mode::Button), (vec![], false));
        voice.choose_mute(false);
        assert_eq!(turn(&mut pipeline, now + Duration::from_secs(10), &voice, &mut seen, Mode::Button), (vec![], false));
    }

    #[test]
    fn listen_while_muted_starts_no_run() {
        let now = Instant::now();
        let voice = Voice::unmuted();
        let mut seen = voice.mutings();
        voice.choose_mute(true);
        let mode = if muted_this_turn(voice.muted(), &mut seen, voice.mutings()) { Mode::Off } else { Mode::Button };
        let mut pipeline = Pipeline::new(now);
        assert!(pipeline.listen(now, mode).is_empty());
        assert!(!pipeline.wants_microphone());
    }

    #[test]
    fn a_mute_waits_for_an_open_in_progress_and_the_next_open_is_refused() {
        let voice = Voice::unmuted();
        let (opening, opened) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let opener = {
            let voice = voice.clone();
            thread::spawn(move || {
                voice.unless_muted(|| {
                    opening.send(()).unwrap();
                    released.recv().unwrap();
                })
            })
        };
        opened.recv().unwrap();
        let muter = {
            let voice = voice.clone();
            thread::spawn(move || voice.choose_mute(true))
        };
        thread::sleep(Duration::from_millis(100));
        assert!(!voice.muted());
        release.send(()).unwrap();
        assert_eq!(opener.join().unwrap(), Some(()));
        assert!(muter.join().unwrap());
        assert!(voice.muted());
        assert_eq!(voice.mutings(), 1);
        assert_eq!(voice.unless_muted(|| ()), None);
    }

    fn response(event_type: i32, data: &[(&str, &str)]) -> VoiceAssistantEventResponse {
        VoiceAssistantEventResponse {
            event_type,
            data: data.iter().map(|(name, value)| VoiceAssistantEventData { name: (*name).into(), value: (*value).into() }).collect(),
        }
    }

    #[test]
    fn the_error_tone_waits_for_a_sound_and_is_skipped_only_behind_the_answer() {
        assert_eq!(tone_timing(false, false), ToneTiming::Now);
        assert_eq!(tone_timing(true, false), ToneTiming::AfterSound);
        assert_eq!(tone_timing(true, true), ToneTiming::Skip);
    }

    #[test]
    fn a_follow_up_cue_plays_even_with_the_wake_sound_off() {
        assert!(cue_plays(true, false));
        assert!(cue_plays(true, true));
        assert!(cue_plays(false, true));
        assert!(!cue_plays(false, false));
    }

    #[test]
    fn maps_home_assistant_events() {
        assert_eq!(event_from(&response(0, &[("code", "no_wake_word"), ("message", "x")])), Event::Error { code: "no_wake_word".into() });
        assert_eq!(event_from(&response(1, &[])), Event::RunStart);
        assert_eq!(event_from(&response(2, &[])), Event::RunEnd);
        assert_eq!(event_from(&response(8, &[("url", "http://x")])), Event::TtsEnd { has_audio: true });
        assert_eq!(event_from(&response(10, &[])), Event::WakeWordEnd);
        assert_eq!(event_from(&response(11, &[])), Event::SpeechStart);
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
        assert_eq!(event_from(&response(3, &[])), Event::Other);
    }

    #[test]
    fn queued_announcements_are_refused_and_later_ones_turned_away() {
        let (sender, mut client) = Sender::connected_for_test();
        let (inbox, messages) = Inbox::new();
        assert!(inbox.api(message_type::VOICE_ASSISTANT_AUDIO, &[1, 2]));
        assert!(inbox.api(message_type::VOICE_ASSISTANT_ANNOUNCE_REQUEST, &[]));
        refuse_queued_announcements(&sender, &inbox, &messages).unwrap();
        assert!(!inbox.api(message_type::VOICE_ASSISTANT_ANNOUNCE_REQUEST, &[]));
        assert_eq!(messages.try_iter().count(), 0);
        sender.close();
        let mut written = Vec::new();
        std::io::Read::read_to_end(&mut client, &mut written).unwrap();
        let refusal = VoiceAssistantAnnounceFinished { success: false }.encode_to_vec();
        let mut expected = vec![0x00, refusal.len() as u8, message_type::VOICE_ASSISTANT_ANNOUNCE_FINISHED as u8];
        expected.extend_from_slice(&refusal);
        assert_eq!(written, expected);
    }

    #[test]
    fn the_inbox_never_blocks_and_bounds_microphone_chunks_and_home_assistant_bytes() {
        let (inbox, messages) = Inbox::new();
        let chunk = [0u8; 1024];
        let fitting = API_QUEUE_BYTES / queued_size(&chunk);
        for index in 0..fitting {
            assert!(inbox.api(message_type::VOICE_ASSISTANT_AUDIO, &chunk), "message {index} was refused");
        }
        assert!(!inbox.api(message_type::VOICE_ASSISTANT_AUDIO, &chunk));
        for _ in 0..MICROPHONE_QUEUE * 2 {
            assert!(inbox.microphone(1, vec![0; 4]));
        }
        inbox.post(Inbound::PlaybackFinished(1, true));
        let received: Vec<Inbound> = messages.try_iter().collect();
        let microphone = received.iter().filter(|message| matches!(message, Inbound::Microphone(..))).count();
        assert_eq!(received.len(), fitting + MICROPHONE_QUEUE + 1);
        assert_eq!(microphone, MICROPHONE_QUEUE);
        for message in &received {
            inbox.taken(message);
        }
        assert!(inbox.api(message_type::VOICE_ASSISTANT_AUDIO, &[0]));
        assert!(inbox.microphone(1, vec![0; 4]));
        drop(messages);
        assert!(!inbox.api(message_type::VOICE_ASSISTANT_AUDIO, &[0]));
        assert!(!inbox.microphone(1, vec![0; 4]));
    }

    #[test]
    fn empty_home_assistant_messages_count_against_the_budget() {
        let (inbox, messages) = Inbox::new();
        let fitting = API_QUEUE_BYTES / queued_size(&[]);
        assert!((0..fitting).all(|_| inbox.api(message_type::VOICE_ASSISTANT_RESPONSE, &[])));
        assert!(!inbox.api(message_type::VOICE_ASSISTANT_RESPONSE, &[]));
        assert_eq!(messages.try_iter().count(), fitting);
    }

    #[test]
    fn the_dropping_notice_is_rearmed_only_once_the_queue_is_half_empty() {
        let (inbox, messages) = Inbox::new();
        let chunk = [0u8; 1024];
        while inbox.api(message_type::VOICE_ASSISTANT_AUDIO, &chunk) {}
        assert!(inbox.queued.dropping.load(Ordering::SeqCst));
        let mut received = messages.try_iter();
        inbox.taken(&received.next().unwrap());
        assert!(inbox.api(message_type::VOICE_ASSISTANT_AUDIO, &chunk));
        assert!(inbox.queued.dropping.load(Ordering::SeqCst));
        for message in received {
            inbox.taken(&message);
        }
        assert!(!inbox.queued.dropping.load(Ordering::SeqCst));
    }

    fn wait_until_stopped(control: &Control) {
        while !control.stopping() {
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn holds_the_microphone(
        voice: &Voice,
        microphone: &Arc<AtomicBool>,
        status: &'static str,
        exit: impl FnOnce() + Send + 'static,
        report: mpsc::Sender<bool>,
    ) -> impl FnOnce(Arc<Control>, bool) + Send + 'static {
        let voice = voice.clone();
        let microphone = microphone.clone();
        move |control, run| {
            if !run {
                return;
            }
            let busy = microphone.swap(true, Ordering::SeqCst);
            voice.report_session(&control, status, true);
            report.send(busy).unwrap();
            wait_until_stopped(&control);
            exit();
            microphone.store(false, Ordering::SeqCst);
            voice.report_session(&control, STATUS_DISCONNECTED, false);
        }
    }

    #[test]
    fn a_reconnect_starts_the_new_session_only_after_the_one_holding_the_microphone_ended() {
        let voice = Voice::unmuted();
        let microphone = Arc::new(AtomicBool::new(false));
        let (old_report, old_reports) = mpsc::channel();
        let (old_exit, old_exits) = mpsc::channel::<()>();
        let (old_control, old_worker) = launch(&voice, holds_the_microphone(&voice, &microphone, STATUS_WAKE_WORD, move || old_exits.recv().unwrap(), old_report)).unwrap();
        assert!(!old_reports.recv().unwrap());
        assert_eq!(voice.status(), STATUS_WAKE_WORD);

        let (new_report, new_reports) = mpsc::channel();
        let (go, started) = mpsc::channel::<()>();
        let new_voice = voice.clone();
        let new_microphone = microphone.clone();
        let (new_control, new_worker) = launch(&voice, move |control, _| {
            let busy = new_microphone.swap(true, Ordering::SeqCst);
            new_report.send(busy).unwrap();
            started.recv().unwrap();
            new_voice.report_session(&control, STATUS_BUTTON, true);
            new_report.send(false).unwrap();
            wait_until_stopped(&control);
            new_microphone.store(false, Ordering::SeqCst);
            new_voice.report_session(&control, STATUS_DISCONNECTED, false);
        })
        .unwrap();
        assert!(old_control.stopping());
        assert!(new_reports.recv_timeout(Duration::from_millis(200)).is_err(), "the new session started before the old one ended");
        old_exit.send(()).unwrap();
        assert!(!new_reports.recv().unwrap(), "the new session found the microphone still open");
        old_worker.join().unwrap();
        assert_eq!(voice.status(), STATUS_DISCONNECTED);
        assert!(!voice.streaming());

        go.send(()).unwrap();
        new_reports.recv().unwrap();
        assert_eq!(voice.status(), STATUS_BUTTON);

        new_control.stop();
        new_worker.join().unwrap();
        assert_eq!(voice.status(), STATUS_DISCONNECTED);
        assert!(!voice.streaming());
    }

    #[test]
    fn sessions_replaced_in_a_row_start_in_order() {
        let voice = Voice::unmuted();
        let microphone = Arc::new(AtomicBool::new(false));
        let (first_report, first_reports) = mpsc::channel();
        let (first_exit, first_exits) = mpsc::channel::<()>();
        let (_first, first_worker) = launch(&voice, holds_the_microphone(&voice, &microphone, STATUS_WAKE_WORD, move || first_exits.recv().unwrap(), first_report)).unwrap();
        assert!(!first_reports.recv().unwrap());
        let (second_report, second_reports) = mpsc::channel();
        let (second, second_worker) = launch(&voice, holds_the_microphone(&voice, &microphone, STATUS_BUTTON, || {}, second_report)).unwrap();
        let (third_report, third_reports) = mpsc::channel();
        let (third, third_worker) = launch(&voice, holds_the_microphone(&voice, &microphone, STATUS_OFF, || {}, third_report)).unwrap();
        assert!(second.stopping());
        first_exit.send(()).unwrap();
        assert!(!third_reports.recv().unwrap(), "the third session found the microphone still open");
        first_worker.join().unwrap();
        second_worker.join().unwrap();
        assert!(second_reports.try_recv().is_err(), "a replaced session ran after it was stopped");
        assert_eq!(voice.status(), STATUS_OFF);
        third.stop();
        third_worker.join().unwrap();
        assert_eq!(voice.status(), STATUS_DISCONNECTED);
    }

    #[test]
    fn a_session_stopped_while_it_waits_for_its_predecessor_never_runs() {
        let voice = Voice::unmuted();
        let microphone = Arc::new(AtomicBool::new(false));
        let (first_report, first_reports) = mpsc::channel();
        let (first_exit, first_exits) = mpsc::channel::<()>();
        let (_first, first_worker) = launch(&voice, holds_the_microphone(&voice, &microphone, STATUS_WAKE_WORD, move || first_exits.recv().unwrap(), first_report)).unwrap();
        assert!(!first_reports.recv().unwrap());
        let (second_report, second_reports) = mpsc::channel();
        let (second, second_worker) = launch(&voice, holds_the_microphone(&voice, &microphone, STATUS_BUTTON, || {}, second_report)).unwrap();
        second.stop();
        first_exit.send(()).unwrap();
        first_worker.join().unwrap();
        second_worker.join().unwrap();
        assert!(second_reports.recv().is_err(), "a released session ran");
        assert_eq!(voice.status(), STATUS_DISCONNECTED);
    }

    #[test]
    fn launch_tells_a_session_stopped_before_it_ran_that_it_may_not_run() {
        let voice = Voice::unmuted();
        let microphone = Arc::new(AtomicBool::new(false));
        let (first_report, first_reports) = mpsc::channel();
        let (first_exit, first_exits) = mpsc::channel::<()>();
        let (_first, first_worker) = launch(&voice, holds_the_microphone(&voice, &microphone, STATUS_WAKE_WORD, move || first_exits.recv().unwrap(), first_report)).unwrap();
        assert!(!first_reports.recv().unwrap());
        let (ran, runs) = mpsc::channel();
        let (second, second_worker) = launch(&voice, move |_, run| ran.send(run).unwrap()).unwrap();
        second.stop();
        first_exit.send(()).unwrap();
        first_worker.join().unwrap();
        second_worker.join().unwrap();
        assert_eq!(runs.try_iter().collect::<Vec<_>>(), [false]);
    }

    #[test]
    fn a_session_that_ended_on_its_own_is_not_stopped_again() {
        let voice = Voice::unmuted();
        let report = voice.clone();
        let (first, worker) = launch(&voice, move |control, _| report.report_session(&control, STATUS_BUTTON, false)).unwrap();
        worker.join().unwrap();
        assert_eq!(voice.status(), STATUS_DISCONNECTED);
        let (second, worker) = launch(&voice, |control, _| wait_until_stopped(&control)).unwrap();
        assert!(!first.stopping());
        second.stop();
        worker.join().unwrap();
    }

    #[test]
    fn only_the_current_session_reports_the_voice_state() {
        let voice = Voice::unmuted();
        let old = Arc::new(Control::default());
        assert!(voice.replace_session(old.clone()).is_none());
        voice.report_session(&old, STATUS_WAKE_WORD, true);
        let new = Arc::new(Control::default());
        assert!(voice.replace_session(new.clone()).is_some_and(|previous| Arc::ptr_eq(&previous, &old)));
        voice.report_session(&old, STATUS_DISCONNECTED, false);
        voice.end_session(&old);
        assert_eq!(voice.status(), STATUS_WAKE_WORD);
        assert!(voice.streaming());
        voice.report_session(&new, STATUS_BUTTON, false);
        assert_eq!(voice.status(), STATUS_BUTTON);
        voice.end_session(&new);
        voice.report_session(&new, STATUS_DISCONNECTED, false);
        assert_eq!(voice.status(), STATUS_BUTTON);
    }
}
