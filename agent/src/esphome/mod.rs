mod entities;
mod frame;
pub mod logs;
mod mdns;

use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use prost::Message;

use crate::api::{
    BluetoothLeRawAdvertisement, BluetoothLeRawAdvertisementsResponse, DeviceInfoResponse, DisconnectResponse, ExecuteServiceRequest, ExecuteServiceResponse,
    GetTimeRequest, GetTimeResponse, HelloRequest, HelloResponse, HomeassistantActionRequest, HomeassistantServiceMap, ListEntitiesDoneResponse, NoiseEncryptionSetKeyRequest,
    NoiseEncryptionSetKeyResponse, PingRequest, PingResponse, SubscribeLogsRequest, SubscribeLogsResponse, SubscribeVoiceAssistantRequest,
    VoiceAssistantAnnounceFinished,
};
use crate::bluetooth::Subscription;
use crate::clock;
use crate::device::Device;
use crate::diagnostics::Diagnostics;
use crate::incidents::{self, Incidents, Message as IncidentMessage, ReplayClaim, Session};
use crate::tokens::ApiLink;
use crate::update::outcome::Outcome as UpdateResult;
use crate::voice;
use crate::voice::filler_store;

use frame::Connection;
pub use frame::Sender;
use logs::{LiveLogs, Refusal};

const PORT: u16 = 6053;
const LEGACY_AUTHENTICATION_REQUEST: u16 = 3;
const ESPHOME_VERSION: &str = "2025.9.0";
const SENSOR_INTERVAL: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(500);
const ADVERTISEMENT_INTERVAL: Duration = Duration::from_millis(100);
const ADVERTISEMENT_BATCH: usize = 16;
const PROXY_PASSIVE_SCAN: u32 = 1;
const PROXY_RAW_ADVERTISEMENTS: u32 = 1 << 5;
const SIGN_IN_REQUESTED_EVENT: &str = "esphome.wallview_sign_in_requested";
const VOICE_FILLERS_WANTED_EVENT: &str = "esphome.wallview_voice_fillers_wanted";
const LANGUAGE_REQUESTED_EVENT: &str = "esphome.wallview_language_requested";
const UPDATE_RESULT_EVENT: &str = "esphome.wallview_update_result";
const TIME_REQUEST_INTERVAL: Duration = Duration::from_secs(15 * 60);
const TIME_REQUEST_RETRY: Duration = Duration::from_secs(30);
const TIME_ANSWER_WAIT: Duration = Duration::from_secs(2);
const LOG_RETRY: Duration = Duration::from_secs(5);
const DIAGNOSTICS_INTERVAL: Duration = Duration::from_secs(5);

pub mod message_type {
    pub const HELLO_REQUEST: u16 = 1;
    pub const SUBSCRIBE_LOGS_REQUEST: u16 = 28;
    pub const SUBSCRIBE_LOGS_RESPONSE: u16 = 29;
    pub const EXECUTE_SERVICE_RESPONSE: u16 = 131;
    pub const HELLO_RESPONSE: u16 = 2;
    pub const DISCONNECT_REQUEST: u16 = 5;
    pub const DISCONNECT_RESPONSE: u16 = 6;
    pub const PING_REQUEST: u16 = 7;
    pub const PING_RESPONSE: u16 = 8;
    pub const DEVICE_INFO_REQUEST: u16 = 9;
    pub const DEVICE_INFO_RESPONSE: u16 = 10;
    pub const LIST_ENTITIES_REQUEST: u16 = 11;
    pub const LIST_ENTITIES_BINARY_SENSOR: u16 = 12;
    pub const LIST_ENTITIES_LIGHT: u16 = 15;
    pub const LIST_ENTITIES_SENSOR: u16 = 16;
    pub const LIST_ENTITIES_SWITCH: u16 = 17;
    pub const LIST_ENTITIES_TEXT_SENSOR: u16 = 18;
    pub const LIST_ENTITIES_DONE: u16 = 19;
    pub const SUBSCRIBE_STATES_REQUEST: u16 = 20;
    pub const BINARY_SENSOR_STATE: u16 = 21;
    pub const LIGHT_STATE: u16 = 24;
    pub const SENSOR_STATE: u16 = 25;
    pub const SWITCH_STATE: u16 = 26;
    pub const TEXT_SENSOR_STATE: u16 = 27;
    pub const LIST_ENTITIES_SERVICES: u16 = 41;
    pub const EXECUTE_SERVICE_REQUEST: u16 = 42;
    pub const LIGHT_COMMAND_REQUEST: u16 = 32;
    pub const SWITCH_COMMAND_REQUEST: u16 = 33;
    pub const SUBSCRIBE_HOMEASSISTANT_SERVICES_REQUEST: u16 = 34;
    pub const HOMEASSISTANT_ACTION_REQUEST: u16 = 35;
    pub const GET_TIME_REQUEST: u16 = 36;
    pub const GET_TIME_RESPONSE: u16 = 37;
    pub const LIST_ENTITIES_NUMBER: u16 = 49;
    pub const NUMBER_STATE: u16 = 50;
    pub const NUMBER_COMMAND_REQUEST: u16 = 51;
    pub const LIST_ENTITIES_SELECT: u16 = 52;
    pub const SELECT_STATE: u16 = 53;
    pub const SELECT_COMMAND_REQUEST: u16 = 54;
    pub const LIST_ENTITIES_BUTTON: u16 = 61;
    pub const BUTTON_COMMAND_REQUEST: u16 = 62;
    pub const LIST_ENTITIES_MEDIA_PLAYER: u16 = 63;
    pub const MEDIA_PLAYER_STATE: u16 = 64;
    pub const MEDIA_PLAYER_COMMAND_REQUEST: u16 = 65;
    pub const SUBSCRIBE_BLUETOOTH_LE_ADVERTISEMENTS_REQUEST: u16 = 66;
    pub const UNSUBSCRIBE_BLUETOOTH_LE_ADVERTISEMENTS_REQUEST: u16 = 87;
    pub const BLUETOOTH_LE_RAW_ADVERTISEMENTS_RESPONSE: u16 = 93;
    pub const LIST_ENTITIES_EVENT: u16 = 107;
    pub const EVENT_RESPONSE: u16 = 108;
    pub const LIST_ENTITIES_TEXT: u16 = 97;
    pub const TEXT_STATE: u16 = 98;
    pub const TEXT_COMMAND_REQUEST: u16 = 99;
    pub const SUBSCRIBE_VOICE_ASSISTANT_REQUEST: u16 = 89;
    pub const VOICE_ASSISTANT_REQUEST: u16 = 90;
    pub const VOICE_ASSISTANT_RESPONSE: u16 = 91;
    pub const VOICE_ASSISTANT_EVENT_RESPONSE: u16 = 92;
    pub const VOICE_ASSISTANT_AUDIO: u16 = 106;
    pub const VOICE_ASSISTANT_TIMER_EVENT_RESPONSE: u16 = 115;
    pub const VOICE_ASSISTANT_ANNOUNCE_REQUEST: u16 = 119;
    pub const VOICE_ASSISTANT_ANNOUNCE_FINISHED: u16 = 120;
    pub const VOICE_ASSISTANT_CONFIGURATION_REQUEST: u16 = 121;
    pub const VOICE_ASSISTANT_CONFIGURATION_RESPONSE: u16 = 122;
    pub const VOICE_ASSISTANT_SET_CONFIGURATION: u16 = 123;
    pub const NOISE_ENCRYPTION_SET_KEY_REQUEST: u16 = 124;
    pub const NOISE_ENCRYPTION_SET_KEY_RESPONSE: u16 = 125;
    pub const LIST_ENTITIES_UPDATE: u16 = 116;
    pub const UPDATE_STATE: u16 = 117;
    pub const UPDATE_COMMAND_REQUEST: u16 = 118;
}

