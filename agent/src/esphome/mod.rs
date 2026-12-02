mod entities;
mod frame;
mod mdns;

use std::fs;
use std::io;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use prost::Message;

use crate::api::{
    BluetoothLeRawAdvertisement, BluetoothLeRawAdvertisementsResponse, DeviceInfoResponse, DisconnectResponse, GetTimeRequest, GetTimeResponse, HelloResponse,
    HomeassistantActionRequest, ListEntitiesDoneResponse, NoiseEncryptionSetKeyRequest, NoiseEncryptionSetKeyResponse, PingRequest, PingResponse,
    SubscribeVoiceAssistantRequest, VoiceAssistantAnnounceFinished, VoiceAssistantConfigurationResponse,
};
use crate::bluetooth::Subscription;
use crate::device::Device;
use crate::voice;

use frame::Connection;
pub use frame::Sender;

const PORT: u16 = 6053;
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
const TIME_REQUEST_INTERVAL: Duration = Duration::from_secs(15 * 60);
const TIME_REQUEST_RETRY: Duration = Duration::from_secs(30);

pub mod message_type {
    pub const HELLO_REQUEST: u16 = 1;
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
    pub const SUBSCRIBE_BLUETOOTH_LE_ADVERTISEMENTS_REQUEST: u16 = 66;
    pub const UNSUBSCRIBE_BLUETOOTH_LE_ADVERTISEMENTS_REQUEST: u16 = 87;
    pub const BLUETOOTH_LE_RAW_ADVERTISEMENTS_RESPONSE: u16 = 93;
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
    pub const NOISE_ENCRYPTION_SET_KEY_REQUEST: u16 = 124;
    pub const NOISE_ENCRYPTION_SET_KEY_RESPONSE: u16 = 125;
}

#[derive(Clone)]
pub struct KeyStore {
    path: String,
    key: Arc<Mutex<Option<[u8; 32]>>>,
    generation: Arc<AtomicU64>,
}

impl KeyStore {
    pub fn load(path: &str) -> Self {
        let key = fs::read_to_string(path).ok().and_then(|text| {
            base64::engine::general_purpose::STANDARD.decode(text.trim()).ok()?.try_into().ok()
        });
        KeyStore { path: path.to_string(), key: Arc::new(Mutex::new(key)), generation: Arc::new(AtomicU64::new(0)) }
    }

    pub fn current(&self) -> Option<[u8; 32]> {
        *self.key.lock().unwrap()
    }

    fn snapshot(&self) -> Session {
        let key = self.key.lock().unwrap();
        Session { key: *key, generation: self.generation.load(Ordering::SeqCst) }
    }

