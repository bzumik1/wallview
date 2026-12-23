mod api;
mod backlight_sign;
mod bluetooth;
mod brightness;
mod browser_allowed;
mod browser_grant;
mod cli;
mod clock;
mod control_centre;
mod command;
mod config;
mod dark_room;
mod device;
mod diagnostics;
mod discovery;
mod engine;
mod esphome;
mod improv;
mod incidents;
mod kiosk;
mod kiosk_browser;
mod language;
mod log;
mod mdns;
mod media;
mod mqtt;
mod mqtt_discovery;
pub mod operation;
mod os_release;
mod presence;
mod push;
mod radio;
mod redact;
mod screensaver;
mod settings;
mod single_instance;
mod sound;
mod storage;
mod tokens;
mod ui;
mod update;
mod versions;
mod voice;
mod webkit;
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
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match cli::parse(&arguments) {
        cli::Invocation::Agent => {}
        cli::Invocation::CompareVersions(rest) => std::process::exit(versions::command(rest)),
        cli::Invocation::RadioCheck(rest) => std::process::exit(radio::check_command(rest)),
        cli::Invocation::Redact => std::process::exit(redact::cli()),
        cli::Invocation::Help => std::process::exit(cli::help()),
        cli::Invocation::Version => std::process::exit(cli::version()),
        cli::Invocation::Unknown(argument) => std::process::exit(cli::unknown(argument)),
    }
    let _instance = single_instance::acquire_or_exit();
    let device = Device::detect();
    device.voice.apply_volume();
    device.media.speaker().set_tuned(device.voice.speaker_tuning());
    device.media.start();
    if storage::ready() {
        storage::remove_leftovers();
    }
    thread::spawn(browser_grant::run);
    device.screensaver.resume_after_the_clock(&device);
    if storage::ready() && device.language.enforce() {
        device.restart_kiosk();
    }

    if os_release::development() && Path::new(MQTT_CONFIG).exists() {
        match Config::load(MQTT_CONFIG) {
            Ok(config) => {
                let mqtt_device = device.clone();
                thread::spawn(move || mqtt::run(config, mqtt_device));
            }
            Err(error) => crate::log_warning!("{error}"),
        }
    }

    let bluetooth = device.bluetooth.clone();
    thread::spawn(move || bluetooth::run(bluetooth));
    let brightness_device = device.clone();
    thread::spawn(move || brightness::run(brightness_device));
    let presence_device = device.clone();
    thread::spawn(move || presence::run(presence_device));
    let dark_room_device = device.clone();
    thread::spawn(move || dark_room::run(dark_room_device));
    let screensaver_device = device.clone();
    thread::spawn(move || screensaver::run(screensaver_device));
    start_improv_when_needed(device.clone());
    let update = device.update.clone();
    thread::spawn(move || update::run(update));
    let watched_update = device.update.clone();
    thread::spawn(move || update::watch(watched_update));
    let engine = device.engine.clone();
    thread::spawn(move || engine::run(engine));
    let watched_engine = device.engine.clone();
    let probe_device = device.clone();
    thread::spawn(move || engine::watch(watched_engine, move |origin| tokens::probe(&probe_device.url(), origin)));
    let tokens_device = device.clone();
    thread::spawn(move || tokens::run(tokens_device));
    let discovery_device = device.clone();
    thread::spawn(move || discovery::run(discovery_device));
    let radio = device.radio.clone();
    let (node_name, friendly_name, serial_number) = (device.node_name(), device.name.clone(), device.id.clone());
    thread::spawn(move || radio::run(radio, node_name, friendly_name, serial_number));
    let keys = esphome::KeyStore::load(API_KEY);
    let (ui_device, ui_keys) = (device.clone(), keys.clone());
    thread::spawn(move || ui::run(ui_device, ui_keys));
    let incidents = incidents::Incidents::new();
    let bluetooth_address = device.bluetooth.clone();
    incidents.start(device.mac.clone(), move || bluetooth_address.address().into_iter().collect());
    let logs = esphome::logs::LiveLogs::new();
    logs.start();
    let diagnostics = diagnostics::Diagnostics::new(incidents.clone(), logs.clone());
    diagnostics.start();
    esphome::serve(device, keys, esphome::Services { incidents, logs, diagnostics });
}
