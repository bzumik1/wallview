use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use crate::bluetooth::Bluetooth;
use crate::command;
use crate::dark_room::DarkRoom;
use crate::engine::Engine;
use crate::kiosk::{self, Restart, Running};
use crate::kiosk_browser::KioskBrowser;
use crate::language::{Choice, Language};
use crate::backlight_sign::{forget_level, remember_level, restore_level, Sign, LEVEL_FILE};
use crate::brightness::{Backlight, Brightness, Curve};
use crate::presence::Presence;
use crate::radio::Radio;
use crate::screensaver::{Screensaver, Sleep};
use crate::sound::Sound;
use crate::storage::write_durably;
use crate::tokens::{self, ApiLink, Tokens};
use crate::update::Update;
use crate::media::Media;
use crate::voice::Voice;
use crate::webkit;

const BACKLIGHT: &str = "/sys/class/backlight/backlight";
const URL_FILE: &str = "/data/wallview/url";
const PAIRING_SECRET_LENGTH: std::ops::RangeInclusive<usize> = 16..=128;
const DEFAULT_URL: &str = "http://homeassistant.local:8123";
const BL_POWER_ON: &str = "0";
const BL_POWER_OFF: &str = "4";
const SHUTDOWN_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);
const LONGEST_LIGHT_INTEGRATION_S: f64 = 0.01184;

#[derive(Debug, Default, PartialEq)]
pub struct WifiLink {
    pub associated: bool,
    pub ssid: Option<String>,
    pub signal_dbm: Option<f64>,
}

impl WifiLink {
    fn parse(text: &str) -> Self {
        let field = |name: &str| {
            text.lines().find_map(|line| line.trim_start().strip_prefix(name).map(|value| value.trim().to_string()))
        };
        WifiLink {
            associated: text.lines().any(|line| line.starts_with("Connected to")),
            ssid: field("SSID:").map(|ssid| unescape_ssid(&ssid)).filter(|ssid| !ssid.is_empty()),
            signal_dbm: field("signal:").and_then(|value| value.split_whitespace().next()?.parse().ok()),
        }
    }
}