    fn store(&self, session: Session, key: [u8; 32]) -> io::Result<()> {
        let encoded = base64::engine::general_purpose::STANDARD.encode(key);
        let mut current = self.key.lock().unwrap();
        self.check(session)?;
        crate::storage::write_durably(&self.path, format!("{encoded}\n").as_bytes())?;
        *current = Some(key);
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn clear(&self, session: Session) -> io::Result<()> {
        let mut current = self.key.lock().unwrap();
        self.check(session)?;
        crate::storage::remove_durably(&self.path)?;
        *current = None;
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn check(&self, session: Session) -> io::Result<()> {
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

static LAST_KEYED_MESSAGE: Mutex<Option<Instant>> = Mutex::new(None);
const KEYED_SILENCE: Duration = Duration::from_secs(60);
const KEEPALIVE_PING: Duration = Duration::from_secs(20);
const KEEPALIVE_CLOSE: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq)]
enum Keepalive {
    Wait,
    Ping,
    Close,
}

fn keepalive(silent: Duration, pinged: bool) -> Keepalive {
    if silent >= KEEPALIVE_CLOSE {
        Keepalive::Close
    } else if silent >= KEEPALIVE_PING && !pinged {
        Keepalive::Ping
    } else {
        Keepalive::Wait
    }
}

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
struct Session {
    key: Option<[u8; 32]>,
    generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyChange {
    Store([u8; 32]),
    Clear,
    Reject,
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

pub fn serve(device: Device, keys: KeyStore) {
    let advertisement = mdns::Advertisement::start(&device, keys.current().is_some());
    let listener = match TcpListener::bind(("0.0.0.0", PORT)) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("wallview-agent: cannot listen on port {PORT}: {error}");
            std::process::exit(1);
        }
    };
    let advertisement = Arc::new(Mutex::new(advertisement));
    for stream in listener.incoming().flatten() {
        let device = device.clone();
        let keys = keys.clone();
        let advertisement = advertisement.clone();
        thread::spawn(move || {
            let peer = stream.peer_addr().map(|address| address.to_string()).unwrap_or_default();
            if let Err(error) = handle_client(stream, &device, &keys, &advertisement) {
                eprintln!("wallview-agent: {peer}: {error}");
            }
        });
    }
}

#[derive(Default)]
struct Subscriptions {
    states: bool,
    actions: bool,
    advertisements: Option<Subscription>,
    voice: Option<voice::Session>,
    next_time_request: Option<Instant>,
    pending_time_request: Option<Instant>,
}

enum Incoming {
    Message(u16, Vec<u8>),
    Closed(io::Error),
}

fn handle_client(
    stream: TcpStream,
    device: &Device,
    keys: &KeyStore,
    advertisement: &Arc<Mutex<Option<mdns::Advertisement>>>,
) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let socket = stream.try_clone()?;
    socket.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let session = keys.snapshot();
    let connection = Connection::accept(stream, session.key, &device.node_name(), &device.id)?;
    socket.set_read_timeout(None)?;
    let _counted = session.key.is_some().then(KeyedConnection::open);
    let sender = connection.sender();
    let result = serve_client(connection, &sender, device, keys, session, advertisement);
    sender.close();
    result
}

fn serve_client(
    mut connection: Connection,
    sender: &Sender,
    device: &Device,
    keys: &KeyStore,
    session: Session,
    advertisement: &Arc<Mutex<Option<mdns::Advertisement>>>,
) -> io::Result<()> {

    let (incoming, messages) = mpsc::channel();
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
    let mut last_sensors = Instant::now();
    let mut last_states = Instant::now();
    let mut last_received = Instant::now();
    let mut pinged = false;
    loop {
        if keys.generation() != session.generation {
            sender.close();
            return Ok(());
        }
        let interval = if subscriptions.advertisements.is_some() { ADVERTISEMENT_INTERVAL } else { POLL_INTERVAL };
        match messages.recv_timeout(interval) {
            Ok(Incoming::Message(message_type, data)) => {
                last_received = Instant::now();
                pinged = false;
                if session.key.is_some() {
                    *LAST_KEYED_MESSAGE.lock().unwrap() = Some(last_received);
                }
                if keys.generation() != session.generation {
                    sender.close();
                    return Ok(());
                }
                if !handle_message(sender, device, keys, session, advertisement, message_type, &data, &mut subscriptions)? {
                    return Ok(());
                }
            }
            Ok(Incoming::Closed(error)) => {
                return if error.kind() == io::ErrorKind::UnexpectedEof { Ok(()) } else { Err(error) };
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if session.key.is_some() {
            match keepalive(last_received.elapsed(), pinged) {
                Keepalive::Wait => {}
                Keepalive::Ping => {
                    send_message(sender, message_type::PING_REQUEST, PingRequest::default())?;
                    pinged = true;
                }
                Keepalive::Close => {
                    sender.close();
                    return Ok(());
                }
            }
        }
        if subscriptions.next_time_request.is_some_and(|due| Instant::now() >= due) {
            request_time(sender, &mut subscriptions)?;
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
                return Ok(());
            }
        }
        if device.voice.changes() != voice_changes {
            voice_changes = device.voice.changes();
            if subscriptions.states {
                for (message_type, data) in entities::voice_states(device) {
                    sender.send(message_type, &data)?;
                }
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
        if let Some((near, state)) = entities::presence_state(device) {
            if last_presence != Some(near) {
                last_presence = Some(near);
                sender.send(state.0, &state.1)?;
            }
        }
        if last_sensors.elapsed() >= SENSOR_INTERVAL {
            last_sensors = Instant::now();
            for (message_type, data) in entities::sensor_states(device) {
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

#[allow(clippy::too_many_arguments)]
fn handle_message(
    sender: &Sender,
    device: &Device,
    keys: &KeyStore,
    session: Session,
    advertisement: &Arc<Mutex<Option<mdns::Advertisement>>>,
    message_type: u16,
    data: &[u8],
    subscriptions: &mut Subscriptions,
) -> io::Result<bool> {
    use message_type::*;
    match message_type {
        HELLO_REQUEST => send_message(
            sender,
            HELLO_RESPONSE,
            HelloResponse {
                api_version_major: 1,
                api_version_minor: 10,
                server_info: format!("WallView {}", env!("CARGO_PKG_VERSION")),
                name: device.node_name(),
                ..Default::default()
            },
        )?,
        GET_TIME_RESPONSE if session.key.is_some() => {
            if let Some(requested) = subscriptions.pending_time_request.take() {
                if let Ok(response) = GetTimeResponse::decode(data) {
                    crate::clock::apply_home_assistant(&response, requested.elapsed());
                }
                if crate::clock::source().is_none() {
                    subscriptions.next_time_request = Some(Instant::now() + TIME_REQUEST_RETRY);
                }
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
                project_version: env!("CARGO_PKG_VERSION").into(),
                api_encryption_supported: true,
                api_encryption_provisionable: keys.current().is_none(),
                bluetooth_proxy_feature_flags: proxy_feature_flags(device.bluetooth.proxy_enabled()),
                bluetooth_mac_address: device.bluetooth.address().unwrap_or_default(),
                voice_assistant_feature_flags: voice::FEATURES,
                ..Default::default()
            },
        )?,
        LIST_ENTITIES_REQUEST => {
            for (entity_type, entity) in entities::list() {
                sender.send(entity_type, &entity)?;
            }
            send_message(sender, LIST_ENTITIES_DONE, ListEntitiesDoneResponse::default())?;
        }
        SUBSCRIBE_HOMEASSISTANT_SERVICES_REQUEST => subscriptions.actions = true,
        SUBSCRIBE_STATES_REQUEST => {
            subscriptions.states = true;
            for (state_type, state) in entities::all_states(device) {
                sender.send(state_type, &state)?;
            }
            if session.key.is_some() && subscriptions.next_time_request.is_none() {
                request_time(sender, subscriptions)?;
            }
        }
        PING_REQUEST => send_message(sender, PING_RESPONSE, PingResponse::default())?,
        DISCONNECT_REQUEST => {
            send_message(sender, DISCONNECT_RESPONSE, DisconnectResponse::default())?;
            return Ok(false);
        }
        LIGHT_COMMAND_REQUEST => {
            if let Some((state_type, state)) = entities::handle_light(device, data) {
                sender.send(state_type, &state)?;
            }
        }
        SELECT_COMMAND_REQUEST => entities::handle_select(device, data),
        NUMBER_COMMAND_REQUEST => {
            if let Some((state_type, state)) = entities::handle_number(device, data) {
                sender.send(state_type, &state)?;
            }
        }
        SWITCH_COMMAND_REQUEST => entities::handle_switch(device, data),
        SUBSCRIBE_BLUETOOTH_LE_ADVERTISEMENTS_REQUEST => {
            if device.bluetooth.proxy_enabled() && subscriptions.advertisements.is_none() {
                subscriptions.advertisements = Some(device.bluetooth.subscribe());
            }
        }
        UNSUBSCRIBE_BLUETOOTH_LE_ADVERTISEMENTS_REQUEST => subscriptions.advertisements = None,
        BUTTON_COMMAND_REQUEST => entities::handle_button(device, data),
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
        VOICE_ASSISTANT_CONFIGURATION_REQUEST => send_message(
            sender,
            VOICE_ASSISTANT_CONFIGURATION_RESPONSE,
            VoiceAssistantConfigurationResponse { max_active_wake_words: 0, ..Default::default() },
        )?,
        VOICE_ASSISTANT_ANNOUNCE_REQUEST => {
            send_message(sender, VOICE_ASSISTANT_ANNOUNCE_FINISHED, VoiceAssistantAnnounceFinished { success: false })?
        }
        EXECUTE_SERVICE_REQUEST => entities::handle_service(device, data),
        TEXT_COMMAND_REQUEST => {
            if let Some((state_type, state)) = entities::handle_text(device, data) {
                sender.send(state_type, &state)?;
            }
        }
        NOISE_ENCRYPTION_SET_KEY_REQUEST => {
            let change = NoiseEncryptionSetKeyRequest::decode(data)
                .ok()
                .and_then(|request| base64::engine::general_purpose::STANDARD.decode(&request.key).ok())
                .map_or(KeyChange::Reject, |key| key_change(&key, session.key.is_some()));
            let success = match change {
                KeyChange::Store(key) => keys.store(session, key).is_ok(),
                KeyChange::Clear => device.invalidate_sign_in().and_then(|()| keys.clear(session)).is_ok(),
                KeyChange::Reject => false,
            };
            send_message(sender, NOISE_ENCRYPTION_SET_KEY_RESPONSE, NoiseEncryptionSetKeyResponse { success })?;
            if success {
                let mut advertisement = advertisement.lock().unwrap();
                let keyed = keys.current().is_some();
                *advertisement = None;
                *advertisement = mdns::Advertisement::start(device, keyed);
                drop(advertisement);
                if change == KeyChange::Clear {
                    device.restart_kiosk();
                }
            }
        }
        _ => {}
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bluetooth::Advertisement;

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
    fn pings_after_twenty_seconds_and_closes_after_sixty() {
        assert_eq!(keepalive(Duration::from_secs(19), false), Keepalive::Wait);
        assert_eq!(keepalive(Duration::from_secs(20), false), Keepalive::Ping);
        assert_eq!(keepalive(Duration::from_secs(30), true), Keepalive::Wait);
        assert_eq!(keepalive(Duration::from_secs(60), true), Keepalive::Close);
        assert_eq!(keepalive(Duration::from_secs(60), false), Keepalive::Close);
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
