mod entities;
mod frame;
mod mdns;

use std::fs;
use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use prost::Message;

use crate::api::{
    BluetoothLeRawAdvertisement, BluetoothLeRawAdvertisementsResponse, DeviceInfoResponse, DisconnectResponse, HelloResponse, HomeassistantActionRequest, ListEntitiesDoneResponse,
    NoiseEncryptionSetKeyRequest, NoiseEncryptionSetKeyResponse, PingResponse, SubscribeVoiceAssistantRequest, VoiceAssistantAnnounceFinished,
    VoiceAssistantConfigurationResponse,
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
const POLL_INTERVAL: Duration = Duration::from_millis(500);
const ADVERTISEMENT_INTERVAL: Duration = Duration::from_millis(100);
const ADVERTISEMENT_BATCH: usize = 16;
const PROXY_PASSIVE_SCAN: u32 = 1;
const PROXY_RAW_ADVERTISEMENTS: u32 = 1 << 5;
const MOUNT_TABLE: &str = "/proc/self/mountinfo";
const VOLATILE_FILE_SYSTEMS: [&str; 3] = ["tmpfs", "ramfs", "overlay"];
const STORAGE_RETRY: Duration = Duration::from_secs(5);
const SIGN_IN_REQUESTED_EVENT: &str = "esphome.wallview_sign_in_requested";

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
    writing: Arc<Mutex<()>>,
}

impl KeyStore {
    pub fn wait(path: &str, storage: &str) -> Self {
        let mut reported = None;
        loop {
            let state = fs::read_to_string(MOUNT_TABLE).map(|table| storage_state(&table, storage)).unwrap_or(Storage::Missing);
            match read_key(path, storage, state) {
                Ok(_) if reported.is_some() => {
                    eprintln!("wallview-agent: {storage} available, restarting to read it");
                    std::process::exit(0);
                }
                Ok(key) => {
                    return KeyStore { path: path.to_string(), key: Arc::new(Mutex::new(key)), generation: Arc::new(AtomicU64::new(0)), writing: Arc::new(Mutex::new(())) };
                }
                Err(reason) => {
                    if reported.as_ref() != Some(&reason) {
                        eprintln!("wallview-agent: not serving the API: {reason}");
                        reported = Some(reason);
                    }
                    thread::sleep(STORAGE_RETRY);
                }
            }
        }
    }

    pub fn current(&self) -> Option<[u8; 32]> {
        *self.key.lock().unwrap()
    }