fn unescape_ssid(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = bytes.get(index..index + 4).filter(|chunk| chunk[0] == b'\\' && chunk[1] == b'x');
        match escaped.and_then(|chunk| u8::from_str_radix(std::str::from_utf8(&chunk[2..]).ok()?, 16).ok()) {
            Some(byte) => {
                decoded.push(byte);
                index += 4;
            }
            None => {
                decoded.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[derive(Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub mac: String,
    light_sensor: Option<PathBuf>,
    sign_in_requests: Arc<AtomicU64>,
    pub radio: Radio,
    pub bluetooth: Bluetooth,
    pub brightness_control: Brightness,
    backlight_sign: Sign,
    pub presence: Presence,
    pub dark_room: DarkRoom,
    pub screensaver: Screensaver,
    pub language: Language,
    pub voice: Voice,
    pub sound: Sound,
    pub media: Media,
    pub update: Update,
    pub engine: Engine,
    pub tokens: Tokens,
    pub kiosk_browser: KioskBrowser,
}

fn valid_pairing_secret(secret: &str) -> bool {
    PAIRING_SECRET_LENGTH.contains(&secret.len()) && secret.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn browser_restart(running: Running, fresh: bool) -> Option<Restart> {
    let supervisor = match running {
        Running::WebKit => return None,
        Running::Chromium(pid) => Some(pid),
        Running::Neither => None,
    };
    Some(Restart { fresh, supervisor })
}

fn runs_webkit(engine: Option<&str>, running: impl FnOnce() -> Running) -> bool {
    match engine {
        Some(name) => name != kiosk::CHROMIUM,
        None => running() == Running::WebKit,
    }
}

fn sign_in_restarts(invalidated: bool, running: Running) -> bool {
    invalidated || running != Running::WebKit
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|text| text.trim().to_string())
}

fn read_number(path: impl AsRef<Path>) -> Option<f64> {
    read(path)?.parse().ok()
}

fn light_step(scale: f64, integration_s: f64) -> Option<f64> {
    (integration_s > 0.0).then(|| scale * LONGEST_LIGHT_INTEGRATION_S / integration_s.min(LONGEST_LIGHT_INTEGRATION_S))
}

fn write_duty(duty: u32) -> bool {
    fs::write(Path::new(BACKLIGHT).join("brightness"), duty.to_string()).is_ok()
}

fn remember_sign_level(level: u32) {
    if let Err(error) = remember_level(Path::new(LEVEL_FILE), level) {
        crate::log_notice!("voice: cannot keep the backlight level in {LEVEL_FILE}: {error}");
    }
}

fn set_duty(duty: u32) {
    write_duty(duty);
}

fn write_backlight(on: bool) {
    let value = if on { BL_POWER_ON } else { BL_POWER_OFF };
    let _ = fs::write(Path::new(BACKLIGHT).join("bl_power"), value);
}

impl Device {
    pub fn detect() -> Self {
        if let Some(level) = restore_level(Path::new(LEVEL_FILE), set_duty) {
            crate::log_notice!("voice: the agent died during the backlight sign, the level {level} is written back");
        }
        let mac = read("/sys/class/net/wlan0/address").unwrap_or_default().to_uppercase();
        let compact = mac.replace(':', "").to_lowercase();
        let id = if compact.is_empty() { "unknown".to_string() } else { compact };
        let suffix = id[id.len().saturating_sub(4)..].to_uppercase();
        let light_sensor = fs::read_dir("/sys/bus/iio/devices")
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| read(path.join("name")).as_deref() == Some("stk3310"));
        let update = Update::load();
        Device {
            name: format!("WallView {suffix}"),
            id,
            mac,
            light_sensor,
            sign_in_requests: Arc::new(AtomicU64::new(0)),
            radio: Radio::load(update.clone()),
            bluetooth: Bluetooth::load(),
            brightness_control: Brightness::load(),
            backlight_sign: Sign::default(),
            presence: Presence::load(),
            dark_room: DarkRoom::default(),
            screensaver: Screensaver::load(read(Path::new(BACKLIGHT).join("bl_power")).as_deref() != Some(BL_POWER_OFF)),
            language: Language::load(),
            voice: Voice::load(),
            sound: Sound::load(),
            media: Media::new(),
            update,
            engine: Engine::default(),
            tokens: Tokens::default(),
            kiosk_browser: KioskBrowser::default(),
        }
    }

    pub fn node_name(&self) -> String {
        format!("wallview-{}", &self.id[self.id.len().saturating_sub(6)..])
    }

    pub fn free_memory_mb(&self) -> Option<f64> {
        let meminfo = read("/proc/meminfo")?;
        let line = meminfo.lines().find(|line| line.starts_with("MemAvailable:"))?;
        let kilobytes: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kilobytes / 1024.0)
    }

    pub fn uptime_s(&self) -> Option<f64> {
        read("/proc/uptime")?.split_whitespace().next()?.parse().ok()
    }

    pub fn wifi_signal_dbm(&self) -> Option<f64> {
        self.wifi_link().signal_dbm
    }

    pub fn wifi_link(&self) -> WifiLink {
        Command::new("iw")
            .args(["dev", "wlan0", "link"])
            .output()
            .map(|output| WifiLink::parse(&String::from_utf8_lossy(&output.stdout)))
            .unwrap_or_default()
    }

    pub fn ip_address(&self) -> String {
        let output = Command::new("ip").args(["-4", "-o", "addr", "show", "wlan0"]).output();
        output
            .ok()
            .and_then(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .skip_while(|word| *word != "inet")
                    .nth(1)
                    .map(|address| address.split('/').next().unwrap_or("").to_string())
            })
            .unwrap_or_default()
    }

    pub fn identify(&self) {
        self.screensaver.identify(self);
        for _ in 0..3 {
            write_backlight(false);
            std::thread::sleep(std::time::Duration::from_millis(400));
            write_backlight(true);
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        self.screensaver.enforce_backlight(self);
    }

    pub fn restart_kiosk(&self) {
        self.restart(kiosk::running(), false);
    }

    pub fn choose_language(&self, choice: Choice) {
        if self.language.select(choice) {
            self.restart_kiosk();
        }
    }

    pub fn home_assistant_language(&self, tag: &str) {
        if self.language.home_assistant(tag) {
            self.restart_kiosk();
        }
    }

    pub fn restart_kiosk_signed_out(&self) {
        self.restart(kiosk::running(), true);
    }

    fn restart(&self, running: Running, fresh: bool) {
        match browser_restart(running, fresh) {
            Some(restart) => self.engine.restart_browser(restart),
            None => {
                self.engine.forget_restart();
                webkit::restart();
            }
        }
    }

    pub fn kiosk_runs_webkit(&self) -> bool {
        runs_webkit(self.engine.name().as_deref(), kiosk::running)
    }

    pub fn invalidate_sign_in(&self) -> io::Result<()> {
        webkit::invalidate_sign_in()
    }

    pub fn sign_in_again(&self) {
        self.tokens.sign_in_again();
    }

    pub fn request_sign_in(&self) {
        let invalidated = self.invalidate_sign_in().is_ok();
        let running = kiosk::running();
        if sign_in_restarts(invalidated, running) {
            self.restart(running, true);
        }
        self.count_sign_in_request();
    }

    pub fn count_sign_in_request(&self) {
        self.sign_in_requests.fetch_add(1, Ordering::SeqCst);
    }

    pub fn sign_in_requests(&self) -> u64 {
        self.sign_in_requests.load(Ordering::SeqCst)
    }

    pub fn start_pairing(&self, secret: &str, link: ApiLink) {
        if valid_pairing_secret(secret) {
            self.tokens.pair(secret, link);
        }
    }

    pub fn start_pairing_in_launcher(&self, secret: &str) {
        if valid_pairing_secret(secret) {
            webkit::hand_over_pairing(secret);
        }
    }

    pub fn reboot(&self) {
        self.manual_restart("home-assistant", || {});
    }

    pub fn manual_restart(&self, source: &str, before: impl FnOnce()) {
        let Ok(reservation) = self.update.operations.reserve(crate::operation::Kind::Restart) else { return };
        before();
        command::run("wallview-log", &["shutdown", "--by", source, "Restart button"], SHUTDOWN_LIMIT);
        let restarted = Command::new("reboot").status().is_ok_and(|status| status.success());
        if restarted {
            reservation.restarting();
        } else {
            self.update.operations.refuse("The restart command failed.");
        }
    }

    pub fn max_brightness(&self) -> u32 {
        read_number(Path::new(BACKLIGHT).join("max_brightness")).unwrap_or(255.0) as u32
    }

    pub fn brightness(&self) -> u32 {
        self.backlight_sign.read_level(|| read_number(Path::new(BACKLIGHT).join("brightness")).unwrap_or(0.0) as u32)
    }

    pub fn backlight_on(&self) -> bool {
        read(Path::new(BACKLIGHT).join("bl_power")).as_deref() != Some(BL_POWER_OFF)
    }

    pub fn backlight(&self) -> Backlight {
        Backlight {
            on: self.backlight_on(),
            duty: self.brightness(),
            max_brightness: self.max_brightness(),
            curve: self.backlight_curve(),
        }
    }

    pub fn shown_brightness(&self) -> u32 {
        self.brightness_control.shown_duty(&self.backlight())
    }

    fn backlight_reads_on(&self) -> bool {
        read(Path::new(BACKLIGHT).join("bl_power")).as_deref() == Some(BL_POWER_ON)
    }

    pub fn display_awake(&self) -> bool {
        self.backlight_reads_on() && self.screensaver.sleep() == Sleep::None
    }

    pub fn display_lit(&self) -> bool {
        self.backlight_reads_on() && self.screensaver.sleep().lit()
    }

    pub fn turn_display_off(&self) {
        self.set_backlight(false);
        self.brightness_control.clear_adjustment();
    }

    pub fn backlight_curve(&self) -> Curve {
        Curve::from_scale(read(Path::new(BACKLIGHT).join("scale")).as_deref())
    }

    pub fn write_brightness(&self, value: u32) {
        let max_brightness = self.max_brightness().max(1);
        self.backlight_sign.write_level(value, max_brightness, Instant::now(), set_duty, remember_sign_level);
    }

    pub fn start_backlight_sign(&self) -> bool {
        let read = || read_number(Path::new(BACKLIGHT).join("brightness")).unwrap_or(0.0) as u32;
        let started = self.backlight_sign.start(self.max_brightness().max(1), Instant::now(), read, remember_sign_level, write_duty);
        if !started && !self.backlight_sign.active() {
            forget_level(Path::new(LEVEL_FILE));
        }
        if started {
            self.brightness_control.kick();
        }
        started
    }

    pub fn stop_backlight_sign(&self) -> bool {
        let stopped = self.backlight_sign.stop(set_duty, || forget_level(Path::new(LEVEL_FILE)));
        if stopped {
            self.brightness_control.kick();
        }
        stopped
    }

    pub fn backlight_sign_active(&self) -> bool {
        self.backlight_sign.active()
    }

    pub fn backlight_sign_frame(&self, now: Instant) {
        self.backlight_sign.frame(self.max_brightness().max(1), now, set_duty);
    }

    pub fn set_backlight(&self, on: bool) {
        let before = self.backlight_on();
        write_backlight(on);
        if before != on {
            self.brightness_control.backlight_changed();
        }
    }

    pub fn illuminance(&self) -> Option<f64> {
        self.illuminance_reading().map(|(lux, _)| lux)
    }

    pub fn illuminance_reading(&self) -> Option<(f64, f64)> {
        let sensor = self.light_sensor.as_ref()?;
        let step = self.illuminance_step()?;
        Some((read_number(sensor.join("in_illuminance_raw"))? * step, step))
    }

    pub fn illuminance_step(&self) -> Option<f64> {
        let sensor = self.light_sensor.as_ref()?;
        light_step(read_number(sensor.join("in_illuminance_scale"))?, read_number(sensor.join("in_illuminance_integration_time"))?)
    }

    pub fn set_light_sensor(&self, attribute: &str, value: &str) -> bool {
        self.light_sensor.as_ref().is_some_and(|sensor| fs::write(sensor.join(attribute), value).is_ok())
    }

    pub fn proximity(&self) -> Option<f64> {
        read_number(self.light_sensor.as_ref()?.join("in_proximity_raw"))
    }

    pub fn cpu_temperature(&self) -> Option<f64> {
        Some(read_number("/sys/class/thermal/thermal_zone0/temp")? / 1000.0)
    }

    pub fn frequency_at_minimum(&self) -> bool {
        let minimum = read_number("/sys/devices/system/cpu/cpufreq/policy0/cpuinfo_min_freq").map(|value| value / 1000.0);
        matches!((self.cpu_frequency_limit(), minimum), (Some(limit), Some(minimum)) if limit <= minimum)
    }

    pub fn cpu_frequency(&self) -> Option<f64> {
        Some(read_number("/sys/devices/system/cpu/cpufreq/policy0/scaling_cur_freq")? / 1000.0)
    }

    pub fn cpu_frequency_limit(&self) -> Option<f64> {
        Some(read_number("/sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq")? / 1000.0)
    }

    pub fn url(&self) -> String {
        read(URL_FILE).filter(|url| !url.is_empty()).unwrap_or_else(|| DEFAULT_URL.to_string())
    }

    pub fn url_configured(&self) -> bool {
        read(URL_FILE).is_some_and(|url| !url.is_empty())
    }

    pub fn set_url(&self, url: &str) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        if tokens::held_origin().is_some_and(|held| tokens::origin(url).as_ref() != Some(&held)) {
            crate::log_notice!("Dashboard URL refused: it names another Home Assistant than the held sign-in");
            self.tokens.url_refused();
            return;
        }
        let moved = tokens::origin(url) != tokens::origin(&self.url());
        if write_durably(URL_FILE, format!("{url}\n").as_bytes()).is_ok() {
            self.restart_kiosk();
            if moved {
                self.count_sign_in_request();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_step_grows_as_the_integration_time_shrinks_below_the_longest_the_chip_has() {
        for (scale, integration_s, step) in [(0.1, 0.18944, 0.1), (0.1, 0.01184, 0.1), (0.1, 0.00148, 0.8), (0.1, 0.00074, 1.6), (6.4, 0.18944, 6.4)] {
            assert!((light_step(scale, integration_s).unwrap() - step).abs() < 1e-9, "{scale} {integration_s}");
        }
        assert_eq!(light_step(0.1, 0.0), None);
    }

    #[test]
    fn parses_the_link_of_iw() {
        let connected = "Connected to 00:00:5e:00:53:01 (on wlan0)\n\tSSID: Home Net\n\tfreq: 2437\n\tsignal: -58 dBm\n\ttx bitrate: 72.2 MBit/s\n";
        assert_eq!(WifiLink::parse(connected), WifiLink { associated: true, ssid: Some("Home Net".into()), signal_dbm: Some(-58.0) });
        assert_eq!(WifiLink::parse("Not connected.\n"), WifiLink::default());
    }

    #[test]
    fn decodes_the_escapes_of_iw_in_ssids() {
        assert_eq!(unescape_ssid("Dom\\xc3\\xa1c\\xc3\\xad s\\xc3\\xad\\xc5\\xa5"), "Domácí síť");
        assert_eq!(unescape_ssid("\\x20lead\\x5cslash"), " lead\\slash");
        assert_eq!(unescape_ssid("plain\\xzz"), "plain\\xzz");
    }

    #[test]
    fn a_restart_goes_to_webkit_or_to_the_engine_with_the_running_supervisor() {
        assert_eq!(browser_restart(Running::WebKit, false), None);
        assert_eq!(browser_restart(Running::WebKit, true), None);
        assert_eq!(browser_restart(Running::Chromium(812), false), Some(Restart { fresh: false, supervisor: Some(812) }));
        assert_eq!(browser_restart(Running::Chromium(812), true), Some(Restart { fresh: true, supervisor: Some(812) }));
        assert_eq!(browser_restart(Running::Neither, true), Some(Restart { fresh: true, supervisor: None }));
    }

    #[test]
    fn the_engine_that_said_hello_decides_webkit_before_the_processes() {
        let unused = || -> Running { panic!("the processes are not looked at") };
        assert!(!runs_webkit(Some("chromium"), unused));
        assert!(runs_webkit(Some("webkit"), unused));
        assert!(runs_webkit(None, || Running::WebKit));
        assert!(!runs_webkit(None, || Running::Chromium(812)));
        assert!(!runs_webkit(None, || Running::Neither));
    }

    #[test]
    fn a_sign_in_request_restarts_webkit_only_after_invalidating_its_sign_in() {
        assert!(sign_in_restarts(true, Running::WebKit));
        assert!(!sign_in_restarts(false, Running::WebKit));
        assert!(sign_in_restarts(false, Running::Chromium(812)));
        assert!(sign_in_restarts(false, Running::Neither));
    }
}
