use std::thread;
use std::time::{Duration, Instant};

use rumqttc::{Client, Event, LastWill, MqttOptions, Packet, QoS};
use serde_json::{json, Value};

use crate::config::Config;
use crate::device::Device;
use crate::settings::{self, LightCommand};
use crate::mqtt_discovery::{self, Topics};

const SENSOR_INTERVAL: Duration = Duration::from_secs(15);
const CHANGE_INTERVAL: Duration = Duration::from_secs(1);

pub fn run(config: Config, device: Device) {
    let topics = Topics::new(&device.id);

    let mut options = MqttOptions::new(format!("wallview-{}", device.id), &config.host, config.port);
    options.set_keep_alive(Duration::from_secs(30));
    if let (Some(username), Some(password)) = (&config.username, &config.password) {
        options.set_credentials(username, password);
    }
    options.set_last_will(LastWill::new(&topics.availability, "offline", QoS::AtLeastOnce, true));

    let (client, mut connection) = Client::new(options, 64);

    let publisher = client.clone();
    let sensor_device = device.clone();
    let sensor_topics = topics.clone();
    thread::spawn(move || {
        let mut brightness_changes = sensor_device.brightness_control.changes();
        let mut last_sensors: Option<Instant> = None;
        loop {
            if last_sensors.is_none_or(|time| time.elapsed() >= SENSOR_INTERVAL) {
                last_sensors = Some(Instant::now());
                publish_sensors(&publisher, &sensor_device, &sensor_topics);
            }
            if sensor_device.brightness_control.changes() != brightness_changes {
                brightness_changes = sensor_device.brightness_control.changes();
                publish_backlight(&publisher, &sensor_device, &sensor_topics);
            }
            thread::sleep(CHANGE_INTERVAL);
        }
    });

    for notification in connection.iter() {
        match notification {
            Ok(Event::Incoming(Packet::ConnAck(_))) => announce(&client, &device, &topics),
            Ok(Event::Incoming(Packet::Publish(message))) => {
                if message.topic == topics.restart_press && !restart_press(message.retain, message.dup, &message.payload) {
                    device.update.operations.refuse("Ignored a retained, repeated or invalid MQTT restart.");
                    continue;
                }
                let payload = String::from_utf8_lossy(&message.payload).to_string();
                handle_command(&client, &device, &topics, &message.topic, &payload);
            }
            Ok(_) => {}
            Err(error) => {
                crate::log_notice!("mqtt connection: {error}");
                thread::sleep(Duration::from_secs(5));
            }
        }
    }
}

fn publish(client: &Client, topic: &str, payload: String, retain: bool) {
    if let Err(error) = client.try_publish(topic, QoS::AtLeastOnce, retain, payload) {
        crate::log_notice!("mqtt publish {topic}: {error}");
    }
}

fn announce(client: &Client, device: &Device, topics: &Topics) {
    for (topic, payload) in mqtt_discovery::configs(device, topics) {
        publish(client, &topic, payload.to_string(), true);
    }
    for topic in [&topics.backlight_set, &topics.restart_press, &topics.url_set] {
        if let Err(error) = client.try_subscribe(topic.as_str(), QoS::AtLeastOnce) {
            crate::log_notice!("mqtt subscribe {topic}: {error}");
        }
    }
    publish(client, &topics.availability, "online".into(), true);
    publish_backlight(client, device, topics);
    publish(client, &topics.url_state, device.url(), true);
    publish_sensors(client, device, topics);
}

fn publish_backlight(client: &Client, device: &Device, topics: &Topics) {
    let state = json!({
        "state": if device.backlight_on() { "ON" } else { "OFF" },
        "brightness": device.shown_brightness(),
        "effect": device.brightness_control.effect(),
    });
    publish(client, &topics.backlight_state, state.to_string(), true);
}

fn publish_sensors(client: &Client, device: &Device, topics: &Topics) {
    let mut state = serde_json::Map::new();
    if let Some(lux) = device.illuminance() {
        state.insert("illuminance".into(), json!((lux * 10.0).round() / 10.0));
    }
    if let Some(proximity) = device.proximity() {
        state.insert("proximity".into(), json!(proximity));
    }
    let temperature = device.cpu_temperature();
    state.insert("cpu_temperature".into(), json!(temperature.map(|value| (value * 10.0).round() / 10.0)));
    state.insert("temperature_sensor".into(), json!(temperature.is_none()));
    if let Some(frequency) = device.cpu_frequency() {
        state.insert("cpu_frequency".into(), json!(frequency.round()));
    }
    if let Some(limit) = device.cpu_frequency_limit() {
        state.insert("cpu_frequency_limit".into(), json!(limit.round()));
    }
    publish(client, &topics.sensors_state, Value::Object(state).to_string(), false);
}

fn light_command(command: &Value) -> LightCommand {
    LightCommand {
        effect: command.get("effect").and_then(Value::as_str).map(str::to_string),
        brightness: command.get("brightness").and_then(Value::as_u64).map(|brightness| brightness as u32),
        on: match command.get("state").and_then(Value::as_str) {
            Some("ON") => Some(true),
            Some("OFF") => Some(false),
            _ => None,
        },
        transition: command.get("transition").is_some(),
    }
}

fn restart_press(retained: bool, duplicate: bool, payload: &[u8]) -> bool {
    !retained && !duplicate && payload == b"PRESS"
}

fn handle_command(client: &Client, device: &Device, topics: &Topics, topic: &str, payload: &str) {
    if topic == topics.backlight_set {
        if let Ok(command) = serde_json::from_str::<Value>(payload) {
            settings::apply_light(device, &light_command(&command));
        }
        publish_backlight(client, device, topics);
    } else if topic == topics.restart_press {
        device.manual_restart("mqtt", || publish(client, &topics.availability, "offline".into(), true));
    } else if topic == topics.url_set {
        device.set_url(payload.trim());
        publish(client, &topics.url_state, device.url(), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_fresh_press_can_restart() {
        assert!(restart_press(false, false, b"PRESS"));
        assert!(!restart_press(true, false, b"PRESS"));
        assert!(!restart_press(false, true, b"PRESS"));
        for malformed in [b"".as_slice(), b"press", b"PRESS\n", b"PRESS\0", &[255]] {
            assert!(!restart_press(false, false, malformed));
        }
    }

    #[test]
    fn reads_a_light_command_of_the_json_schema() {
        let command = light_command(&json!({"state": "ON", "brightness": 833, "effect": "Manual"}));
        assert_eq!(command, LightCommand { effect: Some("Manual".into()), brightness: Some(833), on: Some(true), ..Default::default() });
        assert_eq!(light_command(&json!({"state": "OFF"})), LightCommand { on: Some(false), ..Default::default() });
        assert_eq!(light_command(&json!({"brightness": 833})), LightCommand { brightness: Some(833), ..Default::default() });
        assert_eq!(light_command(&json!({"state": "ON", "transition": 2})), LightCommand { on: Some(true), transition: true, ..Default::default() });
    }

    #[test]
    fn leaves_out_the_parts_of_a_light_command_that_have_another_type() {
        let command = json!({"state": true, "brightness": "833", "effect": 1});
        assert_eq!(light_command(&command), LightCommand::default());
        assert_eq!(light_command(&json!(["ON"])), LightCommand::default());
    }
}