    fn store(&self, key: [u8; 32]) -> io::Result<()> {
        let _writing = self.writing.lock().unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(key);
        let temporary = format!("{}.new", self.path);
        let written = fs::File::create(&temporary).and_then(|mut file| {
            file.write_all(format!("{encoded}\n").as_bytes())?;
            file.sync_all()
        });
        if let Err(error) = written.and_then(|_| fs::rename(&temporary, &self.path)) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        *self.key.lock().unwrap() = Some(key);
        self.generation.fetch_add(1, Ordering::SeqCst);
        match Path::new(&self.path).parent() {
            Some(directory) => fs::File::open(directory)?.sync_all(),
            None => Ok(()),
        }
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Storage {
    Missing,
    Volatile,
    ReadOnly,
    Writable,
}

fn storage_state(mount_table: &str, mount_point: &str) -> Storage {
    let Some(line) = mount_table.lines().rev().find(|line| line.split(' ').nth(4) == Some(mount_point)) else {
        return Storage::Missing;
    };
    let fields: Vec<&str> = line.split(' ').collect();
    let read_only = |options: Option<&&str>| options.is_some_and(|options| options.split(',').any(|option| option == "ro"));
    let separator = fields.iter().position(|field| *field == "-");
    let file_system = separator.and_then(|separator| fields.get(separator + 1));
    let super_options = separator.and_then(|separator| fields.get(separator + 3));
    if file_system.is_some_and(|file_system| VOLATILE_FILE_SYSTEMS.contains(file_system)) {
        Storage::Volatile
    } else if read_only(fields.get(5)) || read_only(super_options) {
        Storage::ReadOnly
    } else {
        Storage::Writable
    }
}

fn read_key(path: &str, storage: &str, state: Storage) -> Result<Option<[u8; 32]>, String> {
    match state {
        Storage::Missing => return Err(format!("{storage} is not mounted")),
        Storage::Volatile => return Err(format!("{storage} is a memory file system")),
        Storage::ReadOnly | Storage::Writable => {}
    }
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound && state == Storage::Writable => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(format!("{storage} is read-only and holds no key")),
        Err(error) => return Err(format!("cannot read {path}: {error}")),
    };
    base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .ok()
        .and_then(|key| <[u8; 32]>::try_from(key.as_slice()).ok())
        .map(Some)
        .ok_or_else(|| format!("{path} does not hold a 32-byte base64 key"))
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
    let connection = Connection::accept(stream, keys.current(), &device.node_name(), &device.id)?;
    let sender = connection.sender();
    let result = serve_client(connection, &sender, device, keys, advertisement);
    sender.close();
    result
}

fn serve_client(
    mut connection: Connection,
    sender: &Sender,
    device: &Device,
    keys: &KeyStore,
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

    let generation = keys.generation();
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
    loop {
        if keys.generation() != generation {
            sender.close();
            return Ok(());
        }
        let interval = if subscriptions.advertisements.is_some() { ADVERTISEMENT_INTERVAL } else { POLL_INTERVAL };
        match messages.recv_timeout(interval) {
            Ok(Incoming::Message(message_type, data)) => {
                if !handle_message(sender, device, keys, advertisement, message_type, &data, &mut subscriptions)? {
                    return Ok(());
                }
            }
            Ok(Incoming::Closed(error)) => {
                return if error.kind() == io::ErrorKind::UnexpectedEof { Ok(()) } else { Err(error) };
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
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

fn handle_message(
    sender: &Sender,
    device: &Device,
    keys: &KeyStore,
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
            let success = NoiseEncryptionSetKeyRequest::decode(data)
                .ok()
                .and_then(|request| base64::engine::general_purpose::STANDARD.decode(&request.key).ok())
                .and_then(|key| <[u8; 32]>::try_from(key.as_slice()).ok())
                .filter(|key| *key != [0u8; 32])
                .map(|key| keys.store(key).is_ok())
                .unwrap_or(false);
            send_message(sender, NOISE_ENCRYPTION_SET_KEY_RESPONSE, NoiseEncryptionSetKeyResponse { success })?;
            if success {
                let mut advertisement = advertisement.lock().unwrap();
                *advertisement = None;
                *advertisement = mdns::Advertisement::start(device, true);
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

    const MOUNTS: &str = "22 1 179:2 / / ro,relatime - erofs /dev/root ro\n\
        31 22 7:0 / /data rw,noatime - ext4 /dev/loop0 rw\n\
        32 22 0:25 / /data/extra rw - tmpfs tmpfs rw\n";

    fn scratch(name: &str) -> std::path::PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-keystore-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn finds_only_the_exact_mount_point_and_its_access() {
        assert_eq!(storage_state(MOUNTS, "/data"), Storage::Writable);
        assert_eq!(storage_state(MOUNTS, "/"), Storage::ReadOnly);
        assert_eq!(storage_state(MOUNTS, "/dat"), Storage::Missing);
        assert_eq!(storage_state("22 1 179:2 / / ro - erofs /dev/root ro\n", "/data"), Storage::Missing);
        assert_eq!(storage_state("", "/data"), Storage::Missing);
        assert_eq!(storage_state("31 22 7:0 / /data rw,noatime - ext4 /dev/loop0 ro,errors=remount-ro\n", "/data"), Storage::ReadOnly);
        assert_eq!(storage_state("31 22 7:0 / /data rw shared:1 - ext4 /dev/loop0 rw\n", "/data"), Storage::Writable);
        assert_eq!(storage_state("31 22 7:0 / /data ro,noatime - ext4 /dev/loop0 rw\n", "/data"), Storage::ReadOnly);
        assert_eq!(storage_state("31 22 7:0 / /data rw shared:1 master:2 - ext4 /dev/loop0 ro\n", "/data"), Storage::ReadOnly);
        assert_eq!(storage_state("31 22 7:0 /wallview-data /data rw - ext4 /dev/sda1 rw\n", "/data"), Storage::Writable);
        assert_eq!(storage_state("31 22 0:30 / /data rw - tmpfs tmpfs rw\n", "/data"), Storage::Volatile);
        assert_eq!(storage_state("31 22 0:31 / /data rw - overlay overlay rw,lowerdir=/a\n", "/data"), Storage::Volatile);
        assert_eq!(storage_state(&format!("{MOUNTS}40 22 7:1 / /data ro - ext4 /dev/loop1 ro\n"), "/data"), Storage::ReadOnly);
    }

    #[test]
    fn refuses_to_provision_when_storage_is_not_mounted() {
        let directory = scratch("unmounted");
        let path = directory.join("api.key");
        assert!(read_key(path.to_str().unwrap(), "/data", Storage::Missing).is_err());
        assert!(read_key(path.to_str().unwrap(), "/data", Storage::Volatile).is_err());
    }

    #[test]
    fn provisions_only_on_a_mounted_storage_without_a_key() {
        let directory = scratch("first-boot");
        let path = directory.join("api.key");
        assert_eq!(read_key(path.to_str().unwrap(), "/data", Storage::Writable), Ok(None));
    }

    #[test]
    fn refuses_to_provision_on_a_read_only_storage_but_serves_its_key() {
        let directory = scratch("read-only");
        let path = directory.join("api.key");
        assert!(read_key(path.to_str().unwrap(), "/data", Storage::ReadOnly).is_err());
        fs::write(&path, format!("{}\n", base64::engine::general_purpose::STANDARD.encode([5u8; 32]))).unwrap();
        assert_eq!(read_key(path.to_str().unwrap(), "/data", Storage::ReadOnly), Ok(Some([5u8; 32])));
    }

    #[test]
    fn loads_a_stored_key() {
        let directory = scratch("stored");
        let path = directory.join("api.key");
        let key = [7u8; 32];
        fs::write(&path, format!("{}\n", base64::engine::general_purpose::STANDARD.encode(key))).unwrap();
        assert_eq!(read_key(path.to_str().unwrap(), "/data", Storage::Writable), Ok(Some(key)));
    }

    #[test]
    fn refuses_to_provision_over_a_damaged_or_unreadable_key() {
        let directory = scratch("damaged");
        let path = directory.join("api.key");
        fs::write(&path, "").unwrap();
        assert!(read_key(path.to_str().unwrap(), "/data", Storage::Writable).is_err());
        fs::write(&path, "bm90IGEga2V5\n").unwrap();
        assert!(read_key(path.to_str().unwrap(), "/data", Storage::Writable).is_err());
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(read_key(path.to_str().unwrap(), "/data", Storage::Writable).is_err());
    }

    #[test]
    fn stores_a_key_durably_and_reloads_it() {
        let directory = scratch("store");
        let path = directory.join("api.key");
        let keys = KeyStore { path: path.to_str().unwrap().to_string(), key: Arc::new(Mutex::new(None)), generation: Arc::new(AtomicU64::new(0)), writing: Arc::new(Mutex::new(())) };
        keys.store([9u8; 32]).unwrap();
        assert_eq!(keys.current(), Some([9u8; 32]));
        assert_eq!(keys.generation(), 1);
        assert!(!directory.join("api.key.new").exists());
        assert_eq!(read_key(path.to_str().unwrap(), "/data", Storage::Writable), Ok(Some([9u8; 32])));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn reports_proxy_features_only_when_enabled() {
        assert_eq!(proxy_feature_flags(false), 0);
        assert_eq!(proxy_feature_flags(true), 0b10_0001);
    }
}
