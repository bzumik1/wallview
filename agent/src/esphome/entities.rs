use prost::Message;

use crate::api::{
    BinarySensorStateResponse, ButtonCommandRequest, ColorMode, EntityCategory, EventResponse, ExecuteServiceRequest,
    LightCommandRequest, LightStateResponse, ListEntitiesMediaPlayerResponse, MediaPlayerCommand, MediaPlayerCommandRequest, MediaPlayerFormatPurpose,
    MediaPlayerState, MediaPlayerStateResponse, MediaPlayerSupportedFormat, ListEntitiesBinarySensorResponse, ListEntitiesButtonResponse, ListEntitiesEventResponse,
    ListEntitiesLightResponse, ListEntitiesNumberResponse, ListEntitiesSelectResponse, ListEntitiesSensorResponse, ListEntitiesServicesArgument, ListEntitiesSwitchResponse,
    ListEntitiesServicesResponse, ListEntitiesTextResponse, ListEntitiesTextSensorResponse, NumberCommandRequest, NumberMode, NumberStateResponse, SensorStateClass,
    SelectCommandRequest, SelectStateResponse, SensorStateResponse, SupportsResponseType, SwitchCommandRequest, SwitchStateResponse, ServiceArgType, TextCommandRequest, TextMode,
    TextSensorStateResponse, TextStateResponse, UpdateCommand, UpdateCommandRequest, UpdateStateResponse, ListEntitiesUpdateResponse,
};
use crate::brightness::{percent_of_duty, Level, Phase, EFFECTS};
use crate::device::Device;
use crate::incidents::{self, Reading, Sensor as IncidentSensor};
use crate::kiosk_browser::Browser;
use crate::language::Choice;
use crate::media::{self, State as MediaState};
use crate::presence::{MAXIMUM_SENSITIVITY, MINIMUM_SENSITIVITY};
use crate::radio::Mode;
use crate::screensaver::{self, Change, MAXIMUM_DELAY, MINIMUM_DELAY};
use crate::settings::{self, LightCommand, Setting};
use crate::sound::{MAXIMUM_HOLD, MAXIMUM_THRESHOLD, MINIMUM_HOLD, MINIMUM_THRESHOLD};
use crate::tokens::ApiLink;
use crate::os_release;
use crate::voice::{self, MAXIMUM_GAIN, MAXIMUM_VOLUME, MINIMUM_GAIN};
use crate::update::channel::SOURCE_LIMIT;

use super::message_type;

pub const DISPLAY: u32 = 1;
pub const ILLUMINANCE: u32 = 2;
pub const PRESENCE: u32 = 3;
pub const PROXIMITY_RAW: u32 = 4;
pub const CPU_TEMPERATURE: u32 = 5;
pub const FREE_MEMORY: u32 = 6;
pub const UPTIME: u32 = 7;
pub const WIFI_SIGNAL: u32 = 8;
pub const RESTART_PANEL: u32 = 9;
pub const RESTART_KIOSK: u32 = 10;
pub const DASHBOARD_URL: u32 = 11;
pub const IP_ADDRESS: u32 = 12;
pub const VERSION: u32 = 13;
pub const SIGN_IN_AGAIN: u32 = 14;
pub const PAIR: u32 = 15;
pub const RADIO_MODE: u32 = 16;
pub const ZIGBEE_CLIENT: u32 = 17;
pub const BLUETOOTH_PROXY: u32 = 18;
pub const AUTO_BRIGHTNESS: u32 = 19;
pub const AUTO_BRIGHTNESS_MINIMUM: u32 = 20;
pub const AUTO_BRIGHTNESS_MAXIMUM: u32 = 21;

pub const PRESENCE_SENSITIVITY: u32 = 22;
pub const VOICE_ASSISTANT: u32 = 23;
pub const MICROPHONE_GAIN: u32 = 24;
pub const LISTEN: u32 = 25;
pub const WAKE_SOUND: u32 = 26;
pub const SPEAKER_VOLUME: u32 = 27;
pub const VOICE_STATUS: u32 = 28;
pub const CPU_FREQUENCY: u32 = 29;
pub const CPU_FREQUENCY_LIMIT: u32 = 30;
pub const TEMPERATURE_SENSOR_FAULT: u32 = 31;
pub const DISPLAY_BRIGHTNESS: u32 = 32;
pub const INCIDENT: u32 = 33;
pub const LAST_RESTART_REASON: u32 = 34;
pub const LAST_RESTART_DETAIL: u32 = 35;
pub const LAST_RESTART: u32 = 36;
pub const FAULT_RESTARTS: u32 = 37;
pub const LAST_INCIDENT_DETAIL: u32 = 38;
pub const LAST_INCIDENT: u32 = 39;
pub const POWER_CUTS: u32 = 40;
pub const DIAGNOSTICS: u32 = 41;
pub const REPLAY_INCIDENTS: u32 = 42;
pub const WALLVIEW_OS: u32 = 43;
pub const UPDATE_CHANNEL: u32 = 44;
pub const UPDATE_SOURCE: u32 = 45;
pub const AUTOMATIC_UPDATE_CHECK: u32 = 46;
pub const CHECK_FOR_UPDATES: u32 = 47;
pub const LAST_UPDATE: u32 = 48;
pub const LAST_UPDATE_DETAIL: u32 = 49;
pub const PREVIOUS_VERSION: u32 = 50;
pub const SIGN_IN: u32 = 51;
pub const SPEAKER: u32 = 52;
pub const SPEAKER_TUNING: u32 = 53;
pub const FOLLOW_UP: u32 = 54;
pub const KIOSK_BROWSER: u32 = 55;
pub const KIOSK_ENGINE: u32 = 56;
pub const MICROPHONE_MUTE: u32 = 57;
pub const SCREENSAVER: u32 = 58;
pub const SCREENSAVER_DELAY: u32 = 59;
pub const WAKE_ON_PRESENCE: u32 = 60;
pub const SCREEN: u32 = 61;
pub const APPLY_RADIO_MODE: u32 = 62;
pub const RADIO_FIRMWARE: u32 = 63;
pub const RADIO_STATUS: u32 = 64;
pub const RADIO_FLASH_PROGRESS: u32 = 65;
pub const RADIO_LAST_ERROR: u32 = 66;
pub const RADIO_RUNNING_FIRMWARE: u32 = 67;
pub const SOUND_LEVEL: u32 = 68;
pub const SOUND_PRESENCE: u32 = 69;
pub const SOUND_SENSOR: u32 = 70;
pub const SOUND_THRESHOLD: u32 = 71;
pub const SOUND_HOLD: u32 = 72;
pub const WAKE_WORD_SENSITIVITY: u32 = 73;
pub const ZIGBEE_NETWORK: u32 = 74;
pub const JOIN_ZIGBEE_NETWORK: u32 = 75;
pub const LEAVE_ZIGBEE_NETWORK: u32 = 76;
pub const SOUND_SET: u32 = 77;
pub const THINKING_SOUND: u32 = 78;
pub const FILLER_WORDS: u32 = 79;
pub const VOICE_FILLERS_USE: u32 = 80;
pub const VOICE_FILLERS_PUT: u32 = 81;
pub const VOICE_FILLERS_COMMIT: u32 = 82;
pub const LANGUAGE: u32 = 83;
pub const HOME_ASSISTANT_LANGUAGE: u32 = 84;
pub const CLOCK_STYLE: u32 = 85;
pub const OPERATION_REFUSAL: u32 = 86;

const MEDIA_PAUSE: u32 = 1;
const MEDIA_VOLUME_SET: u32 = 4;
const MEDIA_VOLUME_MUTE: u32 = 8;
const MEDIA_PLAY_MEDIA: u32 = 512;
const MEDIA_VOLUME_STEP: u32 = 1024;
const MEDIA_STOP: u32 = 4096;
const MEDIA_PLAY: u32 = 16384;
const MEDIA_BROWSE_MEDIA: u32 = 131_072;
const MEDIA_ANNOUNCE: u32 = 1_048_576;
pub const MEDIA_FEATURES: u32 =
    MEDIA_PAUSE | MEDIA_VOLUME_SET | MEDIA_VOLUME_MUTE | MEDIA_PLAY_MEDIA | MEDIA_VOLUME_STEP | MEDIA_STOP | MEDIA_PLAY | MEDIA_BROWSE_MEDIA | MEDIA_ANNOUNCE;
const MEDIA_RATE: u32 = 48_000;

pub type Encoded = (u16, Vec<u8>);

fn encode(message_type: u16, message: impl Message) -> Encoded {
    (message_type, message.encode_to_vec())
}

const STATE_LIMIT: usize = 255;

fn bounded_state(state: String) -> String {
    if state.chars().nth(STATE_LIMIT).is_none() {
        return state;
    }
    state.chars().take(STATE_LIMIT - 1).chain(['…']).collect()
}

fn text_sensor_state(key: u32, state: Option<String>) -> Encoded {
    let missing_state = state.is_none();
    let state = state.map(bounded_state).unwrap_or_default();
    encode(message_type::TEXT_SENSOR_STATE, TextSensorStateResponse { key, state, missing_state, ..Default::default() })
}

struct Sensor {
    key: u32,
    object_id: &'static str,
    name: &'static str,
    unit: &'static str,
    device_class: &'static str,
    decimals: i32,
    diagnostic: bool,
    icon: &'static str,
}

const SENSORS: [Sensor; 8] = [
    Sensor { key: ILLUMINANCE, object_id: "illuminance", name: "Illuminance", unit: "lx", device_class: "illuminance", decimals: 1, diagnostic: false, icon: "" },
    Sensor { key: PROXIMITY_RAW, object_id: "proximity", name: "Proximity", unit: "", device_class: "", decimals: 0, diagnostic: true, icon: "mdi:hand-wave" },
    Sensor { key: CPU_TEMPERATURE, object_id: "cpu_temperature", name: "CPU temperature", unit: "°C", device_class: "temperature", decimals: 1, diagnostic: true, icon: "" },
    Sensor { key: CPU_FREQUENCY, object_id: "cpu_frequency", name: "CPU frequency", unit: "MHz", device_class: "frequency", decimals: 0, diagnostic: true, icon: "" },
    Sensor { key: CPU_FREQUENCY_LIMIT, object_id: "cpu_frequency_limit", name: "CPU frequency limit", unit: "MHz", device_class: "frequency", decimals: 0, diagnostic: true, icon: "" },
    Sensor { key: FREE_MEMORY, object_id: "free_memory", name: "Free memory", unit: "MB", device_class: "", decimals: 0, diagnostic: true, icon: "mdi:memory" },
    Sensor { key: UPTIME, object_id: "uptime", name: "Uptime", unit: "s", device_class: "duration", decimals: 0, diagnostic: true, icon: "" },
    Sensor { key: WIFI_SIGNAL, object_id: "wifi_signal", name: "Wi-Fi signal", unit: "dBm", device_class: "signal_strength", decimals: 0, diagnostic: true, icon: "" },
];

