use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, Once};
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
use crate::sound::SPEAKER_HOLD_OFF;

use super::announce::{self, Announcement, Part, Received, Source};
use super::audio::{self, Capture, Levels, Playback, SpeechDetector};
use super::facts::{Activity, Finish, Microphone, Outcome, Refusal};
use super::badge::{Badge, Cause, Observation as BadgeObservation, Verdict};
use super::fillers::{FillerRun, Skip};
use super::gate::{treat, Gate, Observation, Step, MARGIN};
use super::levels::{self, OutQueue, Tap, OUT_HORIZON};
use super::listener::{self, Counter, Heard, Listener};
use super::measure::{self, Injection, Run, Stage, Trigger};
use super::microphone::{Chunk, Meter, WakeChunk, SETTLE_SAMPLES};
use super::pipeline::{Action, Event, Pipeline, FLAG_USE_WAKE_WORD, OPEN_MICROPHONE, TRAILING_QUIET};
use super::prelude::{self, Ended};
use super::sounds::{self, Sound};
use super::wake::detector::Detection;
use super::{Mode, Sensitivity, Voice, STATUS_BUTTON, STATUS_CONVERSATION, STATUS_DISCONNECTED, STATUS_DISPLAY_OFF, STATUS_MICROPHONE, STATUS_NO_PANEL_WAKE_WORD, STATUS_NO_SCREEN, STATUS_NO_WAKE_WORD, STATUS_OFF, STATUS_WAKE_WORD};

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
const EVENT_INTENT_PROGRESS: i32 = 100;
const TIMER_FINISHED: i32 = 3;

enum Inbound {
    Api(u16, Vec<u8>),
    Microphone(u64, MicrophonePermission, Chunk),
    MicrophoneEnded(u64),
    PlaybackFinished(u64, bool),
    AnswerWritten,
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

    fn microphone(&self, generation: u64, permission: MicrophonePermission, chunk: Chunk) -> bool {
        if !reserve(&self.queued.microphone, 1, MICROPHONE_QUEUE) {
            return true;
        }
        let sent = self.messages.send(Inbound::Microphone(generation, permission, chunk)).is_ok();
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
            Inbound::MicrophoneEnded(_) | Inbound::PlaybackFinished(..) | Inbound::AnswerWritten => {}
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
        self.voice.report_session(&self.control, STATUS_DISCONNECTED);
        self.voice.end_session(&self.control);
        self.control.finish();
    }
}

fn launch(voice: &Voice, body: impl FnOnce(Arc<Control>, bool) + Send + 'static) -> io::Result<(Arc<Control>, JoinHandle<()>)> {
    let control = Arc::new(Control::default());
    let previous = voice.replace_session(control.clone());
    voice.report_session(&control, STATUS_DISCONNECTED);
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

fn requests_reply(response: &VoiceAssistantEventResponse) -> bool {
    response.data.iter().find(|data| data.name == "continue_conversation").is_some_and(|data| data.value == "1")
}

fn answer_tag(response: &VoiceAssistantEventResponse) -> Option<&'static str> {
    let mut fields = response.data.iter().filter(|field| field.name == "text");
    let text = fields.next()?.value.trim_start();
    if fields.next().is_some() {
        return None;
    }
    let (tag, rest) = text.strip_prefix('[')?.split_once(']')?;
    if !rest.starts_with(char::is_whitespace) || rest.trim().is_empty() || rest.contains(['[', ']']) {
        return None;
    }
    match tag {
        "excited" => Some("excited"),
        "whispers" => Some("whispers"),
        "laughs" => Some("laughs"),
        "sighs" => Some("sighs"),
        "curious" => Some("curious"),
        _ => None,
    }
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
            continue_conversation: requests_reply(response),
        },
        EVENT_TTS_STREAM_START => Event::TtsStreamStart,
        EVENT_TTS_STREAM_END => Event::TtsStreamEnd,
        _ => Event::Other,
    }
}

struct CountedRun {
    run: u64,
    model: String,
    started: bool,
    speech: bool,
}

impl CountedRun {
    fn begin(woken_by: Option<String>, run: Option<u64>, listener: Option<&Listener>) -> Option<CountedRun> {
        listener.filter(|listener| listener.counting())?;
        Some(CountedRun { run: run?, model: woken_by?, started: false, speech: false })
    }

    fn event(&mut self, listener: &mut Listener, run: u64, event_type: i32, spoken: bool) {
        if run != self.run {
            return;
        }
        match event_type {
            EVENT_RUN_START if !self.started => {
                self.started = true;
                listener.run_started(&self.model);
            }
            EVENT_STT_END => self.speech |= spoken,
            _ => {}
        }
    }

    fn end(self, listener: &mut Listener, run: u64, failed: bool) {
        if run == self.run && self.started && self.speech && !failed {
            listener.run_heard_speech(&self.model);
        }
    }
}

struct PendingWake {
    id: String,
    phrase: String,
    heard: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MicrophonePermission {
    mutings: u64,
    mode_changes: u64,
    off_transitions: u64,
}

impl MicrophonePermission {
    fn current(voice: &Voice) -> Self {
        Self {
            mutings: voice.mutings(),
            mode_changes: voice.shared.mode_changes.load(Ordering::SeqCst),
            off_transitions: voice.shared.off_transitions.load(Ordering::SeqCst),
        }
    }

    fn update(&mut self, voice: &Voice) -> Option<Finish> {
        let previous = std::mem::replace(self, Self::current(voice));
        if voice.muted() || previous.mutings != self.mutings {
            Some(Finish::Muted)
        } else if previous.off_transitions != self.off_transitions {
            Some(Finish::Off)
        } else {
            None
        }
    }

    fn valid(self, voice: &Voice, control: &Arc<Control>) -> bool {
        let current = voice.shared.session.lock().unwrap().as_ref().is_some_and(|active| Arc::ptr_eq(active, control));
        current && voice.mode() != Mode::Off && !control.stopping() && !voice.muted() && self == Self::current(voice)
    }

