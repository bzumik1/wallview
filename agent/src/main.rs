mod api;
mod bluetooth;
mod brightness;
mod clock;
mod config;
mod device;
mod discovery;
mod esphome;
mod improv;
mod mdns;
mod mqtt;
mod mqtt_discovery;
mod presence;
mod radio;
mod storage;
mod ui;
mod versions;
mod voice;
mod wifi;

use std::path::Path;
use std::thread;
use std::time::Duration;

use config::Config;
use device::Device;

const MQTT_CONFIG: &str = "/data/wallview/mqtt.conf";
const API_KEY: &str = "/data/wallview/api.key";
const IMPROV_GRACE: Duration = Duration::from_secs(120);

fn start_improv_when_needed(device: Device) {
    thread::spawn(move || {
        storage::wait_until_ready("Improv");
        if wifi::configured() {
            thread::sleep(IMPROV_GRACE);
            if wifi::address().is_some() {
                return;
            }
        }
        improv::run(device);
    });
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    if arguments.get(1).map(String::as_str) == Some("compare-versions") {
        std::process::exit(versions::command(&arguments[2..]));
    }
    let device = Device::detect();
    device.voice.apply_volume();
    if storage::ready() {
        storage::remove_leftovers();
    }

    if Path::new(MQTT_CONFIG).exists() {
        match Config::load(MQTT_CONFIG) {
            Ok(config) => {
                let mqtt_device = device.clone();
                thread::spawn(move || mqtt::run(config, mqtt_device));
            }
            Err(error) => eprintln!("wallview-agent: {error}"),
        }
    }

    let bluetooth = device.bluetooth.clone();
    thread::spawn(move || bluetooth::run(bluetooth));
    let brightness_device = device.clone();
    thread::spawn(move || brightness::run(brightness_device));
    let presence_device = device.clone();
    thread::spawn(move || presence::run(presence_device));
    start_improv_when_needed(device.clone());
    let discovery_device = device.clone();
    thread::spawn(move || discovery::run(discovery_device));
    let radio = device.radio.clone();
    let (node_name, friendly_name, serial_number) = (device.node_name(), device.name.clone(), device.id.clone());
    thread::spawn(move || radio::run(radio, node_name, friendly_name, serial_number));
    let keys = esphome::KeyStore::load(API_KEY);
    let (ui_device, ui_keys) = (device.clone(), keys.clone());
    thread::spawn(move || ui::run(ui_device, ui_keys));
    esphome::serve(device, keys);
}