fn category(diagnostic: bool) -> i32 {
    if diagnostic {
        EntityCategory::Diagnostic as i32
    } else {
        EntityCategory::None as i32
    }
}

pub fn list(device: &Device) -> Vec<Encoded> {
    let mut messages = vec![encode(
        message_type::LIST_ENTITIES_LIGHT,
        ListEntitiesLightResponse {
            object_id: "display".into(),
            key: DISPLAY,
            name: "Display".into(),
            supported_color_modes: vec![ColorMode::Brightness as i32],
            effects: EFFECTS.map(String::from).to_vec(),
            icon: "mdi:tablet-dashboard".into(),
            ..Default::default()
        },
    )];
    messages.push(encode(
        message_type::LIST_ENTITIES_BINARY_SENSOR,
        ListEntitiesBinarySensorResponse {
            object_id: "presence".into(),
            key: PRESENCE,
            name: "Presence".into(),
            device_class: "occupancy".into(),
            ..Default::default()
        },
    ));
    messages.push(encode(
        message_type::LIST_ENTITIES_BINARY_SENSOR,
        ListEntitiesBinarySensorResponse {
            object_id: "temperature_sensor".into(),
            key: TEMPERATURE_SENSOR_FAULT,
            name: "Temperature sensor".into(),
            device_class: "problem".into(),
            entity_category: EntityCategory::Diagnostic as i32,
            ..Default::default()
        },
    ));
    messages.push(encode(
        message_type::LIST_ENTITIES_BINARY_SENSOR,
        ListEntitiesBinarySensorResponse {
            object_id: "radio_client_connected".into(),
            key: ZIGBEE_CLIENT,
            name: "Radio client connected".into(),
            device_class: "connectivity".into(),
            icon: "mdi:lan-connect".into(),
            entity_category: EntityCategory::Diagnostic as i32,
            ..Default::default()
        },
    ));
    messages.push(encode(
        message_type::LIST_ENTITIES_SELECT,
        ListEntitiesSelectResponse {
            object_id: "radio_mode".into(),
            key: RADIO_MODE,
            name: "Radio mode".into(),
            icon: "mdi:radio-tower".into(),
            options: device.radio.offered().iter().map(|mode| mode.label().to_string()).collect(),
            entity_category: EntityCategory::Config as i32,
            ..Default::default()
        },
    ));
    messages.extend(radio_entities());
    messages.push(encode(
        message_type::LIST_ENTITIES_SWITCH,
        ListEntitiesSwitchResponse {
            object_id: "bluetooth_proxy".into(),
            key: BLUETOOTH_PROXY,
            name: "Bluetooth proxy".into(),
            icon: "mdi:bluetooth".into(),
            entity_category: EntityCategory::Config as i32,
            ..Default::default()
        },
    ));
    messages.push(encode(
        message_type::LIST_ENTITIES_SWITCH,
        ListEntitiesSwitchResponse {
            object_id: "auto_brightness".into(),
            key: AUTO_BRIGHTNESS,
            name: "Auto brightness".into(),
            icon: "mdi:brightness-auto".into(),
            entity_category: EntityCategory::Config as i32,
            ..Default::default()
        },
    ));
    for (key, object_id, name, icon) in [
        (DISPLAY_BRIGHTNESS, "display_brightness", "Display brightness", "mdi:brightness-6"),
        (AUTO_BRIGHTNESS_MINIMUM, "auto_brightness_minimum", "Auto brightness minimum", "mdi:brightness-4"),
        (AUTO_BRIGHTNESS_MAXIMUM, "auto_brightness_maximum", "Auto brightness maximum", "mdi:brightness-7"),
    ] {
        messages.push(encode(
            message_type::LIST_ENTITIES_NUMBER,
            ListEntitiesNumberResponse {
                object_id: object_id.into(),
                key,
                name: name.into(),
                icon: icon.into(),
                min_value: 1.0,
                max_value: 100.0,
                step: 1.0,
                unit_of_measurement: "%".into(),
                mode: NumberMode::Slider as i32,
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ));
    }
    messages.push(encode(
        message_type::LIST_ENTITIES_NUMBER,
        ListEntitiesNumberResponse {
            object_id: "presence_sensitivity".into(),
            key: PRESENCE_SENSITIVITY,
            name: "Presence sensitivity".into(),
            icon: "mdi:motion-sensor".into(),
            min_value: MINIMUM_SENSITIVITY as f32,
            max_value: MAXIMUM_SENSITIVITY as f32,
            step: 1.0,
            unit_of_measurement: "%".into(),
            mode: NumberMode::Slider as i32,
            entity_category: EntityCategory::Config as i32,
            ..Default::default()
        },
    ));
    messages.extend(screensaver_entities());
    messages.push(language_entity());
    messages.extend(voice_entities());
    messages.extend(sound_entities());
    messages.push(media_player_entity());
    for sensor in &SENSORS {
        messages.push(encode(
            message_type::LIST_ENTITIES_SENSOR,
            ListEntitiesSensorResponse {
                object_id: sensor.object_id.into(),
                key: sensor.key,
                name: sensor.name.into(),
                icon: sensor.icon.into(),
                unit_of_measurement: sensor.unit.into(),
                accuracy_decimals: sensor.decimals,
                device_class: sensor.device_class.into(),
                state_class: SensorStateClass::StateClassMeasurement as i32,
                entity_category: category(sensor.diagnostic),
                ..Default::default()
            },
        ));
    }
    for (key, object_id, name, icon) in [
        (RESTART_PANEL, "restart", "Restart", ""),
        (RESTART_KIOSK, "restart_kiosk", "Restart kiosk", "mdi:web-refresh"),
        (SIGN_IN_AGAIN, "sign_in_again", "Sign in again", "mdi:login"),
    ] {
        messages.push(encode(
            message_type::LIST_ENTITIES_BUTTON,
            ListEntitiesButtonResponse {
                object_id: object_id.into(),
                key,
                name: name.into(),
                icon: icon.into(),
                device_class: if key == RESTART_PANEL { "restart".into() } else { String::new() },
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ));
    }
    messages.push(encode(
        message_type::LIST_ENTITIES_TEXT,
        ListEntitiesTextResponse {
            object_id: "dashboard_url".into(),
            key: DASHBOARD_URL,
            name: "Dashboard URL".into(),
            icon: "mdi:link-variant".into(),
            entity_category: EntityCategory::Config as i32,
            min_length: 0,
            max_length: 255,
            mode: TextMode::Text as i32,
            ..Default::default()
        },
    ));
    for (key, object_id, name, icon) in [
        (IP_ADDRESS, "ip_address", "IP address", "mdi:ip-network"),
        (VERSION, "version", "WallView version", "mdi:package-variant"),
    ] {
        messages.push(encode(
            message_type::LIST_ENTITIES_TEXT_SENSOR,
            ListEntitiesTextSensorResponse {
                object_id: object_id.into(),
                key,
                name: name.into(),
                icon: icon.into(),
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ));
    }
    messages.extend(incident_entities());
    messages.extend(update_entities(device));
    messages.extend(kiosk_entities());
    messages.push(encode(
        message_type::LIST_ENTITIES_SERVICES,
        ListEntitiesServicesResponse {
            name: "pair".into(),
            key: PAIR,
            args: vec![ListEntitiesServicesArgument { name: "secret".into(), r#type: ServiceArgType::String as i32, ..Default::default() }],
            ..Default::default()
        },
    ));
    messages.push(encode(
        message_type::LIST_ENTITIES_SERVICES,
        ListEntitiesServicesResponse {
            name: "home_assistant_language".into(),
            key: HOME_ASSISTANT_LANGUAGE,
            args: vec![ListEntitiesServicesArgument { name: "language".into(), r#type: ServiceArgType::String as i32, ..Default::default() }],
            ..Default::default()
        },
    ));
    for (name, key, supports_response) in [("diagnostics", DIAGNOSTICS, SupportsResponseType::SupportsResponseOnly), ("replay_incidents", REPLAY_INCIDENTS, SupportsResponseType::SupportsResponseStatus)] {
        messages.push(encode(
            message_type::LIST_ENTITIES_SERVICES,
            ListEntitiesServicesResponse { name: name.into(), key, args: Vec::new(), supports_response: supports_response as i32, ..Default::default() },
        ));
    }
    messages.extend(voice_filler_services());
    messages
}

fn voice_filler_services() -> Vec<Encoded> {
    use ServiceArgType::{Int, String as Text};
    let status = SupportsResponseType::SupportsResponseStatus;
    [
        ("voice_fillers_use", VOICE_FILLERS_USE, &[("key", Text), ("key_2", Text), ("wake_word", Text), ("wake_word_2", Text)][..], SupportsResponseType::SupportsResponseOnly),
        ("voice_fillers_put", VOICE_FILLERS_PUT, &[("key", Text), ("index", Int), ("count", Int), ("text", Text), ("audio", Text)][..], status),
        ("voice_fillers_commit", VOICE_FILLERS_COMMIT, &[("key", Text), ("count", Int), ("language", Text)][..], status),
    ]
    .into_iter()
    .map(|(name, key, arguments, supports_response)| {
        let args = arguments.iter().map(|&(name, kind)| ListEntitiesServicesArgument { name: name.into(), r#type: kind as i32, ..Default::default() }).collect();
        encode(
            message_type::LIST_ENTITIES_SERVICES,
            ListEntitiesServicesResponse { name: name.into(), key, args, supports_response: supports_response as i32, ..Default::default() },
        )
    })
    .collect()
}

fn incident_entities() -> Vec<Encoded> {
    let mut messages = vec![encode(
        message_type::LIST_ENTITIES_EVENT,
        ListEntitiesEventResponse {
            object_id: "incident".into(),
            key: INCIDENT,
            name: "Incident".into(),
            icon: "mdi:alert-circle-outline".into(),
            entity_category: EntityCategory::None as i32,
            event_types: incidents::KINDS.iter().map(|kind| kind.to_string()).collect(),
            ..Default::default()
        },
    )];
    for (key, object_id, name, icon, device_class) in [
        (LAST_RESTART_REASON, "last_restart_reason", "Last restart reason", "mdi:restart-alert", ""),
        (LAST_RESTART_DETAIL, "last_restart_detail", "Last restart detail", "mdi:text-box-outline", ""),
        (LAST_RESTART, "last_restart", "Last restart", "mdi:restart", "timestamp"),
        (LAST_INCIDENT_DETAIL, "last_incident_detail", "Last incident detail", "mdi:text-box-outline", ""),
        (LAST_INCIDENT, "last_incident", "Last incident", "mdi:alert-circle-outline", "timestamp"),
        (SIGN_IN, "sign_in", "Sign-in", "mdi:account-key-outline", ""),
    ] {
        messages.push(encode(
            message_type::LIST_ENTITIES_TEXT_SENSOR,
            ListEntitiesTextSensorResponse {
                object_id: object_id.into(),
                key,
                name: name.into(),
                icon: icon.into(),
                device_class: device_class.into(),
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ));
    }
    for (key, object_id, name, icon) in [
        (FAULT_RESTARTS, "fault_restarts", "Fault restarts", "mdi:alert-octagon-outline"),
        (POWER_CUTS, "power_cuts", "Power cuts", "mdi:power-plug-off-outline"),
    ] {
        messages.push(encode(
            message_type::LIST_ENTITIES_SENSOR,
            ListEntitiesSensorResponse {
                object_id: object_id.into(),
                key,
                name: name.into(),
                icon: icon.into(),
                accuracy_decimals: 0,
                state_class: SensorStateClass::StateClassTotalIncreasing as i32,
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ));
    }
    messages
}

pub fn incident_event(kind: &str) -> Encoded {
    encode(message_type::EVENT_RESPONSE, EventResponse { key: INCIDENT, event_type: kind.into(), ..Default::default() })
}

fn sensor_key(sensor: IncidentSensor) -> u32 {
    match sensor {
        IncidentSensor::RestartReason => LAST_RESTART_REASON,
        IncidentSensor::RestartDetail => LAST_RESTART_DETAIL,
        IncidentSensor::RestartTime => LAST_RESTART,
        IncidentSensor::FaultRestarts => FAULT_RESTARTS,
        IncidentSensor::IncidentDetail => LAST_INCIDENT_DETAIL,
        IncidentSensor::IncidentTime => LAST_INCIDENT,
        IncidentSensor::PowerCuts => POWER_CUTS,
    }
}

pub fn reading_state(sensor: IncidentSensor, reading: &Reading) -> Encoded {
    let key = sensor_key(sensor);
    match reading {
        Reading::Text(value) => text_sensor_state(key, value.clone()),
        Reading::Count(value) => encode(
            message_type::SENSOR_STATE,
            SensorStateResponse { key, state: value.map_or(f32::NAN, |count| count as f32), missing_state: value.is_none(), ..Default::default() },
        ),
    }
}

fn update_entities(device: &Device) -> Vec<Encoded> {
    vec![
        encode(
            message_type::LIST_ENTITIES_UPDATE,
            ListEntitiesUpdateResponse {
                object_id: "wallview_os".into(),
                key: WALLVIEW_OS,
                name: "WallView OS".into(),
                device_class: "firmware".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SELECT,
            ListEntitiesSelectResponse {
                object_id: "update_channel".into(),
                key: UPDATE_CHANNEL,
                name: "Update channel".into(),
                icon: "mdi:source-branch".into(),
                options: device.update.channels().iter().map(|channel| channel.label().to_string()).collect(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_TEXT,
            ListEntitiesTextResponse {
                object_id: "update_source_url".into(),
                key: UPDATE_SOURCE,
                name: "Update source URL".into(),
                icon: "mdi:web".into(),
                entity_category: EntityCategory::Config as i32,
                min_length: 0,
                max_length: SOURCE_LIMIT as u32,
                mode: TextMode::Text as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SWITCH,
            ListEntitiesSwitchResponse {
                object_id: "check_for_updates_automatically".into(),
                key: AUTOMATIC_UPDATE_CHECK,
                name: "Check for updates automatically".into(),
                icon: "mdi:update".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_BUTTON,
            ListEntitiesButtonResponse {
                object_id: "check_for_updates".into(),
                key: CHECK_FOR_UPDATES,
                name: "Check for updates".into(),
                icon: "mdi:cloud-search-outline".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_TEXT_SENSOR,
            ListEntitiesTextSensorResponse {
                object_id: "last_update".into(),
                key: LAST_UPDATE,
                name: "Last update".into(),
                icon: "mdi:update".into(),
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_TEXT_SENSOR,
            ListEntitiesTextSensorResponse {
                object_id: "last_update_detail".into(),
                key: LAST_UPDATE_DETAIL,
                name: "Last update detail".into(),
                icon: "mdi:text-box-outline".into(),
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_TEXT_SENSOR,
            ListEntitiesTextSensorResponse {
                object_id: "operation_refusal".into(),
                key: OPERATION_REFUSAL,
                name: "Operation refusal".into(),
                icon: "mdi:text-box-outline".into(),
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_BUTTON,
            ListEntitiesButtonResponse {
                object_id: "previous_version".into(),
                key: PREVIOUS_VERSION,
                name: "Previous version".into(),
                icon: "mdi:history".into(),
                entity_category: EntityCategory::Config as i32,
                disabled_by_default: true,
                ..Default::default()
            },
        ),
    ]
}

fn kiosk_entities() -> Vec<Encoded> {
    vec![
        encode(
            message_type::LIST_ENTITIES_SELECT,
            ListEntitiesSelectResponse {
                object_id: "kiosk_browser".into(),
                key: KIOSK_BROWSER,
                name: "Kiosk browser".into(),
                icon: "mdi:web".into(),
                options: Browser::ALL.iter().map(|browser| browser.label().to_string()).collect(),
                entity_category: EntityCategory::Config as i32,
                disabled_by_default: true,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_TEXT_SENSOR,
            ListEntitiesTextSensorResponse {
                object_id: "kiosk_engine".into(),
                key: KIOSK_ENGINE,
                name: "Kiosk engine".into(),
                icon: "mdi:application-cog-outline".into(),
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ),
    ]
}

pub fn kiosk_states(device: &Device) -> Vec<Encoded> {
    let (shown, engine) = device.kiosk_browser.view();
    vec![
        encode(message_type::SELECT_STATE, SelectStateResponse { key: KIOSK_BROWSER, state: shown.map(Browser::label).unwrap_or_default().into(), missing_state: shown.is_none(), ..Default::default() }),
        encode(message_type::TEXT_SENSOR_STATE, TextSensorStateResponse { key: KIOSK_ENGINE, state: engine, missing_state: false, ..Default::default() }),
    ]
}

pub fn update_states(device: &Device) -> Vec<Encoded> {
    let report = device.update.report();
    let settings = device.update.settings();
    let last_update = device.update.last_update();
    vec![
        encode(
            message_type::UPDATE_STATE,
            UpdateStateResponse {
                key: WALLVIEW_OS,
                missing_state: false,
                current_version: report.current,
                latest_version: report.latest,
                title: report.title,
                release_summary: report.summary,
                release_url: report.url,
                in_progress: report.in_progress,
                has_progress: report.progress.is_some(),
                progress: report.progress.unwrap_or_default(),
                ..Default::default()
            },
        ),
        encode(
            message_type::SELECT_STATE,
            SelectStateResponse { key: UPDATE_CHANNEL, state: settings.channel.label().into(), missing_state: false, ..Default::default() },
        ),
        encode(message_type::TEXT_STATE, TextStateResponse { key: UPDATE_SOURCE, state: settings.source, missing_state: false, ..Default::default() }),
        encode(message_type::SWITCH_STATE, SwitchStateResponse { key: AUTOMATIC_UPDATE_CHECK, state: settings.automatic, ..Default::default() }),
        text_sensor_state(LAST_UPDATE, Some(last_update.phase.text().into())),
        text_sensor_state(LAST_UPDATE_DETAIL, Some(last_update.detail)),
        text_sensor_state(OPERATION_REFUSAL, device.update.operations.refusal().map(String::from)),
    ]
}

pub fn handle_update(device: &Device, data: &[u8]) {
    let Ok(command) = UpdateCommandRequest::decode(data) else {
        return;
    };
    if command.key == RADIO_FIRMWARE {
        if UpdateCommand::try_from(command.command) == Ok(UpdateCommand::Update) {
            device.radio.install_update();
        }
        return;
    }
    if command.key != WALLVIEW_OS {
        return;
    }
    match UpdateCommand::try_from(command.command) {
        Ok(UpdateCommand::Check) => device.update.check_now(false),
        Ok(UpdateCommand::Update) => device.update.install(),
        _ => {}
    }
}

fn screensaver_entities() -> Vec<Encoded> {
    vec![
        encode(
            message_type::LIST_ENTITIES_SELECT,
            ListEntitiesSelectResponse {
                object_id: "screensaver".into(),
                key: SCREENSAVER,
                name: "Screensaver".into(),
                icon: "mdi:power-sleep".into(),
                options: screensaver::Mode::ALL.iter().map(|mode| mode.label().to_string()).collect(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SELECT,
            ListEntitiesSelectResponse {
                object_id: "clock_style".into(),
                key: CLOCK_STYLE,
                name: "Clock style".into(),
                icon: "mdi:clock-outline".into(),
                options: screensaver::ClockStyle::ALL.iter().map(|style| style.label().to_string()).collect(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_NUMBER,
            ListEntitiesNumberResponse {
                object_id: "screensaver_delay".into(),
                key: SCREENSAVER_DELAY,
                name: "Screensaver delay".into(),
                icon: "mdi:timer-outline".into(),
                min_value: MINIMUM_DELAY as f32,
                max_value: MAXIMUM_DELAY as f32,
                step: 1.0,
                unit_of_measurement: "s".into(),
                device_class: "duration".into(),
                mode: NumberMode::Box as i32,
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SWITCH,
            ListEntitiesSwitchResponse {
                object_id: "wake_on_presence".into(),
                key: WAKE_ON_PRESENCE,
                name: "Wake on presence".into(),
                icon: "mdi:hand-wave".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_TEXT_SENSOR,
            ListEntitiesTextSensorResponse {
                object_id: "screen".into(),
                key: SCREEN,
                name: "Screen".into(),
                icon: "mdi:monitor".into(),
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ),
    ]
}

pub fn screensaver_states(device: &Device) -> Vec<Encoded> {
    let settings = device.screensaver.settings();
    let screen = device.screensaver.screen();
    vec![
        encode(
            message_type::SELECT_STATE,
            SelectStateResponse { key: SCREENSAVER, state: settings.mode.label().into(), missing_state: false, ..Default::default() },
        ),
        encode(
            message_type::SELECT_STATE,
            SelectStateResponse { key: CLOCK_STYLE, state: settings.style.label().into(), missing_state: false, ..Default::default() },
        ),
        encode(
            message_type::NUMBER_STATE,
            NumberStateResponse { key: SCREENSAVER_DELAY, state: settings.delay as f32, missing_state: false, ..Default::default() },
        ),
        encode(message_type::SWITCH_STATE, SwitchStateResponse { key: WAKE_ON_PRESENCE, state: settings.wake_on_presence, ..Default::default() }),
        text_sensor_state(SCREEN, screen.map(Into::into)),
    ]
}

fn screensaver_change(keyed: bool, change: Result<Change, &'static str>) -> Result<Change, &'static str> {
    if keyed {
        change
    } else {
        Err("no API key is provisioned")
    }
}

fn change_screensaver(device: &Device, keyed: bool, change: Result<Change, &'static str>) {
    match screensaver_change(keyed, change) {
        Ok(change) => device.screensaver.set(change),
        Err(reason) => {
            crate::log_notice!("screensaver: a setting from Home Assistant was refused: {reason}");
            device.screensaver.refused();
        }
    }
}

fn language_entity() -> Encoded {
    encode(
        message_type::LIST_ENTITIES_SELECT,
        ListEntitiesSelectResponse {
            object_id: "language".into(),
            key: LANGUAGE,
            name: "Language".into(),
            icon: "mdi:translate".into(),
            options: Choice::all().into_iter().map(|choice| choice.label().to_string()).collect(),
            entity_category: EntityCategory::Config as i32,
            ..Default::default()
        },
    )
}

pub fn language_state(device: &Device) -> Encoded {
    encode(
        message_type::SELECT_STATE,
        SelectStateResponse { key: LANGUAGE, state: device.language.choice().label().into(), missing_state: false, ..Default::default() },
    )
}

fn choose_language(device: &Device, keyed: bool, label: &str) {
    match (keyed, Choice::from_label(label)) {
        (true, Some(choice)) => device.choose_language(choice),
        (false, _) => {
            crate::log_notice!("language: a choice from Home Assistant was refused: no API key is provisioned");
            device.language.refused();
        }
        (true, None) => {
            crate::log_notice!("language: a choice from Home Assistant was refused: an unknown option");
            device.language.refused();
        }
    }
}

pub fn home_assistant_language(device: &Device, request: &ExecuteServiceRequest, keyed: bool) {
    if !keyed {
        crate::log_notice!("language: Home Assistant's language was refused: no API key is provisioned");
        return;
    }
    if let Some(argument) = request.args.first() {
        device.home_assistant_language(&argument.string);
    }
}

fn sound_entities() -> Vec<Encoded> {
    vec![
        encode(
            message_type::LIST_ENTITIES_SENSOR,
            ListEntitiesSensorResponse {
                object_id: "sound_level".into(),
                key: SOUND_LEVEL,
                name: "Sound level".into(),
                icon: "mdi:waveform".into(),
                unit_of_measurement: "dBFS".into(),
                accuracy_decimals: 0,
                state_class: SensorStateClass::StateClassMeasurement as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_BINARY_SENSOR,
            ListEntitiesBinarySensorResponse {
                object_id: "sound_presence".into(),
                key: SOUND_PRESENCE,
                name: "Sound presence".into(),
                device_class: "occupancy".into(),
                icon: "mdi:account-voice".into(),
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SWITCH,
            ListEntitiesSwitchResponse {
                object_id: "sound_sensor".into(),
                key: SOUND_SENSOR,
                name: "Sound sensor".into(),
                icon: "mdi:ear-hearing".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_NUMBER,
            ListEntitiesNumberResponse {
                object_id: "sound_threshold".into(),
                key: SOUND_THRESHOLD,
                name: "Sound threshold".into(),
                icon: "mdi:volume-vibrate".into(),
                min_value: MINIMUM_THRESHOLD as f32,
                max_value: MAXIMUM_THRESHOLD as f32,
                step: 1.0,
                unit_of_measurement: "dBFS".into(),
                mode: NumberMode::Slider as i32,
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_NUMBER,
            ListEntitiesNumberResponse {
                object_id: "sound_hold".into(),
                key: SOUND_HOLD,
                name: "Sound hold".into(),
                icon: "mdi:timer-sand".into(),
                min_value: MINIMUM_HOLD as f32,
                max_value: MAXIMUM_HOLD as f32,
                step: 1.0,
                unit_of_measurement: "s".into(),
                device_class: "duration".into(),
                mode: NumberMode::Box as i32,
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
    ]
}

pub fn sound_states(device: &Device) -> Vec<Encoded> {
    let settings = device.sound.settings();
    let level = device.sound.level();
    let present = device.sound.present();
    vec![
        encode(
            message_type::SENSOR_STATE,
            SensorStateResponse { key: SOUND_LEVEL, state: level.map_or(f32::NAN, |level| level as f32), missing_state: level.is_none(), ..Default::default() },
        ),
        encode(
            message_type::BINARY_SENSOR_STATE,
            BinarySensorStateResponse { key: SOUND_PRESENCE, state: present.unwrap_or(false), missing_state: present.is_none(), ..Default::default() },
        ),
        encode(message_type::SWITCH_STATE, SwitchStateResponse { key: SOUND_SENSOR, state: settings.enabled, ..Default::default() }),
        encode(
            message_type::NUMBER_STATE,
            NumberStateResponse { key: SOUND_THRESHOLD, state: settings.threshold as f32, missing_state: false, ..Default::default() },
        ),
        encode(message_type::NUMBER_STATE, NumberStateResponse { key: SOUND_HOLD, state: settings.hold as f32, missing_state: false, ..Default::default() }),
    ]
}

fn voice_entities() -> Vec<Encoded> {
    voice_entities_with(voice::sound_set_labels())
}

fn voice_entities_with(sound_sets: Vec<String>) -> Vec<Encoded> {
    vec![
        encode(
            message_type::LIST_ENTITIES_SELECT,
            ListEntitiesSelectResponse {
                object_id: "voice_assistant".into(),
                key: VOICE_ASSISTANT,
                name: "Voice assistant".into(),
                icon: "mdi:account-voice".into(),
                options: voice::Mode::ALL.iter().map(|mode| mode.label().to_string()).collect(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_BUTTON,
            ListEntitiesButtonResponse { object_id: "listen".into(), key: LISTEN, name: "Listen".into(), icon: "mdi:microphone-message".into(), ..Default::default() },
        ),
        encode(
            message_type::LIST_ENTITIES_SWITCH,
            ListEntitiesSwitchResponse {
                object_id: "microphone_mute".into(),
                key: MICROPHONE_MUTE,
                name: "Microphone mute".into(),
                icon: "mdi:microphone-off".into(),
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SWITCH,
            ListEntitiesSwitchResponse {
                object_id: "wake_sound".into(),
                key: WAKE_SOUND,
                name: "Wake sound".into(),
                icon: "mdi:bullhorn".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SELECT,
            ListEntitiesSelectResponse {
                object_id: "follow_up_listening".into(),
                key: FOLLOW_UP,
                name: "Follow-up listening".into(),
                icon: "mdi:message-reply-text".into(),
                options: voice::FollowUp::ALL.iter().map(|choice| choice.label().to_string()).collect(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SELECT,
            ListEntitiesSelectResponse {
                object_id: "wake_word_sensitivity".into(),
                key: WAKE_WORD_SENSITIVITY,
                name: "Wake word sensitivity".into(),
                icon: "mdi:ear-hearing".into(),
                options: voice::Sensitivity::ALL.iter().map(|sensitivity| sensitivity.label().to_string()).collect(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SELECT,
            ListEntitiesSelectResponse {
                object_id: "sound_set".into(),
                key: SOUND_SET,
                name: "Sound set".into(),
                icon: "mdi:music-note".into(),
                options: sound_sets,
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SWITCH,
            ListEntitiesSwitchResponse {
                object_id: "thinking_sound".into(),
                key: THINKING_SOUND,
                name: "Thinking sound".into(),
                icon: "mdi:head-dots-horizontal".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SWITCH,
            ListEntitiesSwitchResponse {
                object_id: "filler_words".into(),
                key: FILLER_WORDS,
                name: "Filler words".into(),
                icon: "mdi:comment-processing-outline".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_SWITCH,
            ListEntitiesSwitchResponse {
                object_id: "speaker_tuning".into(),
                key: SPEAKER_TUNING,
                name: "Speaker tuning".into(),
                icon: "mdi:tune-vertical".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_NUMBER,
            ListEntitiesNumberResponse {
                object_id: "speaker_volume".into(),
                key: SPEAKER_VOLUME,
                name: "Speaker volume".into(),
                icon: "mdi:volume-high".into(),
                min_value: 0.0,
                max_value: MAXIMUM_VOLUME as f32,
                step: 1.0,
                unit_of_measurement: "%".into(),
                mode: NumberMode::Slider as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_NUMBER,
            ListEntitiesNumberResponse {
                object_id: "microphone_gain".into(),
                key: MICROPHONE_GAIN,
                name: "Microphone gain".into(),
                icon: "mdi:microphone-plus".into(),
                min_value: MINIMUM_GAIN as f32,
                max_value: MAXIMUM_GAIN as f32,
                step: 1.0,
                unit_of_measurement: "dB".into(),
                mode: NumberMode::Slider as i32,
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_TEXT_SENSOR,
            ListEntitiesTextSensorResponse {
                object_id: "voice_status".into(),
                key: VOICE_STATUS,
                name: "Voice status".into(),
                icon: "mdi:account-voice".into(),
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ),
    ]
}

fn media_player_entity() -> Encoded {
    let format = |purpose: MediaPlayerFormatPurpose| MediaPlayerSupportedFormat {
        format: "wav".into(),
        sample_rate: MEDIA_RATE,
        num_channels: 1,
        purpose: purpose as i32,
        sample_bytes: 2,
        ..Default::default()
    };
    #[allow(deprecated)]
    let entity = ListEntitiesMediaPlayerResponse {
        object_id: "speaker".into(),
        key: SPEAKER,
        name: "Speaker".into(),
        icon: "mdi:speaker".into(),
        supports_pause: true,
        supported_formats: vec![format(MediaPlayerFormatPurpose::Default), format(MediaPlayerFormatPurpose::Announcement)],
        feature_flags: MEDIA_FEATURES,
        ..Default::default()
    };
    encode(message_type::LIST_ENTITIES_MEDIA_PLAYER, entity)
}

pub fn media_player_state(device: &Device) -> Encoded {
    let state = match device.media.state() {
        MediaState::Idle => MediaPlayerState::Idle,
        MediaState::Playing | MediaState::Announcing => MediaPlayerState::Playing,
        MediaState::Paused => MediaPlayerState::Paused,
    };
    encode(
        message_type::MEDIA_PLAYER_STATE,
        MediaPlayerStateResponse {
            key: SPEAKER,
            state: state as i32,
            volume: device.voice.volume() as f32 / MAXIMUM_VOLUME as f32,
            muted: device.media.muted(),
            ..Default::default()
        },
    )
}

pub fn handle_media_player(device: &Device, data: &[u8]) -> Option<Encoded> {
    let command = MediaPlayerCommandRequest::decode(data).ok()?;
    if command.key != SPEAKER {
        return None;
    }
    if command.has_volume && command.volume.is_finite() {
        set_volume(device, (command.volume.clamp(0.0, 1.0) * MAXIMUM_VOLUME as f32).round() as u32);
    }
    if command.has_media_url {
        device.media.play(command.media_url, command.has_announcement && command.announcement);
    } else if command.has_command {
        let volume = device.voice.volume();
        match MediaPlayerCommand::try_from(command.command) {
            Ok(MediaPlayerCommand::Play) => device.media.resume(),
            Ok(MediaPlayerCommand::Pause) => device.media.pause(),
            Ok(MediaPlayerCommand::Toggle) if matches!(device.media.state(), MediaState::Playing | MediaState::Announcing) => device.media.pause(),
            Ok(MediaPlayerCommand::Toggle) => device.media.resume(),
            Ok(MediaPlayerCommand::Stop | MediaPlayerCommand::ClearPlaylist) => device.media.stop(),
            Ok(MediaPlayerCommand::Mute) => device.media.set_muted(true),
            Ok(MediaPlayerCommand::Unmute) => device.media.set_muted(false),
            Ok(MediaPlayerCommand::VolumeUp) => set_volume(device, (volume + media::VOLUME_STEP).min(MAXIMUM_VOLUME)),
            Ok(MediaPlayerCommand::VolumeDown) => set_volume(device, volume.saturating_sub(media::VOLUME_STEP)),
            _ => {}
        }
    }
    Some(media_player_state(device))
}

fn set_volume(device: &Device, volume: u32) {
    settings::apply(device, Setting::Volume(volume), Phase::Set);
}

pub fn voice_states(device: &Device) -> Vec<Encoded> {
    vec![
        encode(
            message_type::SELECT_STATE,
            SelectStateResponse { key: VOICE_ASSISTANT, state: device.voice.mode().label().into(), missing_state: false, ..Default::default() },
        ),
        encode(message_type::SWITCH_STATE, SwitchStateResponse { key: MICROPHONE_MUTE, state: device.voice.muted(), ..Default::default() }),
        encode(message_type::SWITCH_STATE, SwitchStateResponse { key: WAKE_SOUND, state: device.voice.wake_sound(), ..Default::default() }),
        encode(message_type::SELECT_STATE, SelectStateResponse { key: FOLLOW_UP, state: device.voice.follow_up().label().into(), missing_state: false, ..Default::default() }),
        encode(
            message_type::SELECT_STATE,
            SelectStateResponse { key: WAKE_WORD_SENSITIVITY, state: device.voice.wake_sensitivity().label().into(), missing_state: false, ..Default::default() },
        ),
        encode(
            message_type::SELECT_STATE,
            SelectStateResponse { key: SOUND_SET, state: device.voice.sound_set().label().into(), missing_state: false, ..Default::default() },
        ),
        encode(message_type::SWITCH_STATE, SwitchStateResponse { key: THINKING_SOUND, state: device.voice.thinking_sound(), ..Default::default() }),
        encode(message_type::SWITCH_STATE, SwitchStateResponse { key: FILLER_WORDS, state: device.voice.filler_words(), ..Default::default() }),
        encode(message_type::SWITCH_STATE, SwitchStateResponse { key: SPEAKER_TUNING, state: device.voice.speaker_tuning(), ..Default::default() }),
        encode(
            message_type::NUMBER_STATE,
            NumberStateResponse { key: SPEAKER_VOLUME, state: device.voice.volume() as f32, missing_state: false, ..Default::default() },
        ),
        encode(
            message_type::NUMBER_STATE,
            NumberStateResponse { key: MICROPHONE_GAIN, state: device.voice.gain() as f32, missing_state: false, ..Default::default() },
        ),
        text_sensor_state(VOICE_STATUS, Some(device.voice.status().into())),
        media_player_state(device),
    ]
}

pub fn display_state(device: &Device) -> Encoded {
    let max = device.max_brightness().max(1) as f32;
    encode(
        message_type::LIGHT_STATE,
        LightStateResponse {
            key: DISPLAY,
            state: device.backlight_on(),
            brightness: device.shown_brightness() as f32 / max,
            color_mode: ColorMode::Brightness as i32,
            effect: device.brightness_control.effect().into(),
            ..Default::default()
        },
    )
}

pub fn presence_state(device: &Device) -> Option<(bool, Encoded)> {
    let near = device.presence.near()?;
    Some((
        near,
        encode(
            message_type::BINARY_SENSOR_STATE,
            BinarySensorStateResponse { key: PRESENCE, state: near, missing_state: false, ..Default::default() },
        ),
    ))
}

pub fn presence_sensitivity_state(device: &Device) -> Encoded {
    encode(
        message_type::NUMBER_STATE,
        NumberStateResponse { key: PRESENCE_SENSITIVITY, state: device.presence.sensitivity() as f32, missing_state: false, ..Default::default() },
    )
}

pub fn url_state(device: &Device) -> Encoded {
    encode(
        message_type::TEXT_STATE,
        TextStateResponse { key: DASHBOARD_URL, state: device.url(), missing_state: false, ..Default::default() },
    )
}

fn sensor_value(device: &Device, key: u32) -> Option<f64> {
    match key {
        ILLUMINANCE => device.illuminance(),
        PROXIMITY_RAW => device.proximity(),
        CPU_TEMPERATURE => device.cpu_temperature(),
        CPU_FREQUENCY => device.cpu_frequency(),
        CPU_FREQUENCY_LIMIT => device.cpu_frequency_limit(),
        FREE_MEMORY => device.free_memory_mb(),
        UPTIME => device.uptime_s(),
        WIFI_SIGNAL => device.wifi_signal_dbm(),
        _ => None,
    }
}

pub fn sensor_states(device: &Device) -> Vec<Encoded> {
    let temperature = device.cpu_temperature();
    let fault = encode(
        message_type::BINARY_SENSOR_STATE,
        BinarySensorStateResponse {
            key: TEMPERATURE_SENSOR_FAULT,
            state: temperature.is_none(),
            missing_state: false,
            ..Default::default()
        },
    );
    SENSORS
        .iter()
        .map(|sensor| {
            let value = if sensor.key == CPU_TEMPERATURE { temperature } else { sensor_value(device, sensor.key) };
            encode(
                message_type::SENSOR_STATE,
                SensorStateResponse {
                    key: sensor.key,
                    state: value.unwrap_or(f64::NAN) as f32,
                    missing_state: value.is_none(),
                    ..Default::default()
                },
            )
        })
        .chain(std::iter::once(fault))
        .collect()
}

pub fn text_sensor_states(device: &Device) -> Vec<Encoded> {
    [(IP_ADDRESS, device.ip_address()), (VERSION, os_release::version_or_unknown().to_string()), (SIGN_IN, device.tokens.status())]
        .into_iter()
        .map(|(key, state)| text_sensor_state(key, Some(state)))
        .collect()
}

pub fn sign_in_state(device: &Device) -> Encoded {
    text_sensor_state(SIGN_IN, Some(device.tokens.status()))
}

fn radio_entities() -> Vec<Encoded> {
    let text_sensor = |object_id: &str, key, name: &str, icon: &str| {
        encode(
            message_type::LIST_ENTITIES_TEXT_SENSOR,
            ListEntitiesTextSensorResponse {
                object_id: object_id.into(),
                key,
                name: name.into(),
                icon: icon.into(),
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        )
    };
    vec![
        encode(
            message_type::LIST_ENTITIES_BUTTON,
            ListEntitiesButtonResponse {
                object_id: "apply_radio_mode".into(),
                key: APPLY_RADIO_MODE,
                name: "Apply radio mode".into(),
                icon: "mdi:radio-tower".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_UPDATE,
            ListEntitiesUpdateResponse {
                object_id: "radio_firmware".into(),
                key: RADIO_FIRMWARE,
                name: "Radio firmware".into(),
                device_class: "firmware".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        text_sensor("radio_status", RADIO_STATUS, "Radio status", "mdi:radio-tower"),
        encode(
            message_type::LIST_ENTITIES_SENSOR,
            ListEntitiesSensorResponse {
                object_id: "radio_flash_progress".into(),
                key: RADIO_FLASH_PROGRESS,
                name: "Radio flash progress".into(),
                icon: "mdi:progress-upload".into(),
                unit_of_measurement: "%".into(),
                accuracy_decimals: 0,
                entity_category: EntityCategory::Diagnostic as i32,
                ..Default::default()
            },
        ),
        text_sensor("radio_last_error", RADIO_LAST_ERROR, "Radio last error", "mdi:alert-circle-outline"),
        text_sensor("radio_running_firmware", RADIO_RUNNING_FIRMWARE, "Radio running firmware", "mdi:chip"),
        text_sensor("zigbee_network", ZIGBEE_NETWORK, "Zigbee network", "mdi:zigbee"),
        encode(
            message_type::LIST_ENTITIES_BUTTON,
            ListEntitiesButtonResponse {
                object_id: "join_zigbee_network".into(),
                key: JOIN_ZIGBEE_NETWORK,
                name: "Join Zigbee network".into(),
                icon: "mdi:lan-connect".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
        encode(
            message_type::LIST_ENTITIES_BUTTON,
            ListEntitiesButtonResponse {
                object_id: "leave_zigbee_network".into(),
                key: LEAVE_ZIGBEE_NETWORK,
                name: "Leave Zigbee network".into(),
                icon: "mdi:lan-disconnect".into(),
                entity_category: EntityCategory::Config as i32,
                ..Default::default()
            },
        ),
    ]
}

pub fn radio_states(device: &Device) -> Vec<Encoded> {
    let radio = &device.radio;
    let report = radio.update_report();
    let progress = radio.progress();
    let text = |key, state: String| text_sensor_state(key, Some(state));
    vec![
        encode(
            message_type::SELECT_STATE,
            SelectStateResponse { key: RADIO_MODE, state: radio.shown_mode().label().into(), missing_state: false, ..Default::default() },
        ),
        encode(
            message_type::UPDATE_STATE,
            UpdateStateResponse {
                key: RADIO_FIRMWARE,
                missing_state: report.current.is_empty(),
                current_version: report.current,
                latest_version: report.latest,
                title: report.title,
                release_summary: report.summary,
                in_progress: report.in_progress,
                has_progress: report.progress.is_some(),
                progress: report.progress.unwrap_or_default(),
                ..Default::default()
            },
        ),
        text(RADIO_STATUS, radio.status()),
        encode(
            message_type::SENSOR_STATE,
            SensorStateResponse { key: RADIO_FLASH_PROGRESS, state: progress.map(f32::from).unwrap_or_default(), missing_state: progress.is_none(), ..Default::default() },
        ),
        text(RADIO_LAST_ERROR, radio.last_error()),
        text(RADIO_RUNNING_FIRMWARE, radio.running()),
        text(ZIGBEE_NETWORK, radio.zigbee_network()),
        encode(
            message_type::BINARY_SENSOR_STATE,
            BinarySensorStateResponse {
                key: ZIGBEE_CLIENT,
                state: device.radio.client_connected(),
                missing_state: false,
                ..Default::default()
            },
        ),
    ]
}

pub fn bluetooth_proxy_state(device: &Device) -> Encoded {
    encode(
        message_type::SWITCH_STATE,
        SwitchStateResponse { key: BLUETOOTH_PROXY, state: device.bluetooth.proxy_enabled(), ..Default::default() },
    )
}

fn display_brightness_state(device: &Device) -> Encoded {
    let percent = percent_of_duty(device.shown_brightness(), device.max_brightness());
    encode(
        message_type::NUMBER_STATE,
        NumberStateResponse { key: DISPLAY_BRIGHTNESS, state: percent as f32, missing_state: false, ..Default::default() },
    )
}

pub fn brightness_states(device: &Device) -> Vec<Encoded> {
    let settings = device.brightness_control.settings();
    let mut states = vec![
        display_state(device),
        display_brightness_state(device),
        encode(message_type::SWITCH_STATE, SwitchStateResponse { key: AUTO_BRIGHTNESS, state: settings.auto, ..Default::default() }),
    ];
    for (key, value) in [(AUTO_BRIGHTNESS_MINIMUM, settings.minimum), (AUTO_BRIGHTNESS_MAXIMUM, settings.maximum)] {
        states.push(encode(
            message_type::NUMBER_STATE,
            NumberStateResponse { key, state: value as f32, missing_state: false, ..Default::default() },
        ));
    }
    states
}

pub fn all_states(device: &Device) -> Vec<Encoded> {
    let mut states = brightness_states(device);
    states.extend([url_state(device), bluetooth_proxy_state(device)]);
    states.push(presence_sensitivity_state(device));
    states.extend(screensaver_states(device));
    states.push(language_state(device));
    states.extend(radio_states(device));
    states.extend(voice_states(device));
    states.extend(sound_states(device));
    if let Some((_, presence)) = presence_state(device) {
        states.push(presence);
    }
    states.extend(sensor_states(device));
    states.extend(text_sensor_states(device));
    states.extend(update_states(device));
    states.extend(kiosk_states(device));
    states
}

fn light_command(command: LightCommandRequest, max_brightness: u32) -> LightCommand {
    let duty = (command.brightness.clamp(0.0, 1.0) * max_brightness as f32).round() as u32;
    LightCommand {
        effect: command.has_effect.then_some(command.effect),
        brightness: command.has_brightness.then_some(duty),
        on: command.has_state.then_some(command.state),
        transition: command.has_transition_length,
    }
}

pub fn handle_light(device: &Device, data: &[u8]) -> Option<Encoded> {
    let command = LightCommandRequest::decode(data).ok()?;
    if command.key != DISPLAY {
        return None;
    }
    settings::apply_light(device, &light_command(command, device.max_brightness()));
    Some(display_state(device))
}

pub fn handle_button(device: &Device, data: &[u8]) {
    let Ok(command) = ButtonCommandRequest::decode(data) else {
        return;
    };
    match command.key {
        RESTART_PANEL => device.reboot(),
        RESTART_KIOSK => device.restart_kiosk(),
        SIGN_IN_AGAIN => device.sign_in_again(),
        LISTEN => voice::listen(device),
        CHECK_FOR_UPDATES => device.update.check_now(true),
        PREVIOUS_VERSION => device.update.previous_version(),
        APPLY_RADIO_MODE => device.radio.apply(),
        JOIN_ZIGBEE_NETWORK => device.radio.join_network(),
        LEAVE_ZIGBEE_NETWORK => device.radio.leave_network(),
        _ => {}
    }
}

pub fn handle_select(device: &Device, data: &[u8], keyed: bool) {
    let Ok(command) = SelectCommandRequest::decode(data) else {
        return;
    };
    if command.key == LANGUAGE {
        choose_language(device, keyed, &command.state);
        return;
    }
    if command.key == SCREENSAVER {
        let mode = screensaver::Mode::from_label(&command.state).ok_or("an unknown screensaver option");
        change_screensaver(device, keyed, mode.map(Change::Mode));
        return;
    }
    if command.key == CLOCK_STYLE {
        let style = screensaver::ClockStyle::from_label(&command.state).ok_or("an unknown clock style option");
        change_screensaver(device, keyed, style.map(Change::Style));
        return;
    }
    if command.key == RADIO_MODE {
        if let Some(mode) = Mode::from_label(&command.state) {
            device.radio.select(mode);
        }
    }
    if let Some(setting) = select_setting(command.key, &command.state) {
        settings::apply(device, setting, Phase::Set);
    }
    if command.key == UPDATE_CHANNEL {
        device.update.set_channel(&command.state);
    }
    if command.key == KIOSK_BROWSER {
        device.kiosk_browser.select(&command.state, keyed);
    }
    if command.key == WAKE_WORD_SENSITIVITY {
        if let Some(sensitivity) = voice::Sensitivity::from_label(&command.state) {
            device.voice.set_wake_sensitivity(sensitivity);
        }
    }
    if command.key == FOLLOW_UP {
        if let Some(choice) = voice::FollowUp::from_label(&command.state) {
            device.voice.set_follow_up(choice);
        }
    }
    if command.key == SOUND_SET {
        if let Some(set) = voice::SoundSet::from_label(&command.state) {
            device.voice.choose_sound_set(set);
        }
    }
}

fn select_setting(key: u32, state: &str) -> Option<Setting> {
    (key == VOICE_ASSISTANT).then(|| voice::Mode::from_label(state)).flatten().map(Setting::VoiceMode)
}

fn switch_setting(key: u32, state: bool) -> Option<Setting> {
    match key {
        AUTO_BRIGHTNESS => Some(Setting::AutoBrightness(state)),
        MICROPHONE_MUTE => Some(Setting::MicrophoneMute(state)),
        _ => None,
    }
}

fn number_setting(key: u32, state: f32) -> Option<Setting> {
    match key {
        DISPLAY_BRIGHTNESS => Some(Setting::Brightness(Level::Percent(state.round().clamp(1.0, 100.0) as u32))),
        SPEAKER_VOLUME => Some(Setting::Volume(state.round().clamp(0.0, MAXIMUM_VOLUME as f32) as u32)),
        _ => None,
    }
}

pub fn handle_switch(device: &Device, data: &[u8], keyed: bool) {
    let Ok(command) = SwitchCommandRequest::decode(data) else {
        return;
    };
    if command.key == WAKE_ON_PRESENCE {
        change_screensaver(device, keyed, Ok(Change::WakeOnPresence(command.state)));
        return;
    }
    if let Some(setting) = switch_setting(command.key, command.state) {
        settings::apply(device, setting, Phase::Set);
        return;
    }
    match command.key {
        BLUETOOTH_PROXY => device.bluetooth.set_proxy(command.state),
        WAKE_SOUND => device.voice.set_wake_sound(command.state),
        SOUND_SENSOR => device.sound.set_enabled(command.state),
        THINKING_SOUND => device.voice.set_thinking_sound(command.state),
        FILLER_WORDS => device.voice.set_filler_words(command.state),
        SPEAKER_TUNING => {
            device.voice.set_speaker_tuning(command.state);
            device.media.speaker().set_tuned(device.voice.speaker_tuning());
        }
        AUTOMATIC_UPDATE_CHECK => device.update.set_automatic(command.state),
        _ => {}
    }
}

pub fn handle_number(device: &Device, data: &[u8], keyed: bool) -> Option<Encoded> {
    let command = NumberCommandRequest::decode(data).ok()?;
    if command.key == SCREENSAVER_DELAY {
        change_screensaver(device, keyed, screensaver::delay_from(command.state).map(Change::Delay));
        return None;
    }
    if !command.state.is_finite() {
        return None;
    }
    match command.key {
        PRESENCE_SENSITIVITY => {
            let value = command.state.round().clamp(MINIMUM_SENSITIVITY as f32, MAXIMUM_SENSITIVITY as f32) as u32;
            device.presence.set_sensitivity(value);
            Some(presence_sensitivity_state(device))
        }
        DISPLAY_BRIGHTNESS => {
            settings::apply(device, number_setting(DISPLAY_BRIGHTNESS, command.state)?, Phase::Set);
            Some(display_brightness_state(device))
        }
        AUTO_BRIGHTNESS_MINIMUM => {
            device.brightness_control.set_minimum(command.state.round().clamp(1.0, 100.0) as u32);
            None
        }
        AUTO_BRIGHTNESS_MAXIMUM => {
            device.brightness_control.set_maximum(command.state.round().clamp(1.0, 100.0) as u32);
            None
        }
        MICROPHONE_GAIN => {
            device.voice.set_gain(command.state.round() as i32);
            None
        }
        SOUND_THRESHOLD => {
            device.sound.set_threshold(command.state.round().clamp(MINIMUM_THRESHOLD as f32, MAXIMUM_THRESHOLD as f32) as i32);
            None
        }
        SOUND_HOLD => {
            device.sound.set_hold(command.state.round().clamp(MINIMUM_HOLD as f32, MAXIMUM_HOLD as f32) as u32);
            None
        }
        SPEAKER_VOLUME => {
            settings::apply(device, number_setting(SPEAKER_VOLUME, command.state)?, Phase::Set);
            None
        }
        _ => None,
    }
}

pub fn handle_service(device: &Device, request: &ExecuteServiceRequest, link: ApiLink) {
    if request.key == PAIR {
        if let Some(argument) = request.args.first() {
            device.start_pairing(&argument.string, link);
        }
    }
}

pub fn handle_text(device: &Device, data: &[u8]) -> Option<Encoded> {
    let command = TextCommandRequest::decode(data).ok()?;
    match command.key {
        DASHBOARD_URL => {
            device.set_url(command.state.trim());
            Some(url_state(device))
        }
        UPDATE_SOURCE => {
            device.update.set_source(&command.state);
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_centre;
    use serde_json::json;

    fn sent(state: &str) -> String {
        let (kind, bytes) = text_sensor_state(RADIO_LAST_ERROR, Some(state.into()));
        assert_eq!(kind, message_type::TEXT_SENSOR_STATE);
        TextSensorStateResponse::decode(bytes.as_slice()).unwrap().state
    }

    #[test]
    fn a_text_sensor_state_fits_what_home_assistant_accepts() {
        for short in [String::new(), "The radio does not answer.".into(), "é".repeat(STATE_LIMIT)] {
            assert_eq!(sent(&short), short);
        }
        let long = format!("installing failed: {}", "é".repeat(STATE_LIMIT));
        let cut = sent(&long);
        assert_eq!(cut.chars().count(), STATE_LIMIT);
        assert_eq!(cut.strip_suffix('…'), Some(long.chars().take(STATE_LIMIT - 1).collect::<String>().as_str()));
    }

    #[test]
    fn home_assistant_and_the_control_centre_give_the_same_setting() {
        let off = LightCommandRequest { key: DISPLAY, has_state: true, state: false, ..Default::default() };
        let cases = [
            (json!({"control": "brightness", "value": 1, "phase": "end"}), number_setting(DISPLAY_BRIGHTNESS, 1.0)),
            (json!({"control": "brightness", "value": 40, "phase": "end"}), number_setting(DISPLAY_BRIGHTNESS, 40.0)),
            (json!({"control": "brightness", "value": 100, "phase": "drag"}), number_setting(DISPLAY_BRIGHTNESS, 100.0)),
            (json!({"control": "volume", "value": 0, "phase": "end"}), number_setting(SPEAKER_VOLUME, 0.0)),
            (json!({"control": "volume", "value": 55, "phase": "drag"}), number_setting(SPEAKER_VOLUME, 55.0)),
            (json!({"control": "volume", "value": 100, "phase": "end"}), number_setting(SPEAKER_VOLUME, 100.0)),
            (json!({"control": "auto_brightness", "value": true}), switch_setting(AUTO_BRIGHTNESS, true)),
            (json!({"control": "auto_brightness", "value": false}), switch_setting(AUTO_BRIGHTNESS, false)),
            (json!({"control": "microphone_mute", "value": true}), switch_setting(MICROPHONE_MUTE, true)),
            (json!({"control": "microphone_mute", "value": false}), switch_setting(MICROPHONE_MUTE, false)),
            (json!({"control": "voice_mode", "value": "off"}), select_setting(VOICE_ASSISTANT, voice::Mode::Off.label())),
            (json!({"control": "voice_mode", "value": "button"}), select_setting(VOICE_ASSISTANT, voice::Mode::Button.label())),
            (json!({"control": "display_off"}), light_command(off.clone(), 1666).settings(true).first().copied()),
        ];
        for (message, home_assistant) in cases {
            let panel = control_centre::parse(&message).map(|command| command.setting).ok();
            assert!(panel.is_some(), "{message}");
            assert_eq!(panel, home_assistant, "{message}");
        }
        assert_eq!(light_command(off, 1666).settings(true).len(), 1);
    }

    #[test]
    fn the_microphone_mute_is_a_switch_on_the_device_page() {
        let mute = voice_entities()
            .into_iter()
            .filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_SWITCH)
            .filter_map(|(_, bytes)| ListEntitiesSwitchResponse::decode(bytes.as_slice()).ok())
            .find(|entity| entity.key == MICROPHONE_MUTE)
            .unwrap();
        assert_eq!((mute.object_id.as_str(), mute.name.as_str()), ("microphone_mute", "Microphone mute"));
        assert_eq!(mute.entity_category, EntityCategory::None as i32);
        assert_eq!(select_setting(VOICE_ASSISTANT, "Wake word"), None);
        assert_eq!(switch_setting(WAKE_SOUND, true), None);
    }

    #[test]
    fn the_wake_word_sensitivity_is_a_config_select_with_voice_pe_options() {
        let select = voice_entities()
            .into_iter()
            .filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_SELECT)
            .filter_map(|(_, bytes)| ListEntitiesSelectResponse::decode(bytes.as_slice()).ok())
            .find(|entity| entity.key == WAKE_WORD_SENSITIVITY)
            .unwrap();
        assert_eq!((select.object_id.as_str(), select.name.as_str()), ("wake_word_sensitivity", "Wake word sensitivity"));
        assert_eq!(select.options, ["Slightly sensitive", "Moderately sensitive", "Very sensitive"]);
        assert_eq!(select.entity_category, EntityCategory::Config as i32);
        assert_eq!(select_setting(WAKE_WORD_SENSITIVITY, "Very sensitive"), None);
    }

    #[test]
    fn the_sound_set_is_a_config_select_that_lists_the_sets_in_order() {
        let select = voice_entities()
            .into_iter()
            .filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_SELECT)
            .filter_map(|(_, bytes)| ListEntitiesSelectResponse::decode(bytes.as_slice()).ok())
            .find(|entity| entity.key == SOUND_SET)
            .unwrap();
        assert_eq!((select.object_id.as_str(), select.name.as_str()), ("sound_set", "Sound set"));
        assert_eq!(select.options, ["Wood", "Glass", "Air", "Classic"]);
        assert_eq!(select.entity_category, EntityCategory::Config as i32);
        assert_eq!(select_setting(SOUND_SET, "Wood"), None);
    }

    #[test]
    fn the_thinking_sound_is_a_config_switch() {
        let switches: Vec<ListEntitiesSwitchResponse> = voice_entities()
            .into_iter()
            .filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_SWITCH)
            .filter_map(|(_, bytes)| ListEntitiesSwitchResponse::decode(bytes.as_slice()).ok())
            .collect();
        let thinking = switches.iter().find(|entity| entity.key == THINKING_SOUND).unwrap();
        assert_eq!((thinking.object_id.as_str(), thinking.name.as_str()), ("thinking_sound", "Thinking sound"));
        assert_eq!(thinking.entity_category, EntityCategory::Config as i32);
        assert_eq!(switch_setting(THINKING_SOUND, true), None);
    }

    #[test]
    fn filler_words_are_a_config_switch_and_three_actions() {
        let switch = voice_entities()
            .into_iter()
            .filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_SWITCH)
            .filter_map(|(_, bytes)| ListEntitiesSwitchResponse::decode(bytes.as_slice()).ok())
            .find(|entity| entity.key == FILLER_WORDS)
            .unwrap();
        assert_eq!((switch.object_id.as_str(), switch.name.as_str()), ("filler_words", "Filler words"));
        assert_eq!(switch.entity_category, EntityCategory::Config as i32);
        assert_eq!(switch_setting(FILLER_WORDS, true), None);
        let shape: Vec<String> = voice_filler_services()
            .into_iter()
            .map(|(_, bytes)| ListEntitiesServicesResponse::decode(bytes.as_slice()).unwrap())
            .map(|service| {
                let arguments: Vec<String> = service.args.iter().map(|argument| format!("{}:{}", argument.name, argument.r#type)).collect();
                format!("{}({}) {}", service.name, arguments.join(","), service.supports_response)
            })
            .collect();
        let only = SupportsResponseType::SupportsResponseOnly as i32;
        let status = SupportsResponseType::SupportsResponseStatus as i32;
        assert_eq!(
            shape,
            [
                format!("voice_fillers_use(key:3,key_2:3,wake_word:3,wake_word_2:3) {only}"),
                format!("voice_fillers_put(key:3,index:1,count:1,text:3,audio:3) {status}"),
                format!("voice_fillers_commit(key:3,count:1,language:3) {status}"),
            ]
        );
    }

    fn sound_set_options(custom_valid: bool) -> Vec<String> {
        let labels = voice::SoundSet::listed(custom_valid).into_iter().map(|set| set.label().to_string()).collect();
        voice_entities_with(labels)
            .into_iter()
            .filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_SELECT)
            .filter_map(|(_, bytes)| ListEntitiesSelectResponse::decode(bytes.as_slice()).ok())
            .find(|entity| entity.key == SOUND_SET)
            .unwrap()
            .options
    }

    #[test]
    fn the_sound_set_lists_custom_only_while_a_valid_set_is_on_disk() {
        assert_eq!(sound_set_options(false), ["Wood", "Glass", "Air", "Classic"]);
        assert_eq!(sound_set_options(true), ["Wood", "Glass", "Air", "Classic", "Custom"]);
        assert_eq!(voice::SoundSet::from_label("Custom"), Some(voice::SoundSet::Custom));
    }

    #[test]
    fn the_screensaver_settings_are_config_entities_and_the_screen_a_diagnostic_one() {
        let entities = screensaver_entities();
        let select = entities.iter().find_map(|(kind, bytes)| (*kind == message_type::LIST_ENTITIES_SELECT).then(|| ListEntitiesSelectResponse::decode(bytes.as_slice()).unwrap())).unwrap();
        assert_eq!((select.object_id.as_str(), select.name.as_str(), select.key), ("screensaver", "Screensaver", SCREENSAVER));
        assert_eq!(select.options, ["Off", "Black", "Clock"]);
        assert_eq!(select.entity_category, EntityCategory::Config as i32);
        let delay = entities.iter().find_map(|(kind, bytes)| (*kind == message_type::LIST_ENTITIES_NUMBER).then(|| ListEntitiesNumberResponse::decode(bytes.as_slice()).unwrap())).unwrap();
        assert_eq!((delay.object_id.as_str(), delay.min_value, delay.max_value, delay.step, delay.unit_of_measurement.as_str()), ("screensaver_delay", 30.0, 3600.0, 1.0, "s"));
        assert_eq!(delay.entity_category, EntityCategory::Config as i32);
        let wake = entities.iter().find_map(|(kind, bytes)| (*kind == message_type::LIST_ENTITIES_SWITCH).then(|| ListEntitiesSwitchResponse::decode(bytes.as_slice()).unwrap())).unwrap();
        assert_eq!((wake.object_id.as_str(), wake.name.as_str(), wake.entity_category), ("wake_on_presence", "Wake on presence", EntityCategory::Config as i32));
        let screen = entities.iter().find_map(|(kind, bytes)| (*kind == message_type::LIST_ENTITIES_TEXT_SENSOR).then(|| ListEntitiesTextSensorResponse::decode(bytes.as_slice()).unwrap())).unwrap();
        assert_eq!((screen.object_id.as_str(), screen.name.as_str(), screen.entity_category), ("screen", "Screen", EntityCategory::Diagnostic as i32));
        let style = entities
            .iter()
            .filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_SELECT)
            .map(|(_, bytes)| ListEntitiesSelectResponse::decode(bytes.as_slice()).unwrap())
            .find(|select| select.key == CLOCK_STYLE)
            .unwrap();
        assert_eq!((style.object_id.as_str(), style.name.as_str()), ("clock_style", "Clock style"));
        assert_eq!(style.options, ["Digits", "Analog"]);
        assert_eq!(style.entity_category, EntityCategory::Config as i32);
        let keys = [SCREENSAVER, CLOCK_STYLE, SCREENSAVER_DELAY, WAKE_ON_PRESENCE, SCREEN];
        let others = [DISPLAY, MICROPHONE_MUTE, FOLLOW_UP, PRESENCE_SENSITIVITY, VOICE_ASSISTANT, 55, 56];
        assert!(keys.iter().all(|key| !others.contains(key)));
    }

    #[test]
    fn screensaver_settings_need_an_api_key_and_valid_values() {
        assert_eq!(screensaver_change(true, Ok(Change::Delay(30))), Ok(Change::Delay(30)));
        assert_eq!(screensaver_change(false, Ok(Change::Delay(30))), Err("no API key is provisioned"));
        assert_eq!(screensaver_change(false, Ok(Change::WakeOnPresence(false))), Err("no API key is provisioned"));
        assert_eq!(screensaver_change(true, screensaver::delay_from(29.0).map(Change::Delay)), Err("a delay that is not 30 to 3600 s"));
        assert_eq!(screensaver_change(true, screensaver::delay_from(f32::NAN).map(Change::Delay)), Err("a delay that is not a number"));
        assert_eq!(screensaver_change(false, Ok(Change::Style(screensaver::ClockStyle::Analog))), Err("no API key is provisioned"));
        assert_eq!(screensaver::ClockStyle::from_label("Roman"), None);
        assert_eq!(screensaver::ClockStyle::from_label("Analog").map(Change::Style), Some(Change::Style(screensaver::ClockStyle::Analog)));
        assert_eq!(screensaver::Mode::from_label("Photos"), None);
        assert_eq!(screensaver::Mode::from_label("Black").map(Change::Mode), Some(Change::Mode(screensaver::Mode::Black)));
    }

    #[test]
    fn the_language_is_a_config_select_with_automatic_and_every_language() {
        let (kind, bytes) = language_entity();
        assert_eq!(kind, message_type::LIST_ENTITIES_SELECT);
        let select = ListEntitiesSelectResponse::decode(bytes.as_slice()).unwrap();
        assert_eq!((select.key, select.object_id.as_str(), select.name.as_str()), (LANGUAGE, "language", "Language"));
        assert_eq!(select.options, ["Automatic", "English", "Čeština"]);
        assert_eq!(select.entity_category, EntityCategory::Config as i32);
        assert_eq!([LANGUAGE, HOME_ASSISTANT_LANGUAGE], [VOICE_FILLERS_COMMIT + 1, VOICE_FILLERS_COMMIT + 2]);
    }

    #[test]
    fn the_zigbee_router_entities_are_appended_after_the_highest_key() {
        let entities = radio_entities();
        let buttons: Vec<ListEntitiesButtonResponse> =
            entities.iter().filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_BUTTON).map(|(_, bytes)| ListEntitiesButtonResponse::decode(bytes.as_slice()).unwrap()).collect();
        let button = |object_id: &str| buttons.iter().find(|button| button.object_id == object_id).unwrap();
        assert_eq!((button("join_zigbee_network").key, button("join_zigbee_network").name.as_str()), (JOIN_ZIGBEE_NETWORK, "Join Zigbee network"));
        assert_eq!((button("leave_zigbee_network").key, button("leave_zigbee_network").name.as_str()), (LEAVE_ZIGBEE_NETWORK, "Leave Zigbee network"));
        assert!(buttons.iter().filter(|button| button.object_id.ends_with("zigbee_network")).all(|button| button.entity_category == EntityCategory::Config as i32));
        let sensors: Vec<ListEntitiesTextSensorResponse> =
            entities.iter().filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_TEXT_SENSOR).map(|(_, bytes)| ListEntitiesTextSensorResponse::decode(bytes.as_slice()).unwrap()).collect();
        let network = sensors.iter().find(|sensor| sensor.object_id == "zigbee_network").unwrap();
        assert_eq!((network.key, network.name.as_str()), (ZIGBEE_NETWORK, "Zigbee network"));
        assert_eq!([ZIGBEE_NETWORK, JOIN_ZIGBEE_NETWORK, LEAVE_ZIGBEE_NETWORK], [74, 75, 76]);
        assert_eq!(ZIGBEE_NETWORK, WAKE_WORD_SENSITIVITY + 1);
    }

    #[test]
    fn the_sound_sensor_has_a_level_a_presence_and_three_config_entities() {
        let entities = sound_entities();
        let level = entities.iter().find_map(|(kind, bytes)| (*kind == message_type::LIST_ENTITIES_SENSOR).then(|| ListEntitiesSensorResponse::decode(bytes.as_slice()).unwrap())).unwrap();
        assert_eq!((level.object_id.as_str(), level.name.as_str(), level.unit_of_measurement.as_str(), level.key), ("sound_level", "Sound level", "dBFS", SOUND_LEVEL));
        assert_eq!(level.entity_category, EntityCategory::None as i32);
        let presence = entities.iter().find_map(|(kind, bytes)| (*kind == message_type::LIST_ENTITIES_BINARY_SENSOR).then(|| ListEntitiesBinarySensorResponse::decode(bytes.as_slice()).unwrap())).unwrap();
        assert_eq!((presence.object_id.as_str(), presence.device_class.as_str(), presence.key), ("sound_presence", "occupancy", SOUND_PRESENCE));
        let switch = entities.iter().find_map(|(kind, bytes)| (*kind == message_type::LIST_ENTITIES_SWITCH).then(|| ListEntitiesSwitchResponse::decode(bytes.as_slice()).unwrap())).unwrap();
        assert_eq!((switch.object_id.as_str(), switch.name.as_str(), switch.entity_category), ("sound_sensor", "Sound sensor", EntityCategory::Config as i32));
        let numbers: Vec<ListEntitiesNumberResponse> =
            entities.iter().filter(|(kind, _)| *kind == message_type::LIST_ENTITIES_NUMBER).map(|(_, bytes)| ListEntitiesNumberResponse::decode(bytes.as_slice()).unwrap()).collect();
        assert_eq!((numbers[0].object_id.as_str(), numbers[0].min_value, numbers[0].max_value, numbers[0].unit_of_measurement.as_str()), ("sound_threshold", -90.0, -20.0, "dBFS"));
        assert_eq!((numbers[1].object_id.as_str(), numbers[1].min_value, numbers[1].max_value, numbers[1].unit_of_measurement.as_str()), ("sound_hold", 5.0, 3600.0, "s"));
        assert!(numbers.iter().all(|number| number.entity_category == EntityCategory::Config as i32));
        let keys = [SOUND_LEVEL, SOUND_PRESENCE, SOUND_SENSOR, SOUND_THRESHOLD, SOUND_HOLD];
        assert!(keys.iter().all(|key| *key > RADIO_RUNNING_FIRMWARE));
    }

    #[test]
    fn reads_only_the_parts_that_a_light_command_holds() {
        let full = LightCommandRequest {
            has_state: true,
            state: true,
            has_brightness: true,
            brightness: 0.5,
            has_effect: true,
            effect: "Manual".into(),
            ..Default::default()
        };
        assert_eq!(light_command(full, 1666), LightCommand { effect: Some("Manual".into()), brightness: Some(833), on: Some(true), ..Default::default() });
        let off = LightCommandRequest { has_state: true, brightness: 0.5, effect: "Auto".into(), ..Default::default() };
        assert_eq!(light_command(off, 1666), LightCommand { on: Some(false), ..Default::default() });
    }

    #[test]
    fn keeps_the_brightness_of_a_light_command_within_the_backlight() {
        for (brightness, duty) in [(-1.0, 0), (2.0, 1666)] {
            let command = LightCommandRequest { has_brightness: true, brightness, ..Default::default() };
            assert_eq!(light_command(command, 1666).brightness, Some(duty));
        }
    }
}