    fn send(self, sender: &Sender, voice: &Voice, control: &Arc<Control>, speech: Option<SpeechRun>, stream: Vec<u8>) -> io::Result<()> {
        let audio = VoiceAssistantAudio { data: stream, end: false, ..Default::default() };
        sender.send_if(message_type::VOICE_ASSISTANT_AUDIO, &audio.encode_to_vec(), || {
            self.valid(voice, control) && speech.is_none_or(|run| !run.stop_pending(voice))
        })
    }
}

struct SpeechRun {
    id: u64,
    follows: Option<u64>,
}

impl SpeechRun {
    fn stop_pending(&self, voice: &Voice) -> bool {
        voice.shared.ui.lock().unwrap().stops.iter().any(|&(run, confirmed)| {
            accepts_stop(run, self.id, confirmed != Some(self.id), self.follows)
        })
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
    listener_for: Option<(Vec<String>, Sensitivity)>,
    pending_wake: Option<PendingWake>,
    counted_run: Option<CountedRun>,
    conversation_wake_word: String,
    run_wake_word: String,
    filler: FillerRun,
    levels: Levels,
    speech: SpeechDetector,
    levels_stage: Option<&'static str>,
    levels_held_until: Instant,
    out_queue: Arc<OutQueue>,
    out_run: u64,
    capture_retry: Instant,
    microphone_failed: bool,
    mode: Option<Mode>,
    pending_cue: bool,
    playback: Option<Playback>,
    playback_answer: bool,
    answer_passed: bool,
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
    previews_seen: u64,
    playback_preview: bool,
    conversation: Option<Claim>,
    run: Option<Run>,
    last_ended: Option<u64>,
    pending_press: Option<Instant>,
    levels_run: Option<u64>,
    permission: MicrophonePermission,
    block_sent: bool,
    ended_by: Option<Finish>,
    gate: Gate,
    badge: Badge,
    wake_verdict: Verdict,
    chosen: Mode,
    cue_skipped: bool,
    cue_held: bool,
    run_signed: bool,
    display_held: bool,
}

impl Worker {
    fn new(sender: Sender, device: Device, inbox: Inbox, control: Arc<Control>) -> Self {
        let now = Instant::now();
        let listen_requests = device.voice.open_session();
        let previews_seen = device.voice.preview_requests();
        let permission = MicrophonePermission::current(&device.voice);
        device.voice.take_stops();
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
            counted_run: None,
            conversation_wake_word: String::new(),
            run_wake_word: String::new(),
            filler: FillerRun::default(),
            levels: Levels::new(),
            speech: SpeechDetector::new(),
            levels_stage: None,
            levels_held_until: now,
            out_queue: Arc::new(OutQueue::default()),
            out_run: 0,
            capture_retry: now,
            microphone_failed: false,
            mode: None,
            pending_cue: false,
            playback: None,
            playback_answer: false,
            answer_passed: false,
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
            previews_seen,
            playback_preview: false,
            conversation: None,
            run: None,
            last_ended: None,
            pending_press: None,
            levels_run: None,
            permission,
            block_sent: false,
            ended_by: None,
            gate: Gate::default(),
            badge: Badge::default(),
            wake_verdict: Verdict::Inactive,
            chosen: Mode::Off,
            cue_skipped: false,
            cue_held: false,
            run_signed: false,
            display_held: false,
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
            if self.control.stopping() {
                break;
            }
            let now = Instant::now();
            if self.playback.is_some() {
                self.levels_held_until = now + LEVEL_HOLD_OFF;
            }
            let previous = self.permission;
            let revoked = self.permission.update(&self.device.voice);
            let muted = revoked == Some(Finish::Muted);
            let message = match message {
                Some(Inbound::Microphone(..)) if revoked.is_some() || previous != self.permission => None,
                other => other,
            };
            let mut actions = Vec::new();
            for (run, confirmed) in self.device.voice.take_stops() {
                actions.extend(self.stop_from_panel(now, run, confirmed));
            }
            match message.map(|message| self.receive(now, message)) {
                Some(Ok(received)) => actions.extend(received),
                Some(Err(_)) => {
                    failed = true;
                    break;
                }
                None => {}
            }
            let chosen = if revoked.is_some() { Mode::Off } else { self.device.voice.mode() };
            self.chosen = chosen;
            self.report_facts(&actions);
            let mode = self.pipeline_mode(now);
            let follow_up_stopped = self.pipeline.set_follow_up(now, self.device.voice.follow_up() && !self.run_signed);
            if !follow_up_stopped.is_empty() && self.run.is_some() {
                self.ended_by.get_or_insert(Finish::Stopped);
            }
            actions.extend(follow_up_stopped);
            if self.mode.replace(mode) != Some(mode) {
                self.microphone_failed = false;
            }
            if self.device.voice.listen_requests() != self.listen_requests {
                self.listen_requests = self.device.voice.listen_requests();
                let started = self.pipeline.listen(now, chosen);
                if started.iter().any(|action| matches!(action, Action::Start { .. })) {
                    self.chime_held = false;
                    self.pending_press = Some(self.device.voice.last_listen().unwrap_or(now));
                } else if muted {
                    crate::log_notice!("voice: Listen refused while muted");
                    self.device.voice.refuse(Refusal::Muted);
                    self.error_tone();
                } else if mode == Mode::Off {
                    crate::log_info!("voice: Listen ignored while off");
                    self.device.voice.refuse(Refusal::Off);
                } else if self.pipeline.announcing() {
                    crate::log_info!("voice: Listen ignored during an announcement");
                } else if self.pipeline.press_answered() {
                    crate::log_info!("voice: Listen ignored, a Listen run is in progress");
                } else {
                    crate::log_notice!("voice: Listen refused while busy, playing the error tone");
                    self.device.voice.refuse(Refusal::Busy);
                    self.error_tone();
                }
                actions.extend(started);
            }
            if self.device.voice.preview_requests() != self.previews_seen {
                self.previews_seen = self.device.voice.preview_requests();
                self.preview();
            }
            if let Some(finish) = ended_by_off(muted, mode, self.run.is_some(), self.pipeline.wants_microphone()) {
                self.ended_by.get_or_insert(finish);
            }
            let mode = self.pipeline_mode(now);
            actions.extend(self.pipeline.tick(now, chosen));
            self.report_facts(&actions);
            actions.extend(self.feed_announcement(now));
            actions.extend(self.watch_playback(now));
            self.play_due_filler(now);
            if !self.device.voice.thinking_sound() {
                self.fade_prelude(Ended::SwitchedOff);
            }
            if actions.into_iter().any(|action| self.apply(action).is_err()) {
                failed = true;
                break;
            }
            self.report_facts(&[]);
            self.send_out_levels(now);
            self.manage_listener(mode);
            let (_, mut actions) = self.gate_step(now, &[]);
            self.hold_display();
            actions.extend(self.manage_microphone(now, mode));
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
            self.device.voice.report_session(&self.control, status_of(chosen, self.microphone_failed, self.pipeline.in_conversation(), self.wake_verdict, self.listener.is_some(), self.pipeline.wake_word_unavailable()));
            self.report_facts(&[]);
            self.device.sound.set_listening(self.capture.is_some() && !self.device.voice.muted());
            self.device.sound.tick(now);
            self.hold_speaker();
        }
        self.inbox.close();
        let unheard = self.device.voice.close_session() != self.listen_requests;
        let cut = self.pipeline.press_answered();
        self.release_devices();
        self.device.sound.set_listening(false);
        self.report_levels();
        if let Some(run) = &mut self.run {
            run.fail("disconnected");
        }
        self.finish_run();
        self.release_indicator();
        if !failed && self.announcement.take().is_some() {
            crate::log_info!("voice: announcement failed, the session ended");
            failed = self.apply(Action::AnnouncementFinished { success: false }).is_err();
        }
        if !failed {
            failed = refuse_queued_announcements(&self.sender, &self.inbox, &messages).is_err();
        }
        self.device.voice.reset_facts(&self.control);
        self.control.finish();
        self.device.voice.report_session(&self.control, STATUS_DISCONNECTED);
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

    fn report_facts(&mut self, pending: &[Action]) {
        if starts_run(pending) {
            return;
        }
        self.wake_verdict_now(Instant::now());
        let pipeline = &self.pipeline;
        let period = self.badge.period();
        let microphone = Microphone::of(pipeline.speech_starting(), pipeline.streaming_stage()).filter(|microphone| *microphone != Microphone::Wake || period.is_some());
        let activity = Activity {
            announcing: pipeline.announcing(),
            answer_heard: self.playback_answer && self.playback.as_ref().is_some_and(|playback| playback.first_written().get().is_some()),
            timer_chime: self.playback_chime && self.playback.is_some(),
            microphone,
            speech_starting: pipeline.speech_starting(),
            block_sent: self.block_sent,
            in_conversation: self.run.is_some() && pipeline.in_conversation(),
        };
        let run = self.run.as_ref().map(Run::id);
        let follow_up = run.is_some() && pipeline.follow_up_run();
        let reply_requested = self.run.as_ref().is_some_and(Run::reply_requested);
        let expression = self.run.as_ref().and_then(Run::expression);
        self.device.voice.update_facts(|facts| {
            facts.expression = expression;
            facts.microphone = microphone;
            facts.badge = period.filter(|_| microphone == Some(Microphone::Wake));
            facts.phase = activity.phase();
            facts.follow_up = follow_up;
            facts.reply_requested = reply_requested;
            facts.run = run.unwrap_or(facts.run);
        });
    }

    fn begin_run(&mut self, trigger: Trigger, origin: Instant) {
        self.finish_run();
        self.device.screensaver.voice_started();
        self.block_sent = false;
        self.run_signed = false;
        self.cue_skipped = false;
        self.cue_held = false;
        let previous = std::mem::take(&mut self.filler);
        if trigger == Trigger::Continue && previous.played {
            self.filler.block();
        }
        self.run = Some(Run::start(trigger, origin, measure::test_directory()));
    }

    fn gate_observation(&self, pending: &[Action]) -> Option<Observation> {
        if starts_run(pending) {
            return None;
        }
        let run = self.run.as_ref()?.id();
        (Microphone::of(self.pipeline.speech_starting(), self.pipeline.streaming_stage()) == Some(Microphone::Speech)).then(|| {
            let (confirmed, left) = self.device.voice.indicator(run);
            Observation { run, follow_up: self.pipeline.follow_up_run(), confirmed, left, display_awake: self.device.display_awake(), streaming: self.pipeline.streaming() && !self.pipeline.awaiting_start() }
        })
    }

    fn signed(&self) -> bool {
        self.gate.signing() && self.device.backlight_sign_active()
    }

    fn gate_step(&mut self, now: Instant, pending: &[Action]) -> (Step, Vec<Action>) {
        let step = self.gate.step(now, self.gate_observation(pending));
        if step.sign_started {
            if self.device.start_backlight_sign() {
                self.gate.sign_written(Instant::now());
                self.run_signed = true;
                crate::log_notice!("voice: no indicator confirmed within {} ms, the backlight sign is on", super::gate::FALLBACK.as_millis());
                if std::mem::take(&mut self.cue_skipped) {
                    self.request_cue();
                }
            } else {
                self.gate.sign_failed();
            }
        }
        if self.cue_held && self.gate.confirmed() {
            self.cue_held = false;
            self.request_cue();
        }
        if step.sign_stopped && self.device.stop_backlight_sign() {
            crate::log_info!("voice: the backlight sign is off");
        }
        let mut actions = Vec::new();
        if step.drop_follow_up {
            crate::log_notice!("voice: follow-up dropped, no indicator");
            self.ended_by.get_or_insert(Finish::Stopped);
            self.cue_held = false;
            actions = self.pipeline.end_follow_up_run(now);
        }
        if step.give_up {
            crate::log_warning!("voice: no indicator and no backlight sign within {} ms, the run ended", 2 * super::gate::FALLBACK.as_millis());
            self.fail_run("no-indicator");
            if !self.end_prelude_with_error() {
                self.error_tone();
            }
            actions.extend(self.pipeline.end_listening_run(now));
        }
        (step, actions)
    }

    fn hold_display(&mut self) {
        let speech = Microphone::of(self.pipeline.speech_starting(), self.pipeline.streaming_stage()) == Some(Microphone::Speech);
        if self.display_held != speech {
            self.display_held = speech;
            self.device.screensaver.hold_for_speech(&self.device, speech);
        }
    }

    fn release_indicator(&mut self) {
        self.gate.step(Instant::now(), None);
        if self.device.stop_backlight_sign() {
            crate::log_info!("voice: the backlight sign is off");
        }
        if std::mem::take(&mut self.display_held) {
            self.device.screensaver.hold_for_speech(&self.device, false);
        }
    }

    fn microphone_wanted_by_run(&self) -> bool {
        self.pipeline.wants_microphone() && !(self.pipeline.follow_up_run() && !self.gate.confirmed())
    }

    fn finish_run(&mut self) {
        if let Some(mut run) = self.run.take() {
            self.device.screensaver.voice_ended();
            run.set_filler_skip(self.filler.skip_reason());
            self.filler.played = run.filler_written();
            if let (Some(counted), Some(listener)) = (self.counted_run.take(), &mut self.listener) {
                counted.end(listener, run.id(), run.failed());
            }
            self.last_ended = Some(run.id());
            self.device.voice.report_outcome(Outcome::ended(run.id(), Finish::of(self.ended_by.take(), run.error())));
            crate::log_info!("voice: {}", run.finish());
        }
    }

    fn mark(&mut self, stage: Stage) {
        if let Some(run) = &mut self.run {
            run.mark(stage, Instant::now());
        }
    }