#[derive(Clone)]
pub struct KeyStore {
    path: String,
    key: Arc<Mutex<Option<[u8; 32]>>>,
    generation: Arc<AtomicU64>,
}

impl KeyStore {
    pub fn load(path: &str) -> Self {
        match crate::storage::make_private(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => crate::log_warning!("cannot restrict {path}: {error}"),
            _ => {}
        }
        let key = fs::read_to_string(path).ok().and_then(|text| {
            base64::engine::general_purpose::STANDARD.decode(text.trim()).ok()?.try_into().ok()
        });
        KeyStore { path: path.to_string(), key: Arc::new(Mutex::new(key)), generation: Arc::new(AtomicU64::new(0)) }
    }

    pub fn current(&self) -> Option<[u8; 32]> {
        *self.key.lock().unwrap()
    }

    fn snapshot(&self) -> KeySession {
        let key = self.key.lock().unwrap();
        KeySession { key: *key, generation: self.generation.load(Ordering::SeqCst) }
    }

    fn store(&self, session: KeySession, key: [u8; 32]) -> io::Result<()> {
        let encoded = base64::engine::general_purpose::STANDARD.encode(key);
        let mut current = self.key.lock().unwrap();
        self.check(session)?;
        crate::storage::write_private_durably(&self.path, format!("{encoded}\n").as_bytes())?;
        *current = Some(key);
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn clear(&self, session: KeySession) -> io::Result<()> {
        let mut current = self.key.lock().unwrap();
        self.check(session)?;
        crate::storage::remove_durably(&self.path)?;
        *current = None;
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn check(&self, session: KeySession) -> io::Result<()> {
        if self.generation.load(Ordering::SeqCst) == session.generation {
            Ok(())
        } else {
            Err(io::Error::other("the key changed since this connection was opened"))
        }
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
}

static KEYED_CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

static LAST_KEYED_MESSAGE: Mutex<Option<Instant>> = Mutex::new(None);
const KEYED_SILENCE: Duration = Duration::from_secs(60);

pub fn home_assistant_connected() -> bool {
    KEYED_CONNECTIONS.load(Ordering::SeqCst) > 0
        && LAST_KEYED_MESSAGE.lock().unwrap().is_some_and(|last| last.elapsed() < KEYED_SILENCE)
}

struct KeyedConnection;

impl KeyedConnection {
    fn open() -> Self {
        KEYED_CONNECTIONS.fetch_add(1, Ordering::SeqCst);
        KeyedConnection
    }
}

impl Drop for KeyedConnection {
    fn drop(&mut self) {
        KEYED_CONNECTIONS.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy)]
struct KeySession {
    key: Option<[u8; 32]>,
    generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyChange {
    Store([u8; 32]),
    Clear,
    Reject,
}

fn finish_key_change(change: KeyChange, success: bool, reply: io::Result<()>, advertise: impl FnOnce(), restart: impl FnOnce()) -> io::Result<()> {
    if success {
        advertise();
        if change == KeyChange::Clear {
            restart();
        }
    }
    reply
}

fn key_change(key: &[u8], keyed_session: bool) -> KeyChange {
    if key.is_empty() {
        return if keyed_session { KeyChange::Clear } else { KeyChange::Reject };
    }
    match <[u8; 32]>::try_from(key) {
        Ok(key) if key != [0u8; 32] => KeyChange::Store(key),
        _ => KeyChange::Reject,
    }
}

#[derive(Clone)]
pub struct Services {
    pub incidents: Incidents,
    pub logs: LiveLogs,
    pub diagnostics: Diagnostics,
}

pub fn serve(device: Device, keys: KeyStore, services: Services) {
    let advertisement = mdns::Advertisement::start(&device, keys.current().is_some());
    let listener = match TcpListener::bind(("0.0.0.0", PORT)) {
        Ok(listener) => listener,
        Err(error) => {
            crate::log_err!("cannot listen on port {PORT}: {error}");
            std::process::exit(1);
        }
    };
    let advertisement = Arc::new(Mutex::new(advertisement));
    for stream in listener.incoming().flatten() {
        let device = device.clone();
        let keys = keys.clone();
        let advertisement = advertisement.clone();
        let services = services.clone();
        thread::spawn(move || {
            let peer = stream.peer_addr().map(|address| address.to_string()).unwrap_or_default();
            if let Err(error) = handle_client(stream, &device, &keys, &advertisement, &services) {
                crate::log_notice!("{peer}: {error}");
            }
        });
    }
}

#[derive(Default)]
struct Subscriptions {
    hello: bool,
    states: bool,
    actions: bool,
    fillers_wanted_sent: bool,
    advertisements: Option<Subscription>,
    voice: Option<voice::Session>,
    next_time_request: Option<Instant>,
    pending_time_request: Option<Instant>,
    logs: Option<logs::Subscription>,
    logs_wanted: Option<(i32, bool)>,
    logs_retry: Option<Instant>,
    logs_refused: bool,
    replay_pending: bool,
    resend_result: bool,
    diagnostics: Arc<DiagnosticsCalls>,
    rest_session: Option<crate::radio::RestClientSession>,
}

#[derive(Default)]
struct DiagnosticsCalls {
    running: std::sync::atomic::AtomicBool,
    last_answer: Mutex<Option<Instant>>,
}

enum Incoming {
    Message(u16, Vec<u8>),
    Closed(io::Error),
    Presence,
}

enum Ending {
    Closed,
    TimedOut,
}

fn handle_client(
    stream: TcpStream,
    device: &Device,
    keys: &KeyStore,
    advertisement: &Arc<Mutex<Option<mdns::Advertisement>>>,
    services: &Services,
) -> io::Result<()> {
    let incidents = &services.incidents;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let peer = stream.peer_addr().map(|address| address.ip()).unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let link = ApiLink { id: NEXT_CONNECTION.fetch_add(1, Ordering::SeqCst), local: stream.local_addr().ok().map(|address| address.ip().to_canonical()) };
    let socket = stream.try_clone()?;
    socket.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let key_session = keys.snapshot();
    let connection = Connection::accept(stream, key_session.key, &device.node_name(), &device.id)?;
    socket.set_read_timeout(None)?;
    let _counted = key_session.key.is_some().then(KeyedConnection::open);
    let sender = connection.sender();
    let mut session = incidents.session(peer, Instant::now());
    let result = serve_client(connection, &sender, device, keys, key_session, advertisement, services, &mut session, link);
    if sender.keyed() {
        device.tokens.api_closed(link.id);
        device.voice.fillers().closed(link.id);
    }
    sender.close();
    let timed_out = sender.write_timed_out()
        || match &result {
            Ok(Ending::TimedOut) => true,
            Err(error) => matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut),
            Ok(Ending::Closed) => false,
        };
    incidents.end(session, timed_out, Instant::now());
    result.map(|_| ())
}

fn send_update_result(sender: &Sender, result: &UpdateResult, repeat: bool) -> io::Result<()> {
    let data = [
        ("result", result.result.text().to_string()),
        ("version", result.version.clone()),
        ("reason", result.detail()),
        ("result_id", result.id.clone()),
        ("repeat", repeat.to_string()),
    ];
    send_message(
        sender,
        message_type::HOMEASSISTANT_ACTION_REQUEST,
        HomeassistantActionRequest {
            service: UPDATE_RESULT_EVENT.into(),
            is_event: true,
            data: data.into_iter().map(|(key, value)| HomeassistantServiceMap { key: key.into(), value }).collect(),
            ..Default::default()
        },
    )
}

fn send_incident_message(sender: &Sender, message: IncidentMessage) -> io::Result<()> {
    match message {
        IncidentMessage::Ping => send_message(sender, message_type::PING_REQUEST, PingRequest {}),
        IncidentMessage::Event(kind) => {
            let (message_type, data) = entities::incident_event(&kind);
            sender.send(message_type, &data)
        }
        IncidentMessage::BusEvent(data) => send_message(
            sender,
            message_type::HOMEASSISTANT_ACTION_REQUEST,
            HomeassistantActionRequest {
                service: incidents::BUS_EVENT.into(),
                is_event: true,
                data: data.into_iter().map(|(key, value)| HomeassistantServiceMap { key: key.into(), value }).collect(),
                ..Default::default()
            },
        ),
        IncidentMessage::Reading(sensor, reading) => {
            let (message_type, data) = entities::reading_state(sensor, &reading);
            sender.send(message_type, &data)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn serve_client(
    mut connection: Connection,
    sender: &Sender,
    device: &Device,
    keys: &KeyStore,
    key_session: KeySession,
    advertisement: &Arc<Mutex<Option<mdns::Advertisement>>>,
    services: &Services,
    session: &mut Session,
    link: ApiLink,
) -> io::Result<Ending> {
    let incidents = &services.incidents;
    let (incoming, messages) = mpsc::channel();
    let presence_changed = incoming.clone();
    device.presence.on_near_change(move || presence_changed.send(Incoming::Presence).is_ok());
    thread::spawn(move || loop {
        match connection.receive() {
            Ok((message_type, data)) => {
                if incoming.send(Incoming::Message(message_type, data)).is_err() {
                    return;
                }
            }
            Err(error) => {
                let _ = incoming.send(Incoming::Closed(error));
                return;
            }
        }
    });

    let mut subscriptions = Subscriptions::default();
    let mut sign_in_requests = device.sign_in_requests();
    let mut last_presence = None;
    let mut radio_changes = device.radio.changes();
    let mut presence_changes = device.presence.changes();
    let mut bluetooth_changes = device.bluetooth.changes();
    let mut brightness_changes = device.brightness_control.changes();
    let proxy_at_connect = device.bluetooth.proxy_enabled();
    let mut voice_changes = device.voice.changes();
    let custom_sounds_at_connect = device.voice.custom_sound_set_valid();
    let mut sound_changes = device.sound.changes();
    let mut screensaver_changes = device.screensaver.changes();
    let mut language_changes = device.language.changes();
    let mut media_changes = device.media.changes();
    let mut update_changes = device.update.changes();
    let mut sign_in_changes = device.tokens.changes();
    let mut kiosk_changes = device.kiosk_browser.changes();
    let result_at_connect = device.update.result().map(|result| result.id);
    let mut result_sent: Option<String> = None;
    let mut result_checked: Option<u64> = None;
    let mut last_sensors = Instant::now();
    let mut last_states = Instant::now();
    loop {
        if keys.generation() != key_session.generation {
            sender.close();
            return Ok(Ending::Closed);
        }
        let interval = if subscriptions.advertisements.is_some() { ADVERTISEMENT_INTERVAL } else { POLL_INTERVAL };
        match messages.recv_timeout(interval) {
            Ok(Incoming::Message(message_type, data)) => {
                incidents.received(session, Instant::now());
                if key_session.key.is_some() {
                    *LAST_KEYED_MESSAGE.lock().unwrap() = Some(Instant::now());
                }
                if keys.generation() != key_session.generation {
                    sender.close();
                    return Ok(Ending::Closed);
                }
                let connection = ClientContext { sender, device, keys, key_session, advertisement, services, link };
                if !handle_message(&connection, message_type, &data, &mut subscriptions, session)? {
                    return Ok(Ending::Closed);
                }
            }
            Ok(Incoming::Closed(error)) => {
                return if error.kind() == io::ErrorKind::UnexpectedEof { Ok(Ending::Closed) } else { Err(error) };
            }
            Ok(Incoming::Presence) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(Ending::Closed),
        }
        let step = incidents.poll(session, Instant::now());
        for message in step.messages {
            send_incident_message(sender, message)?;
        }
        if step.close {
            crate::log_info!("no frame from {} for 60 s, closing the connection", session.peer());
            sender.close();
            return Ok(Ending::TimedOut);
        }
        if subscriptions.next_time_request.is_some_and(|due| Instant::now() >= due) {
            request_time(sender, &mut subscriptions)?;
        }
        retry_logs(sender, &services.logs, &mut subscriptions);
        if let Some(subscription) = &subscriptions.logs {
            for line in services.logs.take(subscription, Instant::now()) {
                send_message(sender, message_type::SUBSCRIBE_LOGS_RESPONSE, SubscribeLogsResponse { level: line.level, message: line.text.into_bytes() })?;
            }
        }
        if device.sign_in_requests() != sign_in_requests {
            sign_in_requests = device.sign_in_requests();
            if subscriptions.actions {
                send_message(
                    sender,
                    message_type::HOMEASSISTANT_ACTION_REQUEST,
                    HomeassistantActionRequest {
                        service: SIGN_IN_REQUESTED_EVENT.into(),
                        is_event: true,
                        ..Default::default()
                    },
                )?;
            }
        }
        if subscriptions.actions && !std::mem::replace(&mut subscriptions.fillers_wanted_sent, true) {
            send_message(sender, message_type::HOMEASSISTANT_ACTION_REQUEST, HomeassistantActionRequest { service: VOICE_FILLERS_WANTED_EVENT.into(), is_event: true, ..Default::default() })?;
        }
        let resend = subscriptions.actions && std::mem::take(&mut subscriptions.resend_result);
        if resend || (subscriptions.actions && result_checked != Some(device.update.changes())) {
            result_checked = Some(device.update.changes());
            if let Some(result) = device.update.result().filter(|result| resend || result_sent.as_ref() != Some(&result.id)) {
                let repeat = result.stored || result_at_connect.as_ref() == Some(&result.id) || result_sent.as_ref() == Some(&result.id);
                send_update_result(sender, &result, repeat)?;
                result_sent = Some(result.id);
            }
        }
        if let Some(advertisements) = &subscriptions.advertisements {
            send_advertisements(sender, advertisements)?;
        }
        if device.brightness_control.changes() != brightness_changes {
            brightness_changes = device.brightness_control.changes();
            if subscriptions.states {
                for (message_type, data) in entities::brightness_states(device) {
                    sender.send(message_type, &data)?;
                }
            }
        }
        if device.bluetooth.changes() != bluetooth_changes {
            bluetooth_changes = device.bluetooth.changes();
            if subscriptions.states {
                let (message_type, data) = entities::bluetooth_proxy_state(device);
                sender.send(message_type, &data)?;
            }
            if device.bluetooth.proxy_enabled() != proxy_at_connect {
                sender.close();
                return Ok(Ending::Closed);
            }
        }
        if custom_sounds_listing_stale(custom_sounds_at_connect, device.voice.custom_sound_set_valid()) {
            sender.close();
            return Ok(Ending::Closed);
        }
        if device.voice.changes() != voice_changes {
            voice_changes = device.voice.changes();
            if subscriptions.states {
                for (message_type, data) in entities::voice_states(device) {
                    sender.send(message_type, &data)?;
                }
            }
        }
        if device.sound.changes() != sound_changes {
            sound_changes = device.sound.changes();
            if subscriptions.states {
                for (message_type, data) in entities::sound_states(device) {
                    sender.send(message_type, &data)?;
                }
            }
        }
        if device.screensaver.changes() != screensaver_changes {
            screensaver_changes = device.screensaver.changes();
            if subscriptions.states {
                for (message_type, data) in entities::screensaver_states(device) {
                    sender.send(message_type, &data)?;
                }
            }
        }
        if device.language.changes() != language_changes {
            language_changes = device.language.changes();
            if subscriptions.states {
                let (message_type, data) = entities::language_state(device);
                sender.send(message_type, &data)?;
            }
        }
        if device.media.changes() != media_changes {
            media_changes = device.media.changes();
            if subscriptions.states {
                let (message_type, data) = entities::media_player_state(device);
                sender.send(message_type, &data)?;
            }
        }
        if device.update.changes() != update_changes {
            update_changes = device.update.changes();
            if subscriptions.states {
                for (message_type, data) in entities::update_states(device) {
                    sender.send(message_type, &data)?;
                }
            }
        }
        if device.kiosk_browser.changes() != kiosk_changes {
            kiosk_changes = device.kiosk_browser.changes();
            if subscriptions.states {
                for (message_type, data) in entities::kiosk_states(device) {
                    sender.send(message_type, &data)?;
                }
            }
        }
        if subscriptions.states && device.tokens.changes() != sign_in_changes {
            sign_in_changes = device.tokens.changes();
            let (message_type, data) = entities::sign_in_state(device);
            sender.send(message_type, &data)?;
        }
        if let Some((near, state)) = entities::presence_state(device).filter(|_| subscriptions.states) {
            if last_presence != Some(near) {
                last_presence = Some(near);
                sender.send(state.0, &state.1)?;
            }
        }
        if !subscriptions.states || last_states.elapsed() < POLL_INTERVAL {
            continue;
        }
        last_states = Instant::now();
        if device.radio.changes() != radio_changes {
            radio_changes = device.radio.changes();
            for (message_type, data) in entities::radio_states(device) {
                sender.send(message_type, &data)?;
            }
        }
        if device.presence.changes() != presence_changes {
            presence_changes = device.presence.changes();
            let (message_type, data) = entities::presence_sensitivity_state(device);
            sender.send(message_type, &data)?;
        }
        if last_sensors.elapsed() >= SENSOR_INTERVAL {
            last_sensors = Instant::now();
            for (message_type, data) in entities::sensor_states(device) {
                sender.send(message_type, &data)?;
            }
            for (message_type, data) in entities::kiosk_states(device) {
                sender.send(message_type, &data)?;
            }
        }
    }
}

fn raw_advertisements(advertisements: Vec<crate::bluetooth::Advertisement>) -> Vec<BluetoothLeRawAdvertisementsResponse> {
    advertisements
        .chunks(ADVERTISEMENT_BATCH)
        .map(|batch| BluetoothLeRawAdvertisementsResponse {
            advertisements: batch
                .iter()
                .map(|advertisement| BluetoothLeRawAdvertisement {
                    address: advertisement.address,
                    rssi: advertisement.rssi,
                    address_type: advertisement.address_type,
                    data: advertisement.data.clone(),
                })
                .collect(),
        })
        .collect()
}

fn send_advertisements(sender: &Sender, subscription: &Subscription) -> io::Result<()> {
    for batch in raw_advertisements(subscription.pending()) {
        send_message(sender, message_type::BLUETOOTH_LE_RAW_ADVERTISEMENTS_RESPONSE, batch)?;
    }
    Ok(())
}

fn proxy_feature_flags(enabled: bool) -> u32 {
    if enabled {
        PROXY_PASSIVE_SCAN | PROXY_RAW_ADVERTISEMENTS
    } else {
        0
    }
}

fn send_message(sender: &Sender, message_type: u16, message: impl Message) -> io::Result<()> {
    sender.send(message_type, &message.encode_to_vec())
}

fn request_time(sender: &Sender, subscriptions: &mut Subscriptions) -> io::Result<()> {
    let now = Instant::now();
    subscriptions.next_time_request = Some(now + TIME_REQUEST_INTERVAL);
    subscriptions.pending_time_request = Some(now);
    send_message(sender, message_type::GET_TIME_REQUEST, GetTimeRequest::default())
}

struct ClientContext<'a> {
    sender: &'a Sender,
    device: &'a Device,
    keys: &'a KeyStore,
    key_session: KeySession,
    advertisement: &'a Arc<Mutex<Option<mdns::Advertisement>>>,
    services: &'a Services,
    link: ApiLink,
}

fn subscribe_logs(context: &ClientContext, data: &[u8], subscriptions: &mut Subscriptions) {
    let request = SubscribeLogsRequest::decode(data).unwrap_or_default();
    let live = &context.services.logs;
    subscriptions.logs_wanted = None;
    if request.level <= logs::LEVEL_NONE {
        subscriptions.logs = None;
        return;
    }
    if let Some(subscription) = &subscriptions.logs {
        live.set_level(subscription, request.level);
    } else {
        match live.subscribe(request.level, context.sender.keyed(), Instant::now()) {
            Ok(subscription) => subscriptions.logs = Some(subscription),
            Err(refusal) => {
                if refusal == Refusal::Full {
                    subscriptions.logs_wanted = Some((request.level, request.dump_config));
                    subscriptions.logs_retry = Some(Instant::now());
                }
                if !subscriptions.logs_refused {
                    subscriptions.logs_refused = true;
                    let reason = match refusal {
                        Refusal::Unencrypted => "the connection does not use the panel's API key",
                        Refusal::Full => "two connections already follow them, trying again every 5 s",
                    };
                    crate::log_notice!("live logs refused: {reason}");
                }
            }
        }
    }
    if request.dump_config {
        if let Some(subscription) = &subscriptions.logs {
            live.dump_config(subscription);
        }
    }
}

fn retry_logs(sender: &Sender, live: &LiveLogs, subscriptions: &mut Subscriptions) {
    let Some((level, dump_config)) = subscriptions.logs_wanted else {
        return;
    };
    if subscriptions.logs.is_some() || subscriptions.logs_retry.is_some_and(|at| at.elapsed() < LOG_RETRY) {
        return;
    }
    subscriptions.logs_retry = Some(Instant::now());
    if let Ok(subscription) = live.subscribe(level, sender.keyed(), Instant::now()) {
        if dump_config {
            live.dump_config(&subscription);
        }
        subscriptions.logs = Some(subscription);
        subscriptions.logs_wanted = None;
        crate::log_info!("live logs: a place became free");
    }
}

fn service_response(call_id: u32, result: Result<Vec<u8>, String>) -> ExecuteServiceResponse {
    match result {
        Ok(response_data) => ExecuteServiceResponse { call_id, success: true, error_message: String::new(), response_data },
        Err(error_message) => ExecuteServiceResponse { call_id, success: false, error_message, response_data: Vec::new() },
    }
}

fn refuse(sender: &Sender, call_id: u32, error: &str) -> io::Result<()> {
    send_message(sender, message_type::EXECUTE_SERVICE_RESPONSE, service_response(call_id, Err(error.into())))
}

fn run_diagnostics(context: &ClientContext, request: &ExecuteServiceRequest, subscriptions: &Subscriptions) -> io::Result<()> {
    if request.call_id == 0 {
        return Ok(());
    }
    let sender = context.sender;
    if !sender.keyed() {
        return refuse(sender, request.call_id, "the diagnostics need a connection with the panel's API key");
    }
    let calls = subscriptions.diagnostics.clone();
    if calls.running.swap(true, Ordering::SeqCst) {
        return refuse(sender, request.call_id, "a diagnostics call on this connection is still running");
    }
    let (sender, diagnostics, call_id, with_data) = (sender.clone(), context.services.diagnostics.clone(), request.call_id, request.return_response);
    thread::spawn(move || {
        let mut last_answer = calls.last_answer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(wait) = last_answer.map(|at| DIAGNOSTICS_INTERVAL.saturating_sub(at.elapsed())) {
            thread::sleep(wait);
        }
        let pending = diagnostics.reserve();
        let result = match &pending {
            Some(_) => diagnostics.answer().map(|bytes| if with_data { bytes.to_vec() } else { Vec::new() }),
            None => Err("too many diagnostics calls at once".to_string()),
        };
        if let Err(error) = &result {
            crate::log_notice!("diagnostics not answered: {error}");
        }
        if let Err(error) = send_message(&sender, message_type::EXECUTE_SERVICE_RESPONSE, service_response(call_id, result)) {
            crate::log_notice!("diagnostics not sent, closing the connection: {error}");
            sender.close();
        }
        drop(pending);
        *last_answer = Some(Instant::now());
        drop(last_answer);
        calls.running.store(false, Ordering::SeqCst);
    });
    Ok(())
}

fn voice_fillers(context: &ClientContext, request: &ExecuteServiceRequest) -> io::Result<()> {
    let (sender, call_id, with_data) = (context.sender.clone(), request.call_id, request.return_response);
    if !sender.keyed() {
        return match call_id {
            0 => Ok(()),
            _ => refuse(&sender, call_id, "the filler words need a connection with the panel's API key"),
        };
    }
    let reply: filler_store::Reply = Box::new(move |result| {
        if let Err(error) = &result {
            crate::log_notice!("voice: filler words refused: {error}");
        }
        if call_id == 0 {
            return;
        }
        let response = service_response(call_id, result.map(|data| if with_data { data } else { Vec::new() }));
        if let Err(error) = send_message(&sender, message_type::EXECUTE_SERVICE_RESPONSE, response) {
            crate::log_notice!("voice: filler word answer not sent, closing the connection: {error}");
            sender.close();
        }
    });
    let text = |index: usize| request.args.get(index).map_or("", |argument| argument.string.as_str());
    let number = |index: usize| request.args.get(index).map_or(-1, |argument| argument.int);
    let fillers = context.device.voice.fillers();
    match request.key {
        entities::VOICE_FILLERS_USE => fillers.use_keys(
            filler_store::Keys { link: context.link.id, key: text(0).into(), key_2: text(1).into(), wake_word: text(2).into(), wake_word_2: text(3).into() },
            reply,
        ),
        entities::VOICE_FILLERS_PUT => fillers.put(filler_store::parse_put(text(0), number(1), number(2), text(3), text(4)), reply),
        _ => fillers.commit(filler_store::parse_commit(text(0), number(1), text(2)), reply),
    }
    Ok(())
}

fn start_replay(sender: &Sender, incidents: &Incidents, claimed: ReplayClaim) {
    let (sender, incidents) = (sender.clone(), incidents.clone());
    thread::spawn(move || {
        let Some(messages) = incidents.replay_messages() else {
            incidents.release_replay(&claimed);
            return;
        };
        let count = messages.len();
        for message in messages {
            if let Err(error) = send_incident_message(&sender, message) {
                crate::log_notice!("replay stopped, closing the connection: {error}");
                sender.close();
                incidents.release_replay(&claimed);
                return;
            }
        }
        crate::log_info!("replayed {count} incidents of the last 24 hours");
    });
}

fn replay_incidents(context: &ClientContext, request: &ExecuteServiceRequest, subscriptions: &mut Subscriptions, session: &mut Session) -> io::Result<()> {
    let incidents = &context.services.incidents;
    let now = Instant::now();
    subscriptions.resend_result = true;
    let claimed = if !context.sender.keyed() {
        incidents.end_grace(session, now);
        None
    } else if subscriptions.actions {
        incidents.replay(session, now)
    } else {
        incidents.end_grace(session, now);
        subscriptions.replay_pending = true;
        None
    };
    if request.call_id != 0 {
        send_message(context.sender, message_type::EXECUTE_SERVICE_RESPONSE, service_response(request.call_id, Ok(Vec::new())))?;
    }
    if let Some(claimed) = claimed {
        start_replay(context.sender, incidents, claimed);
    }
    Ok(())
}

fn execute_service(context: &ClientContext, data: &[u8], subscriptions: &mut Subscriptions, session: &mut Session) -> io::Result<()> {
    let Ok(request) = ExecuteServiceRequest::decode(data) else {
        return Ok(());
    };
    match request.key {
        entities::DIAGNOSTICS => run_diagnostics(context, &request, subscriptions),
        entities::VOICE_FILLERS_USE | entities::VOICE_FILLERS_PUT | entities::VOICE_FILLERS_COMMIT => voice_fillers(context, &request),
        entities::REPLAY_INCIDENTS => replay_incidents(context, &request, subscriptions, session),
        entities::HOME_ASSISTANT_LANGUAGE => {
            entities::home_assistant_language(context.device, &request, context.sender.keyed());
            Ok(())
        }
        _ => {
            entities::handle_service(context.device, &request, context.link);
            Ok(())
        }
    }
}

fn setup_message(message_type: u16, encrypted: bool) -> bool {
    use message_type::*;
    matches!(message_type, HELLO_REQUEST | DEVICE_INFO_REQUEST | LIST_ENTITIES_REQUEST | SUBSCRIBE_LOGS_REQUEST | PING_REQUEST | PING_RESPONSE | DISCONNECT_REQUEST | DISCONNECT_RESPONSE)
        || (encrypted && message_type == NOISE_ENCRYPTION_SET_KEY_REQUEST)
}

fn handle_message(context: &ClientContext, message_type: u16, data: &[u8], subscriptions: &mut Subscriptions, session: &mut Session) -> io::Result<bool> {
    use message_type::*;
    let ClientContext { sender, device, keys, key_session, advertisement, services, .. } = *context;
    let incidents = &services.incidents;
    if !subscriptions.hello && message_type != HELLO_REQUEST {
        return Ok(false);
    }
    if message_type == LEGACY_AUTHENTICATION_REQUEST {
        return Ok(data.is_empty());
    }
    if !sender.keyed() && !setup_message(message_type, sender.encrypted()) {
        crate::log_notice!("closing ESPHome setup connection on message type {message_type}");
        return Ok(false);
    }
    match message_type {
        HELLO_REQUEST => {
            if subscriptions.hello || HelloRequest::decode(data).is_err() {
                return Ok(false);
            }
            subscriptions.hello = true;
            send_message(
                sender,
                HELLO_RESPONSE,
                HelloResponse {
                    api_version_major: 1,
                    api_version_minor: 10,
                    server_info: format!("WallView {}", env!("CARGO_PKG_VERSION")),
                    name: device.node_name(),
                    ..Default::default()
                },
            )?;
            if sender.keyed() {
                device.tokens.connection_opened();
                device.engine.api_connection_opened();
                subscriptions.rest_session = crate::radio::open_rest_client(session.peer());
            }
        }
        GET_TIME_RESPONSE if key_session.key.is_some() => {
            if let Some(requested) = subscriptions.pending_time_request.take() {
                if let Ok(response) = GetTimeResponse::decode(data) {
                    crate::clock::apply_home_assistant(&response, requested.elapsed());
                }
                if crate::clock::source().is_none() {
                    subscriptions.next_time_request = Some(Instant::now() + TIME_REQUEST_RETRY);
                }
                incidents.hold(session, None);
            }
        }
        DEVICE_INFO_REQUEST => send_message(
            sender,
            DEVICE_INFO_RESPONSE,
            DeviceInfoResponse {
                name: device.node_name(),
                friendly_name: device.name.clone(),
                mac_address: device.mac.clone(),
                esphome_version: ESPHOME_VERSION.into(),
                model: "Sonoff NSPanel Pro".into(),
                manufacturer: "WallView".into(),
                project_name: "WallView.WallView OS".into(),
                project_version: crate::os_release::version_or_unknown().into(),
                api_encryption_supported: true,
                api_encryption_provisionable: keys.current().is_none(),
                bluetooth_proxy_feature_flags: proxy_feature_flags(sender.keyed() && device.bluetooth.proxy_enabled()),
                bluetooth_mac_address: if sender.keyed() { device.bluetooth.address().unwrap_or_default() } else { String::new() },
                voice_assistant_feature_flags: if sender.keyed() { voice::FEATURES } else { 0 },
                ..Default::default()
            },
        )?,
        LIST_ENTITIES_REQUEST => {
            if sender.keyed() {
                for (entity_type, entity) in entities::list(device) {
                    sender.send(entity_type, &entity)?;
                }
            }
            send_message(sender, LIST_ENTITIES_DONE, ListEntitiesDoneResponse::default())?;
        }
        SUBSCRIBE_HOMEASSISTANT_SERVICES_REQUEST => {
            let first = !std::mem::replace(&mut subscriptions.actions, true);
            if first && key_session.key.is_some() {
                send_message(sender, HOMEASSISTANT_ACTION_REQUEST, HomeassistantActionRequest { service: LANGUAGE_REQUESTED_EVENT.into(), is_event: true, ..Default::default() })?;
            }
            let now = Instant::now();
            incidents.subscribe(session, false, true, now);
            if std::mem::take(&mut subscriptions.replay_pending) {
                if let Some(claimed) = incidents.replay(session, now) {
                    start_replay(sender, incidents, claimed);
                }
            }
        }
        SUBSCRIBE_STATES_REQUEST => {
            subscriptions.states = true;
            for (state_type, state) in entities::all_states(device) {
                sender.send(state_type, &state)?;
            }
            for message in incidents.sensor_dump(session) {
                send_incident_message(sender, message)?;
            }
            incidents.subscribe(session, true, false, Instant::now());
            if key_session.key.is_some() && subscriptions.next_time_request.is_none() {
                request_time(sender, subscriptions)?;
                if clock::real_now().is_none() {
                    incidents.hold(session, Some(Instant::now() + TIME_ANSWER_WAIT));
                }
            }
        }
        PING_REQUEST => send_message(sender, PING_RESPONSE, PingResponse::default())?,
        PING_RESPONSE => incidents.ping_response(session),
        DISCONNECT_REQUEST => {
            incidents.disconnect_requested(session);
            send_message(sender, DISCONNECT_RESPONSE, DisconnectResponse::default())?;
            return Ok(false);
        }
        LIGHT_COMMAND_REQUEST => {
            if let Some((state_type, state)) = entities::handle_light(device, data) {
                sender.send(state_type, &state)?;
            }
        }
        SELECT_COMMAND_REQUEST => entities::handle_select(device, data, key_session.key.is_some()),
        NUMBER_COMMAND_REQUEST => {
            if let Some((state_type, state)) = entities::handle_number(device, data, key_session.key.is_some()) {
                sender.send(state_type, &state)?;
            }
        }
        SWITCH_COMMAND_REQUEST => entities::handle_switch(device, data, key_session.key.is_some()),
        SUBSCRIBE_BLUETOOTH_LE_ADVERTISEMENTS_REQUEST => {
            if device.bluetooth.proxy_enabled() && subscriptions.advertisements.is_none() {
                subscriptions.advertisements = Some(device.bluetooth.subscribe());
            }
        }
        UNSUBSCRIBE_BLUETOOTH_LE_ADVERTISEMENTS_REQUEST => subscriptions.advertisements = None,
        BUTTON_COMMAND_REQUEST => entities::handle_button(device, data),
        UPDATE_COMMAND_REQUEST => entities::handle_update(device, data),
        MEDIA_PLAYER_COMMAND_REQUEST => {
            if let Some((state_type, state)) = entities::handle_media_player(device, data) {
                sender.send(state_type, &state)?;
            }
        }
        SUBSCRIBE_VOICE_ASSISTANT_REQUEST => {
            subscriptions.voice = None;
            if SubscribeVoiceAssistantRequest::decode(data).is_ok_and(|request| request.subscribe) {
                subscriptions.voice = voice::Session::start(sender.clone(), device.clone());
            }
        }
        VOICE_ASSISTANT_RESPONSE | VOICE_ASSISTANT_EVENT_RESPONSE | VOICE_ASSISTANT_AUDIO | VOICE_ASSISTANT_TIMER_EVENT_RESPONSE => {
            if let Some(session) = &subscriptions.voice {
                session.deliver(message_type, data);
            }
        }
        VOICE_ASSISTANT_CONFIGURATION_REQUEST => send_message(sender, VOICE_ASSISTANT_CONFIGURATION_RESPONSE, voice::wake_word_configuration(&device.voice))?,
        VOICE_ASSISTANT_SET_CONFIGURATION => voice::set_wake_word_configuration(&device.voice, data),
        VOICE_ASSISTANT_ANNOUNCE_REQUEST => {
            if !subscriptions.voice.as_ref().is_some_and(|session| session.deliver(message_type, data)) {
                send_message(sender, VOICE_ASSISTANT_ANNOUNCE_FINISHED, VoiceAssistantAnnounceFinished { success: false })?
            }
        }
        EXECUTE_SERVICE_REQUEST => execute_service(context, data, subscriptions, session)?,
        SUBSCRIBE_LOGS_REQUEST if sender.keyed() => subscribe_logs(context, data, subscriptions),
        TEXT_COMMAND_REQUEST => {
            if let Some((state_type, state)) = entities::handle_text(device, data) {
                sender.send(state_type, &state)?;
            }
        }
        NOISE_ENCRYPTION_SET_KEY_REQUEST => {
            let change = NoiseEncryptionSetKeyRequest::decode(data)
                .ok()
                .and_then(|request| base64::engine::general_purpose::STANDARD.decode(&request.key).ok())
                .map_or(KeyChange::Reject, |key| key_change(&key, key_session.key.is_some()));
            let success = match change {
                KeyChange::Store(key) => keys.store(key_session, key).is_ok(),
                KeyChange::Clear => {
                    let cleared = device.invalidate_sign_in().and_then(|()| keys.clear(key_session)).is_ok();
                    if cleared {
                        crate::radio::forget_rest_client();
                        device.tokens.sign_out();
                    }
                    cleared
                }
                KeyChange::Reject => false,
            };
            let reply = send_message(sender, NOISE_ENCRYPTION_SET_KEY_RESPONSE, NoiseEncryptionSetKeyResponse { success });
            finish_key_change(change, success, reply, || {
                let mut advertisement = advertisement.lock().unwrap();
                let keyed = keys.current().is_some();
                *advertisement = None;
                *advertisement = mdns::Advertisement::start(device, keyed);
            }, || device.restart_kiosk_signed_out())?;
        }
        _ => {}
    }
    Ok(true)
}

fn custom_sounds_listing_stale(at_connect: bool, now: bool) -> bool {
    at_connect != now
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bluetooth::Advertisement;

    #[test]
    fn the_connection_closes_when_the_custom_sound_set_appears_or_disappears() {
        assert!(!custom_sounds_listing_stale(false, false));
        assert!(!custom_sounds_listing_stale(true, true));
        assert!(custom_sounds_listing_stale(false, true));
        assert!(custom_sounds_listing_stale(true, false));
    }

    #[test]
    fn batches_advertisements_by_sixteen() {
        let advertisement = Advertisement { address: 0x1122_3344_5566, address_type: 1, rssi: -60, data: vec![0x02, 0x01, 0x06] };
        let batches = raw_advertisements(vec![advertisement; 17]);
        assert_eq!(batches.iter().map(|batch| batch.advertisements.len()).collect::<Vec<_>>(), vec![16, 1]);
        assert_eq!(batches[0].advertisements[0].address, 0x1122_3344_5566);
        assert_eq!(batches[0].advertisements[0].address_type, 1);
        assert!(raw_advertisements(Vec::new()).is_empty());
    }

    #[test]
    fn reports_proxy_features_only_when_enabled() {
        assert_eq!(proxy_feature_flags(false), 0);
        assert_eq!(proxy_feature_flags(true), 0b10_0001);
    }

    #[test]
    fn losing_the_reply_does_not_skip_discovery_or_sign_out() {
        for (change, success) in [(KeyChange::Clear, true), (KeyChange::Store([7; 32]), true), (KeyChange::Clear, false)] {
            let mut advertised = false;
            let mut restarted = false;
            let reply = Err(io::Error::from(io::ErrorKind::BrokenPipe));
            let result = finish_key_change(change, success, reply, || advertised = true, || restarted = true);
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
            assert_eq!(advertised, success);
            assert_eq!(restarted, success && change == KeyChange::Clear);
        }
    }

    #[test]
    fn setup_allows_discovery_and_connection_control_and_only_noise_can_set_a_key() {
        use message_type::*;
        let common = [HELLO_REQUEST, DEVICE_INFO_REQUEST, LIST_ENTITIES_REQUEST, SUBSCRIBE_LOGS_REQUEST, PING_REQUEST, PING_RESPONSE, DISCONNECT_REQUEST, DISCONNECT_RESPONSE];
        for id in 0..=u16::MAX {
            assert_eq!(setup_message(id, false), common.contains(&id), "plaintext {id}");
            assert_eq!(setup_message(id, true), common.contains(&id) || id == NOISE_ENCRYPTION_SET_KEY_REQUEST, "Noise {id}");
        }
    }

    #[test]
    fn empty_key_clears_only_on_a_session_with_the_stored_key() {
        assert_eq!(key_change(&[], true), KeyChange::Clear);
        assert_eq!(key_change(&[], false), KeyChange::Reject);
    }

    #[test]
    fn stores_only_32_non_zero_bytes() {
        assert_eq!(key_change(&[7u8; 32], false), KeyChange::Store([7u8; 32]));
        assert_eq!(key_change(&[7u8; 32], true), KeyChange::Store([7u8; 32]));
        assert_eq!(key_change(&[0u8; 32], true), KeyChange::Reject);
        assert_eq!(key_change(&[7u8; 31], true), KeyChange::Reject);
        assert_eq!(key_change(&[7u8; 33], true), KeyChange::Reject);
    }

    #[test]
    fn only_the_owner_can_read_a_stored_or_loaded_key() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("wallview-keystore-mode-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("api.key");
        let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let keys = KeyStore::load(path.to_str().unwrap());
        keys.store(keys.snapshot(), [9u8; 32]).unwrap();
        assert_eq!(mode(), 0o600);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(KeyStore::load(path.to_str().unwrap()).current(), Some([9u8; 32]));
        assert_eq!(mode(), 0o600);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn clearing_deletes_the_key_file_and_bumps_the_generation() {
        let directory = std::env::temp_dir().join(format!("wallview-keystore-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("api.key");
        let keys = KeyStore::load(path.to_str().unwrap());
        keys.store(keys.snapshot(), [9u8; 32]).unwrap();
        assert_eq!(KeyStore::load(path.to_str().unwrap()).current(), Some([9u8; 32]));
        let session = keys.snapshot();
        keys.clear(session).unwrap();
        assert_eq!(keys.current(), None);
        assert!(!path.exists());
        assert_ne!(keys.generation(), session.generation);
        assert_eq!(KeyStore::load(path.to_str().unwrap()).current(), None);
        keys.clear(keys.snapshot()).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_connection_opened_before_a_key_change_can_neither_store_nor_clear() {
        let directory = std::env::temp_dir().join(format!("wallview-keystore-stale-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("api.key");
        let keys = KeyStore::load(path.to_str().unwrap());
        let stale = keys.snapshot();
        keys.store(keys.snapshot(), [5u8; 32]).unwrap();
        assert!(keys.store(stale, [6u8; 32]).is_err());
        assert!(keys.clear(stale).is_err());
        assert_eq!(keys.current(), Some([5u8; 32]));
        assert_eq!(KeyStore::load(path.to_str().unwrap()).current(), Some([5u8; 32]));
        fs::remove_dir_all(&directory).unwrap();
    }
}