    fn play_due_filler(&mut self, now: Instant) {
        if self.run.is_none() {
            return;
        }
        if !self.filler.take_due(now) {
            return;
        }
        let voice = &self.device.voice;
        if !voice.filler_words() || !voice.thinking_sound() {
            return self.filler.skip(Skip::Off);
        }
        let Some(playback) = self.playback.as_ref().filter(|playback| playback.preluding()) else {
            return self.filler.skip(Skip::Blocked);
        };
        let Some(pick) = voice.fillers().pick(&self.run_wake_word) else {
            return self.filler.skip(Skip::NoSet);
        };
        playback.play_filler(pick.text, pick.key, pick.samples);
        self.filler.played = true;
    }

    fn fail_run(&mut self, code: &str) {
        self.filler.block();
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
        let run_id = run.id();
        let mut spoken = false;
        if matches!(response.event_type, EVENT_ERROR | EVENT_RUN_END | EVENT_INTENT_END | EVENT_INTENT_PROGRESS | EVENT_TTS_START | EVENT_TTS_END) {
            self.filler.block();
        }
        match response.event_type {
            EVENT_ERROR => run.fail(&event_value(response, "code")),
            EVENT_RUN_START => run.mark(Stage::RunStart, now),
            EVENT_STT_END => {
                run.mark(Stage::SttEnd, now);
                let text = event_value(response, "text");
                spoken = !text.trim().is_empty();
                self.filler.stt_ended(now);
                if spoken {
                    self.device.voice.report_heard(run_id, &text);
                }
                run.set_stt_text(text);
            }
            EVENT_INTENT_END => run.intent_end(now, requests_reply(response)),
            EVENT_TTS_START => {
                run.tts_start(now, answer_tag(response));
                run.set_response_text(event_value(response, "text"));
            }
            EVENT_TTS_STREAM_START => run.mark(Stage::TtsStream, now),
            EVENT_RUN_END => run.mark(Stage::RunEnd, now),
            _ => {}
        }
        if let (Some(counted), Some(listener)) = (&mut self.counted_run, &mut self.listener) {
            counted.event(listener, run_id, response.event_type, spoken);
        }
    }

    fn hold_speaker(&mut self) {
        let talking = self.pipeline.in_conversation() || self.pipeline.announcing();
        if talking != self.conversation.is_some() {
            self.conversation = talking.then(|| self.device.media.speaker().hold());
        }
    }

    fn wake_verdict_now(&mut self, now: Instant) -> Verdict {
        let (confirmed, connected, left, screens) = self.device.voice.wake_badge();
        let observation = BadgeObservation {
            active: self.chosen == Mode::WakeWord,
            lit: super::badge::can_show(self.device.display_lit(), self.device.screensaver.sleep(), crate::clock::known),
            published: self.pipeline.streaming_stage() == Some("wake"),
            confirmed,
            connected,
            left,
            view: (self.device.screensaver.sleep(), screens),
        };
        let verdict = self.badge.step(now, observation);
        if std::mem::replace(&mut self.wake_verdict, verdict) != verdict {
            match verdict {
                Verdict::Dark => crate::log_notice!("voice: the display is dark, the wake word stream to Home Assistant stops"),
                Verdict::Unseen(Cause::Closed) => crate::log_notice!("voice: the panel UI's connection closed, no wake word stream to Home Assistant"),
                Verdict::Unseen(Cause::Late) => crate::log_notice!("voice: no badge confirmed within {} s, no wake word stream to Home Assistant", super::badge::WINDOW.as_secs()),
                Verdict::Confirmed(_) => crate::log_info!("voice: the badge is confirmed, the wake word stream to Home Assistant is open"),
                Verdict::Inactive | Verdict::Awaiting => {}
            }
        }
        verdict
    }

    fn pipeline_mode(&mut self, now: Instant) -> Mode {
        let verdict = self.wake_verdict_now(now);
        self.pipeline.set_wake_allowed(self.chosen != Mode::WakeWord || verdict.streams());
        effective_mode(self.chosen, verdict)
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
        self.playback_preview = false;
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
            self.play_sound(self.sound(Sound::Error), true);
        } else if std::mem::take(&mut self.pending_chime) {
            self.play_chime();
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
            Inbound::Microphone(generation, permission, Chunk { wake, mut stream, captured }) => {
                if generation != self.capture_generation || self.capture.is_none() || permission != self.permission || !permission.valid(&self.device.voice, &self.control) {
                    return Ok(Vec::new());
                }
                self.capture_ready = true;
                self.microphone_failed = false;
                let mut actions = self.hear(now, &wake);
                if std::mem::take(&mut self.pending_cue) {
                    self.cue();
                }
                let (_, gate_actions) = self.gate_step(now, &actions);
                actions.extend(gate_actions);
                let admitted = self.gate.admits(captured, self.device.backlight_sign_active());
                if self.pipeline.streaming() {
                    let stage = self.pipeline.streaming_stage();
                    let speech = stage == Some("speech");
                    let passes = if stage == Some("wake") {
                        let mode = self.mode;
                        match wake_chunk(mode, captured, || self.wake_verdict_now(now)) {
                            Some(passes) => passes,
                            None => return Ok(actions),
                        }
                    } else {
                        admitted || !speech
                    };
                    let cue_due = self.pipeline.speech_starting() && cue_plays(self.pipeline.follow_up_run(), self.device.voice.wake_sound(), self.signed());
                    let treatment = treat(passes, self.mode == Some(Mode::Button), self.playback.is_some() || cue_due, now < self.levels_held_until);
                    if !treatment.send {
                        return Ok(actions);
                    }
                    if treatment.zeroed {
                        stream.fill(0);
                    } else if !self.pipeline.awaiting_start() {
                        self.block_sent |= speech;
                        if let Some(capture) = &self.capture {
                            capture.start_test_input();
                        }
                    }
                    if treatment.analysed {
                        self.levels.add(&stream, self.device.voice.gain());
                        if self.pipeline.listening(now) && self.speech.add(now, &stream) {
                            self.pipeline.speech_on_the_panel(now);
                        }
                    } else {
                        self.levels.hold(&stream, self.device.voice.gain());
                    }
                    if treatment.reported && self.device.voice.levels_wanted() && Microphone::of(self.pipeline.speech_starting(), self.pipeline.streaming_stage()) == Some(Microphone::Speech) {
                        self.device.voice.report_in_level(levels::level_of(&stream));
                    }
                    let run = self.run.as_ref().filter(|_| speech).map(|run| SpeechRun {
                        id: run.id(),
                        follows: if self.pipeline.follow_up_run() { self.last_ended } else { None },
                    });
                    permission.send(&self.sender, &self.device.voice, &self.control, run, stream)?;
                }
                Ok(actions)
            }
            Inbound::AnswerWritten => Ok(Vec::new()),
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
                        self.filler.block();
                        self.answer_passed = true;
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

    fn hear(&mut self, now: Instant, wake: &WakeChunk) -> Vec<Action> {
        let armed = self.pipeline.ready_for_wake_word() && self.playback.is_none() && now >= self.levels_held_until;
        let Some(listener) = &mut self.listener else {
            return Vec::new();
        };
        if let (true, Some(capture)) = (self.pipeline.ready_for_wake_word(), &self.capture) {
            capture.start_test_input();
        }
        match listener.hear(&listener::samples(&wake.0), armed) {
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
        let actions = self.pipeline.wake_word(now, self.chosen);
        if !actions.iter().any(|action| matches!(action, Action::Start { .. })) {
            return actions;
        }
        crate::log_info!("voice: wake word {} heard on the panel, probability {:.2}, cutoff {:.2}", detection.id, detection.probability, detection.cutoff);
        self.chime_held = false;
        if let Some(capture) = &self.capture {
            capture.pause_test_input();
        }
        self.pending_wake = Some(PendingWake { id: detection.id, phrase: detection.phrase, heard: now });
        actions
    }

    fn manage_listener(&mut self, mode: Mode) {
        if mode != Mode::PanelWakeWord {
            self.listener = None;
            self.listener_for = None;
            self.counted_run = None;
            return;
        }
        let active = self.device.voice.wake_words();
        let sensitivity = self.device.voice.wake_sensitivity();
        if self.listener_for.as_ref().is_some_and(|(words, chosen)| *words == active && *chosen == sensitivity) {
            return;
        }
        self.listener_for = Some((active.clone(), sensitivity));
        if let Some(listener) = self.listener.as_mut().filter(|listener| listener.counting()) {
            crate::log_notice!("voice: wake word settings changed while counting, applied to the runs at once: {}", active.join(", "));
            warn_unloaded(listener, &active);
            listener.configure(active, sensitivity);
            return;
        }
        self.listener = None;
        self.counted_run = None;
        let directory = Path::new(listener::MODEL_DIRECTORY);
        let counter = measure::wake_count_files().map(|(counts, flag)| Counter::new(counts, flag));
        let ids = match counter {
            Some(_) => listener::installed_wake_words(directory).into_iter().map(|word| word.id).collect(),
            None => active.clone(),
        };
        let (words, problems) = listener::load(directory, &ids, sensitivity);
        for problem in problems {
            crate::log_warning!("voice: cannot load the wake word {problem}");
        }
        if words.is_empty() {
            return;
        }
        if counter.is_some() {
            crate::log_notice!("voice: counting wake words for a test, every installed model is counted, a detection by an active wake word starts a run as usual (none with injected test input)");
        }
        let mut listener = Listener::new(words, counter, active.clone());
        if listener.counting() {
            warn_unloaded(&listener, &active);
        }
        crate::log_info!("voice: listening on the panel for {}", listener.ids().join(", "));
        if let Some(capture) = &self.capture {
            listener.restart(SETTLE_SAMPLES as u64, capture.injected());
        }
        self.listener = Some(listener);
    }

    fn request_cue(&mut self) {
        if self.capture_ready {
            self.cue();
        } else {
            self.pending_cue = true;
        }
    }

    fn cue(&mut self) {
        if self.chime_held {
            self.cue_after_chime = true;
        } else {
            self.play_cue();
        }
    }

    fn play_cue(&mut self) {
        let sound = if self.pipeline.follow_up_run() { Sound::FollowUp } else { Sound::Wake };
        self.play_sound(self.sound(sound), true);
        if self.playback.is_some() && !self.playback_answer && !self.preluding() {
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
            self.playback = self.start_playback(format, None, true);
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
        self.end_announcement(now, success)
    }

    fn end_announcement(&mut self, now: Instant, success: bool) -> Vec<Action> {
        self.pipeline.announcement_finished(now);
        if std::mem::take(&mut self.pending_chime) {
            self.play_chime();
            self.playback_chime = self.playback.is_some();
            self.chime_held = self.playback_chime;
        } else if !success {
            self.play_sound(self.sound(Sound::Error), true);
        }
        vec![Action::AnnouncementFinished { success }]
    }

    fn stop_from_panel(&mut self, now: Instant, run: u64, confirmed: Option<u64>) -> Vec<Action> {
        let latest = self.device.voice.facts().run;
        let follow_up_unconfirmed = self.run.is_some() && self.pipeline.follow_up_run() && confirmed != Some(latest);
        if !accepts_stop(run, latest, follow_up_unconfirmed, self.last_ended) {
            crate::log_info!("voice: stop for run {run} ignored, the last run is {latest}");
            return Vec::new();
        }
        let plan = stop_plan(self.pipeline.announcing(), self.run.is_some());
        let mut actions = Vec::new();
        let mut stopped = self.stop_chime();
        if plan.announcement {
            self.announcement = None;
            self.announcement_source = None;
            if std::mem::take(&mut self.playback_announcement) {
                self.playback = None;
            }
            actions = self.end_announcement(now, true);
            stopped = true;
        }
        if plan.abort {
            self.filler.block();
            self.ended_by.get_or_insert(Finish::Stopped);
            self.pending_error_tone = false;
            self.stop_answer(now, &mut actions);
            actions.extend(self.pipeline.stop(now));
            stopped = true;
        }
        let cancelled = plan.cancel_follow_up && self.pipeline.cancel_follow_up();
        if stopped {
            crate::log_info!("voice: stopped on the panel");
        }
        if cancelled {
            crate::log_info!("voice: follow-up cancelled on the panel");
        }
        actions
    }

    fn stop_answer(&mut self, now: Instant, actions: &mut Vec<Action>) {
        if !self.playback_answer {
            return;
        }
        if std::mem::take(&mut self.answer_passed) {
            actions.extend(self.playback_ended(now, None));
        } else if let Some(playback) = &mut self.playback {
            playback.finish();
            self.playback_answer = false;
            self.playback_finishing = true;
            self.playing_until = self.playing_until.max(now);
        }
    }

    fn stop_chime(&mut self) -> bool {
        let ringing = self.playback_chime && self.playback.is_some();
        if ringing {
            self.playback = None;
            self.playback_chime = false;
            self.chime_held = false;
        }
        ringing
    }

    fn ring(&mut self) {
        self.device.screensaver.display_on(&self.device);
        if self.playback_answer || self.preluding() || self.pipeline.announcing() {
            self.pending_chime = true;
        } else {
            self.play_chime();
            self.playback_chime = self.playback.is_some();
        }
    }

    fn preview(&mut self) {
        let media_playing = matches!(self.device.media.state(), crate::media::State::Playing | crate::media::State::Announcing);
        let idle = self.run.is_none()
            && (self.playback.is_none() || self.playback_preview)
            && !self.pipeline.announcing()
            && !self.pipeline.in_conversation()
            && !media_playing
            && !self.device.media.speaker().voice_active();
        match (idle, sounds::preview(self.device.voice.sound_set())) {
            (true, Some(preview)) => {
                self.play_sound(preview, self.playback_preview);
                self.playback_preview = self.playback.is_some();
            }
            (true, None) => crate::log_info!("voice: the sound set preview was skipped, the set is not ready"),
            (false, _) => crate::log_info!("voice: the sound set preview was skipped, the panel is busy"),
        }
    }

    fn stop_preview(&mut self) {
        drop_preview(&mut self.playback_preview, &mut self.playback);
    }

    fn sound(&self, sound: Sound) -> Vec<u8> {
        sounds::pcm(self.device.voice.sound_set(), sound)
    }

    fn play_chime(&mut self) {
        let chime = self.sound(Sound::Chime);
        self.play_sound_as(chime, true, true);
    }

    fn play_sound(&mut self, sound: Vec<u8>, replace: bool) {
        self.play_sound_as(sound, replace, false);
    }

    fn play_sound_as(&mut self, sound: Vec<u8>, replace: bool, out: bool) {
        if self.pipeline.announcing() || (self.playback.is_some() && (self.playback_answer || self.preluding() || !replace)) {
            return;
        }
        self.playback = None;
        self.playback_chime = false;
        self.chime_held = false;
        if let Some(mut playback) = self.start_playback(audio::VOICE_FORMAT, None, out) {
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
        match tone_timing(self.playback.is_some() || announcing, self.playback_answer || self.preluding() || announcing) {
            ToneTiming::Now => self.play_sound(self.sound(Sound::Error), false),
            ToneTiming::Skip => crate::log_info!("voice: error tone skipped, the answer of this run is playing"),
            ToneTiming::AfterSound => self.pending_error_tone = true,
        }
    }

    fn answer_tap(&self) -> Option<File> {
        test_file(&self.run.as_ref()?.answer_file()?)
    }

    fn start_playback(&mut self, format: Format, tap: Option<File>, out: bool) -> Option<Playback> {
        let levels = out.then(|| self.out_tap());
        let (speaker, written, finished) = self.next_playback();
        opened(Playback::start(speaker, format, tap, levels, self.device.voice.trouble(), written, finished))
    }

    fn out_tap(&mut self) -> Tap {
        let voice = self.device.voice.clone();
        let inbox = self.inbox.clone();
        self.out_queue = Arc::new(OutQueue::default());
        self.out_run = voice.facts().run;
        Tap {
            wanted: voice.levels_flag(),
            queue: self.out_queue.clone(),
            filler: Arc::new(move |at, until, levels| voice.report_filler(at, until, levels)),
            wake: Arc::new(move || inbox.post(Inbound::AnswerWritten)),
        }
    }

    fn send_out_levels(&mut self, now: Instant) {
        let facts = self.device.voice.facts();
        let keep = self.device.voice.levels_wanted() && facts.phase.carries_out_levels() && facts.run == self.out_run;
        for block in self.out_queue.release(keep, now + OUT_HORIZON) {
            self.device.voice.report_out_level(block.level, block.at);
        }
    }

    fn next_playback(&mut self) -> (Claim, impl Fn() + Send + 'static, impl FnOnce(&AtomicBool, bool) + Send + 'static) {
        self.generation += 1;
        let generation = self.generation;
        let inbox = self.inbox.clone();
        self.playback_preview = false;
        self.playing_until = Instant::now();
        self.playback_finishing = false;
        let speaker = self.device.media.speaker().claim();
        let writing = inbox.clone();
        (speaker, move || writing.post(Inbound::AnswerWritten), move |_: &AtomicBool, played: bool| inbox.post(Inbound::PlaybackFinished(generation, played)))
    }

    fn preluding(&self) -> bool {
        self.playback.as_ref().is_some_and(Playback::preluding)
    }

    fn start_prelude(&mut self) {
        if !self.device.voice.thinking_sound() || self.playback.is_some() || self.pipeline.announcing() || self.chime_held {
            return;
        }
        let set = self.device.voice.sound_set();
        let Some(thinking) = sounds::thinking(set) else {
            crate::log_info!("voice: the thinking sound is not ready");
            return;
        };
        if !prelude::readable() {
            static UNREADABLE: Once = Once::new();
            UNREADABLE.call_once(|| crate::log_notice!("voice: no thinking sound, the state of the speaker cannot be read"));
            return;
        }
        let stream_tap = self.run.as_ref().and_then(Run::stream_file).and_then(|path| test_file(&path));
        let levels = self.out_tap();
        let (speaker, written, finished) = self.next_playback();
        self.playback = opened(Playback::start_prelude(speaker, thinking, set.as_str(), stream_tap, Some(levels), self.device.voice.trouble(), written, finished));
        self.last_answer_audio = Instant::now();
        if let (Some(run), Some(report)) = (&mut self.run, self.playback.as_ref().and_then(Playback::report)) {
            run.watch_prelude(report);
        }
    }

    fn begin_answer_stream(&mut self) {
        if self.playback.as_ref().is_some_and(Playback::take_for_answer) {
            let tap = self.answer_tap();
            if let Some(playback) = &self.playback {
                playback.record_answer(tap);
            }
        } else {
            self.playback = None;
            let tap = self.answer_tap();
            self.playback = self.start_playback(audio::VOICE_FORMAT, tap, true);
        }
    }

    fn fade_prelude(&self, ended: Ended) {
        if let Some(playback) = &self.playback {
            playback.fade_out(ended);
        }
    }

    fn end_prelude_with_error(&mut self) -> bool {
        if !self.preluding() {
            return false;
        }
        let tone = self.sound(Sound::Error);
        let length = audio::duration(tone.len());
        let Some(playback) = &mut self.playback else {
            return false;
        };
        if !playback.end_with(tone) {
            self.playback = None;
            return false;
        }
        playback.finish();
        self.playback_finishing = true;
        self.playing_until = Instant::now() + length;
        true
    }

    fn apply(&mut self, action: Action) -> std::io::Result<()> {
        match action {
            Action::Start { flags, conversation_id } => {
                if flags & FLAG_USE_WAKE_WORD == 0 {
                    self.stop_preview();
                    if self.preluding() {
                        self.playback = None;
                    }
                }
                self.speech.clear();
                self.pending_cue = false;
                self.cue_after_chime = false;
                let press = self.pending_press.take();
                let wake = self.pending_wake.take();
                let mut woken_by = None;
                let mut wake_word_phrase = String::new();
                if flags & FLAG_USE_WAKE_WORD == 0 {
                    self.pending_error_tone = false;
                    let (trigger, origin) = match (wake, press) {
                        (Some(wake), _) => {
                            self.conversation_wake_word = wake.phrase.clone();
                            wake_word_phrase = wake.phrase;
                            woken_by = Some(wake.id);
                            (Trigger::PanelWakeWord, wake.heard)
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
                    self.counted_run = CountedRun::begin(woken_by, self.run.as_ref().map(Run::id), self.listener.as_ref());
                } else {
                    self.finish_run();
                }
                self.run_wake_word.clone_from(&wake_word_phrase);
                self.request(true, flags, conversation_id, wake_word_phrase)
            }
            Action::Stop => {
                self.filler.block();
                self.pending_cue = false;
                self.cue_after_chime = false;
                self.fade_prelude(Ended::RunEnd);
                self.request(false, 0, String::new(), String::new())
            }
            Action::EndAudio => {
                self.mark(Stage::SpeechEnd);
                let audio = VoiceAssistantAudio { end: true, ..Default::default() };
                self.sender.send(message_type::VOICE_ASSISTANT_AUDIO, &audio.encode_to_vec())
            }
            Action::Thinking => {
                if !self.device.voice.filler_words() {
                    self.filler.skip(Skip::Off);
                }
                self.start_prelude();
                Ok(())
            }
            Action::StartPlayback => {
                if std::mem::take(&mut self.playback_chime) {
                    self.pending_chime = true;
                }
                self.chime_held = false;
                self.last_answer_audio = Instant::now();
                self.begin_answer_stream();
                self.playback_answer = self.playback.is_some();
                self.answer_passed = false;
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
                if action == Action::FollowUpCue && !self.gate.confirmed() {
                    self.cue_held = true;
                } else if cue_plays(action == Action::FollowUpCue, self.device.voice.wake_sound(), self.signed()) {
                    self.request_cue();
                } else {
                    self.cue_skipped = true;
                    self.stop_preview();
                    if self.playback_chime && !self.chime_held {
                        self.playback = None;
                        self.playback_chime = false;
                    }
                }
                Ok(())
            }
            Action::ErrorTone => {
                self.fail_run("timeout");
                if !self.end_prelude_with_error() {
                    self.error_tone();
                }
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
                self.filler.block();
                self.fade_prelude(Ended::RunEnd);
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
                self.device.screensaver.voice_wake(&self.device);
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
        let run_wants_it = self.microphone_wanted_by_run();
        let wanted = microphone_wanted(self.device.voice.muted(), mode, self.listener.is_some(), run_wants_it, self.device.sound.enabled());
        let injected = self.capture.as_ref().is_some_and(|capture| capture.injected());
        if !wanted || injected_capture_outlived(injected, self.capture_mode, mode, run_wants_it) {
            self.capture = None;
            return Vec::new();
        }
        if self.capture.is_some() {
            return Vec::new();
        }
        if now < self.capture_retry && (mode.listens_continuously() || !run_wants_it) {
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
        let deliver = move |chunk: Chunk| gate.muted() || chunks.microphone(generation, MicrophonePermission::current(&gate), chunk);
        let ended = move |_: &AtomicBool| ends.post(Inbound::MicrophoneEnded(generation));
        let (sound, speaker, metered) = (self.device.sound.clone(), self.device.media.speaker().clone(), self.device.voice.clone());
        let meter: Meter = Box::new(move |mean_square| {
            if !metered.muted() {
                let now = Instant::now();
                sound.block(now, mean_square, speaker.sounding_within(now, SPEAKER_HOLD_OFF));
            }
        });
        let echo_cancellation = voice.echo_cancellation();
        let trouble = voice.trouble();
        let injection = capture_injection(mode, run_wants_it, self.listener.is_some());
        let opened = self.device.voice.unless_muted(|| Capture::open(move || voice.gain(), echo_cancellation, injection, meter, trouble, deliver, ended));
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

fn opened(playback: io::Result<Playback>) -> Option<Playback> {
    playback.map_err(|error| crate::log_notice!("voice: cannot start the speaker: {error}")).ok()
}

fn test_file(path: &Path) -> Option<File> {
    File::options().create(true).append(true).open(path).map_err(|error| crate::log_warning!("voice: cannot create the test recording: {error}")).ok()
}

fn warn_unloaded(listener: &Listener, active: &[String]) {
    for id in active.iter().filter(|id| !listener.ids().contains(id)) {
        crate::log_warning!("voice: cannot load the wake word {id}: it is not among the counted models, no run starts on it");
    }
}

fn wake_block(verdict: Verdict, captured: Instant) -> Option<bool> {
    match verdict {
        Verdict::Confirmed(at) => Some(captured >= at + MARGIN),
        Verdict::Awaiting => Some(false),
        Verdict::Inactive | Verdict::Dark | Verdict::Unseen(_) => None,
    }
}

fn wake_chunk(mode: Option<Mode>, captured: Instant, verdict: impl FnOnce() -> Verdict) -> Option<bool> {
    if mode != Some(Mode::WakeWord) {
        return None;
    }
    wake_block(verdict(), captured)
}

fn effective_mode(chosen: Mode, verdict: Verdict) -> Mode {
    if chosen == Mode::WakeWord && !verdict.streams() {
        Mode::PanelWakeWord
    } else {
        chosen
    }
}

fn status_of(mode: Mode, microphone_failed: bool, in_conversation: bool, verdict: Verdict, listener: bool, unavailable: bool) -> &'static str {
    if mode == Mode::Off {
        STATUS_OFF
    } else if microphone_failed {
        STATUS_MICROPHONE
    } else if in_conversation {
        STATUS_CONVERSATION
    } else if mode == Mode::WakeWord && verdict == Verdict::Dark {
        STATUS_DISPLAY_OFF
    } else if mode == Mode::WakeWord && matches!(verdict, Verdict::Unseen(_)) {
        STATUS_NO_SCREEN
    } else if mode == Mode::Button {
        STATUS_BUTTON
    } else if mode == Mode::PanelWakeWord {
        if listener {
            STATUS_WAKE_WORD
        } else {
            STATUS_NO_PANEL_WAKE_WORD
        }
    } else if unavailable {
        STATUS_NO_WAKE_WORD
    } else {
        STATUS_WAKE_WORD
    }
}

fn accepts_stop(run: u64, latest: u64, follow_up_unconfirmed: bool, last_ended: Option<u64>) -> bool {
    run == latest || (follow_up_unconfirmed && last_ended == Some(run))
}

#[derive(Debug, PartialEq, Eq)]
struct StopPlan {
    announcement: bool,
    abort: bool,
    cancel_follow_up: bool,
}

fn stop_plan(announcing: bool, run_active: bool) -> StopPlan {
    StopPlan { announcement: announcing, abort: !announcing && run_active, cancel_follow_up: !run_active }
}

fn ended_by_off(muted: bool, mode: Mode, has_run: bool, wants_microphone: bool) -> Option<Finish> {
    (mode == Mode::Off && has_run && wants_microphone).then_some(if muted { Finish::Muted } else { Finish::Off })
}

fn microphone_wanted(muted: bool, mode: Mode, listener: bool, run_wants_it: bool, sound: bool) -> bool {
    !muted && (mode == Mode::WakeWord || (mode == Mode::PanelWakeWord && listener) || run_wants_it || sound)
}

fn capture_injection(mode: Mode, run_wants_it: bool, listener: bool) -> Option<Injection> {
    match mode {
        Mode::Button if run_wants_it => Some(Injection::Command),
        Mode::PanelWakeWord if listener => Some(Injection::WakeWord),
        _ => None,
    }
}

fn injected_capture_outlived(injected: bool, capture_mode: Mode, mode: Mode, run_wants_it: bool) -> bool {
    injected && (capture_mode != mode || (mode == Mode::Button && !run_wants_it))
}

pub fn play_error_tone(device: &Device) {
    play_aside(device, sounds::pcm(device.voice.sound_set(), Sound::Error));
}

pub fn play_aside(device: &Device, sound: Vec<u8>) {
    let speaker = device.media.speaker().clone();
    let trouble = device.voice.trouble();
    let spawned = thread::Builder::new().name("voice-tone".into()).spawn(move || {
        let Some(claim) = speaker.claim_unless_busy() else {
            crate::log_info!("voice: a sound was skipped, another voice sound is playing");
            return;
        };
        let deadline = Instant::now() + audio::duration(sound.len()) + PLAYBACK_GRACE;
        let (done, finished) = mpsc::channel();
        match Playback::start(claim, audio::VOICE_FORMAT, None, None, trouble, || {}, move |_: &AtomicBool, _: bool| {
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

fn drop_preview<T>(preview: &mut bool, playback: &mut Option<T>) -> bool {
    let was_preview = std::mem::take(preview);
    if was_preview && playback.is_some() {
        *playback = None;
        return true;
    }
    false
}

fn starts_run(actions: &[Action]) -> bool {
    actions.iter().any(|action| matches!(action, Action::Start { flags, .. } if flags & FLAG_USE_WAKE_WORD == 0))
}

fn cue_plays(follow_up: bool, wake_sound: bool, sign: bool) -> bool {
    follow_up || wake_sound || sign
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::VoiceAssistantEventData;
    use crate::screensaver::Sleep;
    use crate::voice::badge::View;
    use crate::voice::badge::Observation as BadgeObservation;

    struct Wake {
        badge: Badge,
        start: Instant,
        confirmed: Option<(Instant, u64)>,
        connected: Option<Instant>,
        left: u64,
        lit: bool,
        published: bool,
        view: View,
    }

    impl Wake {
        fn new(start: Instant, connected: bool) -> Wake {
            Wake { badge: Badge::default(), start, confirmed: None, connected: connected.then_some(start), left: 0, lit: true, published: true, view: (Sleep::None, 0) }
        }

        fn at(&self, millis: u64) -> Instant {
            self.start + Duration::from_millis(millis)
        }

        fn verdict(&mut self, millis: u64) -> Verdict {
            let observation = BadgeObservation { active: true, lit: self.lit, published: self.published, confirmed: self.confirmed, connected: self.connected, left: self.left, view: self.view };
            self.badge.step(self.at(millis), observation)
        }

        fn answer(&mut self, millis: u64) {
            self.confirmed = Some((self.at(millis), self.badge.period().unwrap()));
        }

        fn block(&mut self, millis: u64) -> Option<bool> {
            let verdict = self.verdict(millis);
            wake_block(verdict, self.at(millis))
        }

        fn mode(&mut self, millis: u64) -> Mode {
            let verdict = self.verdict(millis);
            effective_mode(Mode::WakeWord, verdict)
        }
    }

    #[test]
    fn no_audio_reaches_home_assistant_before_the_period_is_confirmed_and_zeros_wait_for_it() {
        let mut wake = Wake::new(Instant::now(), true);
        assert_eq!(wake.block(0), Some(false));
        assert_eq!(wake.block(900), Some(false));
        wake.answer(1000);
        assert_eq!(wake.block(1010), Some(false));
        assert_eq!(wake.block(1031), Some(false));
        assert_eq!(wake.block(1032), Some(true));
        assert_eq!(wake.mode(1100), Mode::WakeWord);
    }

    #[test]
    fn a_block_captured_before_the_confirmation_is_never_sent_as_audio() {
        let mut wake = Wake::new(Instant::now(), true);
        wake.verdict(0);
        wake.answer(500);
        let verdict = wake.verdict(600);
        let captured: Vec<Option<bool>> = [100, 400, 531, 532].iter().map(|millis| wake_block(verdict, wake.at(*millis))).collect();
        assert_eq!(captured, [Some(false), Some(false), Some(false), Some(true)]);
    }

    #[test]
    fn without_a_confirmation_the_stream_ends_two_seconds_after_the_line_said_wake_and_the_panel_listens_instead() {
        let mut wake = Wake::new(Instant::now(), true);
        wake.published = false;
        assert_eq!(wake.block(5000), Some(false));
        wake.published = true;
        assert_eq!(wake.block(5100), Some(false));
        assert_eq!(wake.block(7099), Some(false));
        assert_eq!(wake.mode(7099), Mode::WakeWord);
        assert_eq!(wake.block(7100), None);
        assert_eq!(wake.mode(7100), Mode::PanelWakeWord);
        let verdict = wake.verdict(7200);
        assert_eq!(status_of(Mode::WakeWord, false, false, verdict, false, false), STATUS_NO_SCREEN);
        wake.published = false;
        assert_eq!(wake.block(9000), None);
    }

    #[test]
    fn a_dark_display_stops_the_stream_says_so_and_needs_a_new_confirmation_when_it_comes_on() {
        let mut wake = Wake::new(Instant::now(), true);
        wake.verdict(0);
        wake.answer(100);
        assert_eq!(wake.block(200), Some(true));
        wake.lit = false;
        assert_eq!(wake.block(300), None);
        assert_eq!(wake.mode(310), Mode::PanelWakeWord);
        let verdict = wake.verdict(400);
        assert_eq!(status_of(Mode::WakeWord, false, false, verdict, false, false), STATUS_DISPLAY_OFF);
        wake.lit = true;
        assert_eq!(wake.block(500), Some(false));
        assert_eq!(wake.mode(510), Mode::WakeWord);
        wake.answer(600);
        assert_eq!(wake.block(700), Some(true));
    }

    #[test]
    fn the_close_of_the_ui_connection_stops_the_stream() {
        let mut wake = Wake::new(Instant::now(), true);
        wake.verdict(0);
        wake.answer(100);
        assert_eq!(wake.block(200), Some(true));
        wake.connected = None;
        wake.confirmed = None;
        wake.left = 1;
        assert_eq!(wake.block(300), None);
        assert_eq!(wake.mode(310), Mode::PanelWakeWord);
        let verdict = wake.verdict(400);
        assert_eq!(status_of(Mode::WakeWord, false, false, verdict, true, false), STATUS_NO_SCREEN);
    }

    #[test]
    fn a_new_ui_connection_after_a_timeout_streams_again_once_it_confirms() {
        let mut wake = Wake::new(Instant::now(), false);
        assert_eq!(wake.block(0), Some(false));
        assert_eq!(wake.block(1999), Some(false));
        assert_eq!(wake.block(2000), None);
        wake.connected = Some(wake.at(6000));
        assert_eq!(wake.block(6001), Some(false));
        assert_eq!(wake.mode(6002), Mode::WakeWord);
        wake.answer(6100);
        assert_eq!(wake.block(6200), Some(true));
    }

    #[test]
    fn the_receive_path_asks_for_the_verdict_only_in_the_home_assistant_mode() {
        let captured = Instant::now();
        for mode in [None, Some(Mode::Off), Some(Mode::PanelWakeWord), Some(Mode::Button)] {
            assert_eq!(wake_chunk(mode, captured, || panic!("the verdict was asked for")), None, "{mode:?}");
        }
        assert_eq!(wake_chunk(Some(Mode::WakeWord), captured, || Verdict::Awaiting), Some(false));
        assert_eq!(wake_chunk(Some(Mode::WakeWord), captured, || Verdict::Dark), None);
        assert_eq!(wake_chunk(Some(Mode::WakeWord), captured, || Verdict::Unseen(Cause::Closed)), None);
    }

    #[test]
    fn the_panel_listens_in_the_home_assistant_mode_exactly_while_the_stream_is_withdrawn() {
        let now = Instant::now();
        assert_eq!(effective_mode(Mode::WakeWord, Verdict::Awaiting), Mode::WakeWord);
        assert_eq!(effective_mode(Mode::WakeWord, Verdict::Confirmed(now)), Mode::WakeWord);
        for verdict in [Verdict::Dark, Verdict::Unseen(Cause::Late), Verdict::Unseen(Cause::Closed), Verdict::Inactive] {
            assert_eq!(effective_mode(Mode::WakeWord, verdict), Mode::PanelWakeWord, "{verdict:?}");
        }
        for mode in [Mode::Off, Mode::Button, Mode::PanelWakeWord] {
            assert_eq!(effective_mode(mode, Verdict::Dark), mode);
        }
    }

    #[test]
    fn the_status_follows_its_precedence() {
        let unseen = Verdict::Unseen(Cause::Late);
        assert_eq!(status_of(Mode::Off, true, true, Verdict::Dark, true, true), STATUS_OFF);
        assert_eq!(status_of(Mode::WakeWord, true, true, Verdict::Dark, true, true), STATUS_MICROPHONE);
        assert_eq!(status_of(Mode::WakeWord, false, true, Verdict::Dark, true, true), STATUS_CONVERSATION);
        assert_eq!(status_of(Mode::WakeWord, false, false, Verdict::Dark, true, true), STATUS_DISPLAY_OFF);
        assert_eq!(status_of(Mode::WakeWord, false, false, unseen, true, true), STATUS_NO_SCREEN);
        assert_eq!(status_of(Mode::WakeWord, false, false, Verdict::Awaiting, false, true), STATUS_NO_WAKE_WORD);
        assert_eq!(status_of(Mode::WakeWord, false, false, Verdict::Confirmed(Instant::now()), false, false), STATUS_WAKE_WORD);
        assert_eq!(status_of(Mode::PanelWakeWord, false, false, unseen, false, false), STATUS_NO_PANEL_WAKE_WORD);
        assert_eq!(status_of(Mode::PanelWakeWord, false, false, Verdict::Dark, true, false), STATUS_WAKE_WORD);
        assert_eq!(status_of(Mode::Button, false, false, unseen, false, false), STATUS_BUTTON);
    }

    #[test]
    fn a_run_that_starts_without_a_cue_drops_the_preview_that_is_playing() {
        let mut playback = Some(());
        let mut preview = true;
        assert!(drop_preview(&mut preview, &mut playback));
        assert!(playback.is_none() && !preview);
    }

    #[test]
    fn a_sound_that_is_not_the_preview_is_not_dropped() {
        let mut playback = Some(());
        let mut preview = false;
        assert!(!drop_preview(&mut preview, &mut playback));
        assert!(playback.is_some());
        let mut preview = true;
        let mut none: Option<()> = None;
        assert!(!drop_preview(&mut preview, &mut none));
        assert!(!preview);
    }

    fn listening(mode: Mode, now: Instant) -> Pipeline {
        let mut pipeline = Pipeline::new(now);
        pipeline.set_follow_up(now, true);
        assert!(!pipeline.listen(now, mode).is_empty());
        assert!(pipeline.response(now, false).is_empty());
        pipeline.event(now, Event::RunStart);
        assert!(pipeline.wants_microphone());
        pipeline
    }

    fn blocks_until_the_deadline(confirmed_from_block: u64, button_only: bool) -> (Instant, Option<Instant>, Pipeline) {
        let now = Instant::now();
        let mut pipeline = listening(Mode::Button, now);
        let mut gate = Gate::default();
        let mut first_kept = None;
        for block in 0..60u64 {
            let at = now + Duration::from_millis(32 * block);
            let shown_at = now + Duration::from_millis(32 * confirmed_from_block);
            let observation = Observation { run: 1, follow_up: false, confirmed: (block >= confirmed_from_block).then_some(shown_at), left: 0, display_awake: true, streaming: true };
            let step = gate.step(at, Some(observation));
            if step.sign_started {
                gate.sign_written(at + Duration::from_millis(1));
            }
            let treatment = treat(gate.admits(at, true), button_only, false, false);
            if treatment.analysed && pipeline.listening(at) {
                first_kept.get_or_insert(at);
            }
        }
        (now, first_kept, pipeline)
    }

    #[test]
    fn the_no_speech_window_counts_from_the_first_block_kept_after_the_confirmation() {
        for button_only in [true, false] {
            let (now, first_kept, mut pipeline) = blocks_until_the_deadline(5, button_only);
            let first_kept = first_kept.unwrap();
            assert_eq!(first_kept, now + Duration::from_millis(192));
            assert!(pipeline.tick(now + OPEN_MICROPHONE, Mode::Button).is_empty());
            assert!(pipeline.tick(first_kept + OPEN_MICROPHONE - Duration::from_millis(1), Mode::Button).is_empty());
            assert_eq!(pipeline.tick(first_kept + OPEN_MICROPHONE, Mode::Button), vec![Action::CheckSpeech]);
        }
    }

    #[test]
    fn with_the_sign_the_window_starts_at_the_first_block_after_the_sign_began() {
        let (now, first_kept, _) = blocks_until_the_deadline(1000, true);
        assert_eq!(first_kept, Some(now + Duration::from_millis(32 * 18)));
    }

    fn turn(pipeline: &mut Pipeline, now: Instant, voice: &Voice, seen: &mut MicrophonePermission, mode: Mode) -> (Vec<Action>, bool) {
        let mode = if seen.update(voice).is_some() { Mode::Off } else { mode };
        let actions = pipeline.tick(now, mode);
        (actions, microphone_wanted(voice.muted(), mode, true, pipeline.wants_microphone(), false))
    }

    #[test]
    fn a_mute_stops_a_listen_run_and_closes_the_microphone_in_every_mode() {
        let now = Instant::now();
        for mode in [Mode::Button, Mode::WakeWord, Mode::PanelWakeWord] {
            let voice = Voice::unmuted();
            let mut seen = MicrophonePermission::current(&voice);
            let mut pipeline = listening(mode, now);
            assert!(turn(&mut pipeline, now, &voice, &mut seen, mode).1);
            voice.choose_mute(true);
            assert_eq!(turn(&mut pipeline, now, &voice, &mut seen, mode), (vec![Action::Stop], false));
            assert_eq!(turn(&mut pipeline, now + Duration::from_secs(10), &voice, &mut seen, mode), (vec![], false));
            for listener in [false, true] {
                for run_wants_it in [false, true] {
                    for sound in [false, true] {
                        assert!(!microphone_wanted(true, mode, listener, run_wants_it, sound));
                    }
                }
            }
        }
    }

    #[test]
    fn the_sound_sensor_keeps_the_microphone_open_in_every_mode_unless_muted() {
        for mode in Mode::ALL {
            assert!(microphone_wanted(false, mode, false, false, true));
            assert!(!microphone_wanted(true, mode, false, false, true));
        }
        assert!(!microphone_wanted(false, Mode::Off, false, false, false));
        assert!(!microphone_wanted(false, Mode::Button, false, false, false));
    }

    #[test]
    fn a_capture_opened_for_the_sound_sensor_in_button_only_reads_the_microphone() {
        for listener in [false, true] {
            assert_eq!(capture_injection(Mode::Button, false, listener), None);
            assert_eq!(capture_injection(Mode::Button, true, listener), Some(Injection::Command));
            assert_eq!(capture_injection(Mode::Off, false, listener), None);
            assert_eq!(capture_injection(Mode::WakeWord, true, listener), None);
        }
        assert_eq!(capture_injection(Mode::PanelWakeWord, false, true), Some(Injection::WakeWord));
        assert_eq!(capture_injection(Mode::PanelWakeWord, false, false), None);
    }

    #[test]
    fn an_injected_capture_closes_when_its_run_or_mode_ends() {
        assert!(injected_capture_outlived(true, Mode::Button, Mode::Button, false));
        assert!(!injected_capture_outlived(true, Mode::Button, Mode::Button, true));
        assert!(injected_capture_outlived(true, Mode::PanelWakeWord, Mode::Button, true));
        assert!(!injected_capture_outlived(true, Mode::PanelWakeWord, Mode::PanelWakeWord, false));
        for mode in Mode::ALL {
            assert!(!injected_capture_outlived(false, Mode::PanelWakeWord, mode, false));
        }
    }

    #[test]
    fn a_stop_while_the_writer_is_busy_blocks_only_the_applicable_speech() {
        use crate::voice::commands::{Command, Input};

        for (stop, confirmed, blocked) in [(7, true, true), (6, false, true), (6, true, false), (5, false, false)] {
            let voice = Voice::unmuted();
            voice.choose_mode(Mode::Button);
            let control = Arc::new(Control::default());
            voice.replace_session(control.clone());
            let (sender, mut client) = Sender::connected_for_test();
            let permission = MicrophonePermission::current(&voice);
            let (entered, waiting) = mpsc::channel();
            let (release, stalled) = mpsc::channel();
            let (admitted, ready) = mpsc::channel();
            thread::scope(|scope| {
                let writer = sender.clone();
                scope.spawn(move || writer.send_if(1, &[], || {
                    entered.send(()).unwrap();
                    stalled.recv().unwrap();
                    false
                }).unwrap());
                waiting.recv().unwrap();
                scope.spawn(|| {
                    assert!(permission.valid(&voice, &control));
                    admitted.send(()).unwrap();
                    permission.send(&sender, &voice, &control, Some(SpeechRun { id: 7, follows: Some(6) }), vec![7; 4]).unwrap();
                });
                ready.recv().unwrap();
                if confirmed {
                    voice.command(Input::Command(1, Command::Shown { run: Some(7), microphone: Microphone::Speech, badge: None }));
                }
                voice.command(Input::Command(1, Command::Stop(stop)));
                release.send(()).unwrap();
            });
            sender.close();
            let mut wire = Vec::new();
            std::io::Read::read_to_end(&mut client, &mut wire).unwrap();
            assert_eq!(wire.is_empty(), blocked, "stop {stop}, confirmed {confirmed}");
            assert_eq!(voice.take_stops(), vec![(stop, confirmed.then_some(7))]);
        }
    }

    #[test]
    fn only_a_current_microphone_block_reaches_the_connection() {
        let voice = Voice::unmuted();
        voice.choose_mode(Mode::Button);
        let control = Arc::new(Control::default());
        voice.replace_session(control.clone());
        let (sender, mut client) = Sender::connected_for_test();
        let send = |permission: MicrophonePermission, marker| permission.send(&sender, &voice, &control, None, vec![marker; 4]).unwrap();

        let (inbox, messages) = Inbox::new();
        let chunk = Chunk { wake: WakeChunk(vec![0; 4]), stream: vec![2; 4], captured: Instant::now() };
        let before_mute = MicrophonePermission::current(&voice);
        assert!(inbox.microphone(1, before_mute, chunk));
        voice.choose_mute(true);
        send(before_mute, 1);
        voice.choose_mute(false);
        let Inbound::Microphone(_, queued, chunk) = messages.try_recv().unwrap() else { panic!() };
        queued.send(&sender, &voice, &control, None, chunk.stream).unwrap();

        let before_off = MicrophonePermission::current(&voice);
        voice.choose_mode(Mode::Off);
        send(before_off, 3);
        voice.choose_mode(Mode::Button);
        send(before_off, 4);

        let before_change = MicrophonePermission::current(&voice);
        voice.choose_mode(Mode::WakeWord);
        send(before_change, 8);
        let live = MicrophonePermission::current(&voice);
        send(live, 5);
        control.stop();
        send(live, 6);
        let replaced = Arc::new(Control::default());
        voice.replace_session(replaced.clone());
        voice.replace_session(Arc::new(Control::default()));
        live.send(&sender, &voice, &replaced, None, vec![7; 4]).unwrap();
        sender.close();
        let mut wire = Vec::new();
        std::io::Read::read_to_end(&mut client, &mut wire).unwrap();
        let audio = VoiceAssistantAudio { data: vec![5; 4], ..Default::default() }.encode_to_vec();
        let mut expected = vec![0, audio.len() as u8, message_type::VOICE_ASSISTANT_AUDIO as u8];
        expected.extend(audio);
        assert_eq!(wire, expected);
    }

    #[test]
    fn switching_off_and_back_between_turns_revokes_permission_once() {
        let voice = Voice::unmuted();
        voice.choose_mode(Mode::Button);
        let mut seen = MicrophonePermission::current(&voice);
        voice.choose_mode(Mode::Off);
        voice.choose_mode(Mode::Button);
        assert_eq!(seen.update(&voice), Some(Finish::Off));
        assert_eq!(seen.update(&voice), None);
    }

    #[test]
    fn a_quick_mute_and_unmute_between_two_turns_still_stops_the_run() {
        let now = Instant::now();
        let voice = Voice::unmuted();
        let mut seen = MicrophonePermission::current(&voice);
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
        let mut seen = MicrophonePermission::current(&voice);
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
        let mut seen = MicrophonePermission::current(&voice);
        voice.choose_mute(true);
        let mode = if seen.update(&voice).is_some() { Mode::Off } else { Mode::Button };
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
    fn only_a_single_leading_delivery_tag_on_a_real_answer_is_accepted() {
        for (text, tag) in [
            ("[excited] Gratulace!", "excited"),
            (" [whispers] Měsíc se usmívá.", "whispers"),
            ("[laughs] 哈哈", "laughs"),
            ("[sighs] Oh.", "sighs"),
            ("[curious] Aha.", "curious"),
        ] {
            let event = response(EVENT_TTS_START, &[("text", text)]);
            assert_eq!(answer_tag(&event), Some(tag));
            assert_eq!(event_value(&event, "text"), text);
        }
        for text in ["91", "Řekni [whispers] ahoj", "[laughs]", "[laughs]  ", "[laughs]word", "[excited] [sighs] A", "[sighs] A [laughs]", "[failed] A", "[whispers", "[excited](url)", "[EXCITED] A"] {
            assert_eq!(answer_tag(&response(EVENT_TTS_START, &[("text", text)])), None);
        }
        let field = ("text", "[whispers] Hello");
        assert_eq!(answer_tag(&response(EVENT_TTS_START, &[field, field])), None);
        assert_eq!(answer_tag(&response(EVENT_TTS_START, &[("speech", field.1)])), None);
    }

    #[test]
    fn the_error_tone_waits_for_a_sound_and_is_skipped_only_behind_the_answer() {
        assert_eq!(tone_timing(false, false), ToneTiming::Now);
        assert_eq!(tone_timing(true, false), ToneTiming::AfterSound);
        assert_eq!(tone_timing(true, true), ToneTiming::Skip);
    }

    #[test]
    fn only_a_run_that_still_needs_the_microphone_ends_by_mute_or_off() {
        assert_eq!(ended_by_off(true, Mode::Off, true, true), Some(Finish::Muted));
        assert_eq!(ended_by_off(false, Mode::Off, true, true), Some(Finish::Off));
        assert_eq!(ended_by_off(true, Mode::Off, true, false), None);
        assert_eq!(ended_by_off(false, Mode::Off, false, true), None);
        assert_eq!(ended_by_off(false, Mode::Button, true, true), None);
    }

    #[test]
    fn a_stop_counts_for_the_latest_run_or_the_run_before_an_unconfirmed_follow_up() {
        assert!(accepts_stop(7, 7, false, None));
        assert!(accepts_stop(7, 7, false, Some(7)));
        assert!(!accepts_stop(6, 7, false, Some(6)));
        assert!(!accepts_stop(6, 7, false, None));
        assert!(accepts_stop(6, 7, true, Some(6)));
        assert!(!accepts_stop(5, 7, true, Some(6)));
        assert!(!accepts_stop(8, 7, true, Some(6)));
    }

    #[test]
    fn a_stop_cancels_the_follow_up_whenever_no_run_is_active_even_with_a_chime_ringing() {
        assert_eq!(stop_plan(false, false), StopPlan { announcement: false, abort: false, cancel_follow_up: true });
        assert_eq!(stop_plan(false, true), StopPlan { announcement: false, abort: true, cancel_follow_up: false });
        assert_eq!(stop_plan(true, false), StopPlan { announcement: true, abort: false, cancel_follow_up: true });
        assert_eq!(stop_plan(true, true), StopPlan { announcement: true, abort: false, cancel_follow_up: false });
    }

    #[test]
    fn a_follow_up_cue_plays_even_with_the_wake_sound_off() {
        assert!(cue_plays(true, false, false));
        assert!(cue_plays(true, true, false));
        assert!(cue_plays(false, true, false));
        assert!(!cue_plays(false, false, false));
    }

    #[test]
    fn the_backlight_sign_makes_the_cue_play_with_the_wake_sound_off() {
        assert!(cue_plays(false, false, true));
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

    struct CountedFixture {
        directory: std::path::PathBuf,
        listener: Listener,
    }

    impl CountedFixture {
        fn new(name: &str) -> CountedFixture {
            let directory = std::env::temp_dir().join(format!("wallview-counted-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&directory);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("wake-count"), "").unwrap();
            let listener = listener::counting_for_test(directory.join("wake-counts.json"), directory.join("wake-count"), &["okay_nabu"], &["okay_nabu"]);
            CountedFixture { directory, listener }
        }

        fn runs(&self) -> (u64, u64) {
            let report: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(self.directory.join("wake-counts.json")).unwrap()).unwrap();
            (report["runs"]["started"].as_u64().unwrap(), report["runs"]["with_speech"].as_u64().unwrap())
        }
    }

    impl Drop for CountedFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    fn counted(fixture: &CountedFixture, run: u64) -> CountedRun {
        CountedRun::begin(Some("okay_nabu".into()), Some(run), Some(&fixture.listener)).unwrap()
    }

    #[test]
    fn a_wake_word_run_counts_once_at_run_start_and_with_speech_when_it_ends_with_text() {
        let mut fixture = CountedFixture::new("speech");
        let mut run = counted(&fixture, 7);
        assert_eq!(fixture.runs(), (0, 0));
        run.event(&mut fixture.listener, 7, EVENT_RUN_START, false);
        run.event(&mut fixture.listener, 7, EVENT_RUN_START, false);
        assert_eq!(fixture.runs(), (1, 0));
        run.event(&mut fixture.listener, 7, EVENT_STT_END, true);
        assert_eq!(fixture.runs(), (1, 0));
        run.end(&mut fixture.listener, 7, false);
        assert_eq!(fixture.runs(), (1, 1));
    }

    #[test]
    fn a_run_home_assistant_never_started_or_that_ended_in_error_counts_no_speech() {
        let mut fixture = CountedFixture::new("refused");
        let mut refused = counted(&fixture, 1);
        refused.event(&mut fixture.listener, 1, EVENT_STT_END, true);
        refused.end(&mut fixture.listener, 1, false);
        assert_eq!(fixture.runs(), (0, 0));
        let mut silent = counted(&fixture, 2);
        silent.event(&mut fixture.listener, 2, EVENT_RUN_START, false);
        silent.event(&mut fixture.listener, 2, EVENT_STT_END, true);
        silent.end(&mut fixture.listener, 2, true);
        assert_eq!(fixture.runs(), (1, 0));
        let mut empty = counted(&fixture, 3);
        empty.event(&mut fixture.listener, 3, EVENT_RUN_START, false);
        empty.event(&mut fixture.listener, 3, EVENT_STT_END, false);
        empty.end(&mut fixture.listener, 3, false);
        assert_eq!(fixture.runs(), (2, 0));
    }

    #[test]
    fn events_of_another_run_are_ignored() {
        let mut fixture = CountedFixture::new("other");
        let mut run = counted(&fixture, 5);
        run.event(&mut fixture.listener, 6, EVENT_RUN_START, false);
        assert_eq!(fixture.runs(), (0, 0));
        run.event(&mut fixture.listener, 5, EVENT_RUN_START, false);
        run.event(&mut fixture.listener, 5, EVENT_STT_END, true);
        run.end(&mut fixture.listener, 6, false);
        assert_eq!(fixture.runs(), (1, 0));
    }

    #[test]
    fn a_listen_button_run_or_a_listener_that_does_not_count_is_not_counted() {
        let fixture = CountedFixture::new("button");
        assert!(CountedRun::begin(None, Some(9), Some(&fixture.listener)).is_none());
        assert!(CountedRun::begin(Some("okay_nabu".into()), None, Some(&fixture.listener)).is_none());
        let quiet = Listener::new(Vec::new(), None, vec!["okay_nabu".into()]);
        assert!(CountedRun::begin(Some("okay_nabu".into()), Some(9), Some(&quiet)).is_none());
        assert!(CountedRun::begin(Some("okay_nabu".into()), Some(9), None).is_none());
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
        let permission = MicrophonePermission::current(&Voice::unmuted());
        for _ in 0..MICROPHONE_QUEUE * 2 {
            assert!(inbox.microphone(1, permission, Chunk { wake: WakeChunk(vec![0; 4]), stream: vec![0; 4], captured: Instant::now() }));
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
        assert!(inbox.microphone(1, permission, Chunk { wake: WakeChunk(vec![0; 4]), stream: vec![0; 4], captured: Instant::now() }));
        drop(messages);
        assert!(!inbox.api(message_type::VOICE_ASSISTANT_AUDIO, &[0]));
        assert!(!inbox.microphone(1, permission, Chunk { wake: WakeChunk(vec![0; 4]), stream: vec![0; 4], captured: Instant::now() }));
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
            voice.report_session(&control, status);
            report.send(busy).unwrap();
            wait_until_stopped(&control);
            exit();
            microphone.store(false, Ordering::SeqCst);
            voice.report_session(&control, STATUS_DISCONNECTED);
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
            new_voice.report_session(&control, STATUS_BUTTON);
            new_report.send(false).unwrap();
            wait_until_stopped(&control);
            new_microphone.store(false, Ordering::SeqCst);
            new_voice.report_session(&control, STATUS_DISCONNECTED);
        })
        .unwrap();
        assert!(old_control.stopping());
        assert!(new_reports.recv_timeout(Duration::from_millis(200)).is_err(), "the new session started before the old one ended");
        old_exit.send(()).unwrap();
        assert!(!new_reports.recv().unwrap(), "the new session found the microphone still open");
        old_worker.join().unwrap();
        assert_eq!(voice.status(), STATUS_DISCONNECTED);

        go.send(()).unwrap();
        new_reports.recv().unwrap();
        assert_eq!(voice.status(), STATUS_BUTTON);

        new_control.stop();
        new_worker.join().unwrap();
        assert_eq!(voice.status(), STATUS_DISCONNECTED);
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
        let (first, worker) = launch(&voice, move |control, _| report.report_session(&control, STATUS_BUTTON)).unwrap();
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
        voice.report_session(&old, STATUS_WAKE_WORD);
        let new = Arc::new(Control::default());
        assert!(voice.replace_session(new.clone()).is_some_and(|previous| Arc::ptr_eq(&previous, &old)));
        voice.report_session(&old, STATUS_DISCONNECTED);
        voice.end_session(&old);
        assert_eq!(voice.status(), STATUS_WAKE_WORD);
        voice.report_session(&new, STATUS_BUTTON);
        assert_eq!(voice.status(), STATUS_BUTTON);
        voice.end_session(&new);
        voice.report_session(&new, STATUS_DISCONNECTED);
        assert_eq!(voice.status(), STATUS_BUTTON);
    }

    #[test]
    fn facts_wait_for_the_run_to_begin_when_a_start_is_pending() {
        let start = |flags| Action::Start { flags, conversation_id: String::new() };
        assert!(starts_run(&[Action::Cue, start(0)]));
        assert!(!starts_run(&[start(FLAG_USE_WAKE_WORD)]));
        assert!(!starts_run(&[Action::Cue]));
        assert!(!starts_run(&[]));
    }
}
