mod bootloader;
mod ezsp;
mod flasher;
mod gbl;
mod images;
mod link;
mod router;
mod spinel;
#[cfg(test)]
mod simulator;
#[cfg(test)]
mod tests;

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use mdns_sd::{ServiceDaemon, ServiceInfo};
use crate::command;
use crate::storage;
use crate::update::Update;
use bootloader::{UploadEvent, UploadWatch};
use flasher::{Outcome, Payload, Running, Step};
use images::{Firmware, Image};
use link::Serial;

const MODE_FILE: &str = "/data/wallview/radio-mode";
const FLOW_CONTROL_FILE: &str = "/data/wallview/radio-flow-control";
const FLASH_FILE: &str = "/data/wallview/radio-flash";
const OTBR_AGENT: &str = "/usr/sbin/otbr-agent";
const BOOT_TOOL: &str = "wallview-boot";
const NO_REBOOT_FILE: &str = "/run/wallview/no-reboot";
const REBOOT_HOLD_SECONDS: &str = "600";
const TOOL_LIMIT: Duration = Duration::from_secs(10);
const HOLD_REREAD: Duration = Duration::from_millis(100);
const HOLD_RENEWAL: Duration = Duration::from_secs(120);
const HOLD_LIMIT: Duration = Duration::from_secs(900);
const ROUTER_PROVEN: bool = false;
const THREAD_READY: bool = false;
const MARKER_PROBES: usize = 3;
const MARKER_PROBE_GAP: Duration = Duration::from_secs(10);
const REPROBES: usize = 3;
const REPROBE_GAP: Duration = Duration::from_secs(3);
pub const BRIDGE_PORT: u16 = 6638;
const SERVICE_TYPE: &str = "_zigbee-coordinator._tcp.local.";
const IDLE: Duration = Duration::from_millis(500);
const PENDING_TIMEOUT: Duration = Duration::from_secs(600);
const BUFFER: usize = 1024;
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(60);
const KEEPALIVE_IDLE_S: i32 = 10;
const KEEPALIVE_INTERVAL_S: i32 = 5;
const KEEPALIVE_COUNT: i32 = 3;
const USER_TIMEOUT_MS: i32 = 25_000;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const DO_NOT_POWER_OFF: &str = "Do not restart or power off the panel.";
const CHECKING: &str = "Checking the radio";
const RUN_KEY: u8 = b'2';
const HOST_CONNECTED: &str =
    "A Zigbee host is connected to the radio. Back up ZHA and disable it (or stop Zigbee2MQTT) before the radio firmware changes.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Off,
    ZigbeeCoordinator,
    ZigbeeRouter,
    Thread,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Off, Mode::ZigbeeCoordinator, Mode::ZigbeeRouter, Mode::Thread];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::ZigbeeCoordinator => "Zigbee coordinator",
            Mode::ZigbeeRouter => "Zigbee router",
            Mode::Thread => "Thread",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::ZigbeeCoordinator => "zigbee-coordinator",
            Mode::ZigbeeRouter => "zigbee-router",
            Mode::Thread => "thread",
        }
    }

    fn needs(self) -> Option<Firmware> {
        match self {
            Mode::Off => None,
            Mode::ZigbeeCoordinator => Some(Firmware::ZigbeeNcp),
            Mode::ZigbeeRouter => Some(Firmware::ZigbeeRouter),
            Mode::Thread => Some(Firmware::OpenThreadRcp),
        }
    }

    pub fn from_label(label: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.label() == label)
    }

    fn from_id(id: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.id() == id)
    }
}

static FLASHING: AtomicBool = AtomicBool::new(false);

static RESTARTING: AtomicBool = AtomicBool::new(false);

pub fn flashing() -> bool {
    FLASHING.load(Ordering::SeqCst)
}

pub fn begin_restart() -> bool {
    RESTARTING.store(true, Ordering::SeqCst);
    if flashing() {
        RESTARTING.store(false, Ordering::SeqCst);
        return false;
    }
    true
}

pub fn restart_issued(succeeded: bool) {
    if !succeeded {
        RESTARTING.store(false, Ordering::SeqCst);
    }
}

fn uptime_seconds() -> Option<u64> {
    let text = fs::read_to_string("/proc/uptime").ok()?;
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    Some(seconds as u64)
}

fn reboots_held() -> bool {
    held_until(|| fs::read_to_string(NO_REBOOT_FILE).ok(), uptime_seconds(), HOLD_REREAD)
}

fn held_until(read: impl Fn() -> Option<String>, now: Option<u64>, reread: Duration) -> bool {
    let mut text = read();
    if text.as_deref().is_some_and(|text| text.trim().is_empty()) {
        thread::sleep(reread);
        text = read();
    }
    let Some(text) = text else {
        return false;
    };
    match (text.trim().parse::<u64>(), now) {
        (Ok(deadline), Some(now)) => deadline > now,
        (Err(_), _) => false,
        (Ok(_), None) => true,
    }
}

struct RebootHold {
    held: bool,
    deadline: Option<String>,
    taken: Instant,
    renewed: Instant,
}

impl RebootHold {
    fn take(update: &Update) -> Result<RebootHold, String> {
        FLASHING.store(true, Ordering::SeqCst);
        let mut hold = RebootHold { held: false, deadline: None, taken: Instant::now(), renewed: Instant::now() };
        if RESTARTING.load(Ordering::SeqCst) {
            return Err("The panel is restarting: apply the radio mode when it is back.".into());
        }
        if update.changing_os() {
            return Err("A WallView OS update is running: apply the radio mode when it has finished.".into());
        }
        if reboots_held() {
            return Err("Restarts are held for a slot write: apply the radio mode when it has finished.".into());
        }
        if !command::run(BOOT_TOOL, &["hold", REBOOT_HOLD_SECONDS], TOOL_LIMIT) {
            return Err("cannot hold the restarts of the health supervisor".into());
        }
        hold.held = true;
        hold.deadline = fs::read_to_string(NO_REBOOT_FILE).ok();
        Ok(hold)
    }

    fn renew(&mut self) {
        if !self.held || self.renewed.elapsed() < HOLD_RENEWAL {
            return;
        }
        self.renewed = Instant::now();
        if self.taken.elapsed() >= HOLD_LIMIT {
            crate::log_warning!("radio: the restart hold is not renewed after {} s", HOLD_LIMIT.as_secs());
            return;
        }
        let current = fs::read_to_string(NO_REBOOT_FILE).ok();
        if self.deadline.is_some() && current.is_some() && current != self.deadline {
            return;
        }
        if command::run(BOOT_TOOL, &["hold", REBOOT_HOLD_SECONDS], TOOL_LIMIT) {
            self.deadline = fs::read_to_string(NO_REBOOT_FILE).ok();
        } else {
            crate::log_warning!("radio: cannot renew the restart hold of the health supervisor");
        }
    }
}

impl Drop for RebootHold {
    fn drop(&mut self) {
        if self.held {
            let current = fs::read_to_string(NO_REBOOT_FILE).ok();
            let replaced = self.deadline.is_some() && current != self.deadline;
            if replaced && current.is_none() {
                crate::log_notice!("radio: the restart hold was removed by someone else");
            } else if replaced {
                crate::log_notice!("radio: the restart hold was changed by someone else and stays");
            } else if !command::run(BOOT_TOOL, &["release"], TOOL_LIMIT) {
                crate::log_warning!("radio: cannot release the restart hold of the health supervisor");
            }
        }
        FLASHING.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BridgeKind {
    Coordinator,
    Recovery,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Job {
    Switch(Mode),
    Update,
}

#[derive(Default)]
struct State {
    pending: Option<(Mode, Instant)>,
    job: Option<Job>,
    busy: bool,
    running: Option<Running>,
    step: String,
    progress: Option<u8>,
    last_error: String,
    marker: Option<Mode>,
    reprobe: bool,
    probe_after_upload: bool,
    probing: bool,
}

pub struct UpdateReport {
    pub current: String,
    pub latest: String,
    pub title: String,
    pub summary: String,
    pub in_progress: bool,
    pub progress: Option<f32>,
}

fn fits(mode: Mode, running: Option<&Running>) -> bool {
    match (mode.needs(), running) {
        (None, _) => true,
        (Some(Firmware::ZigbeeNcp), None | Some(Running::Silent)) => true,
        (Some(firmware), Some(running)) => running.firmware() == Some(firmware),
        (Some(_), None) => false,
    }
}

fn ready_for(state: &State, mode: Mode) -> bool {
    !(state.marker.is_some() && mode.needs().is_some()) && fits(mode, state.running.as_ref())
}

fn file_name(image: &Image) -> String {
    image.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

#[derive(Clone)]
pub struct Radio {
    mode: Arc<Mutex<Mode>>,
    store: Arc<Mutex<()>>,
    client: Arc<AtomicBool>,
    changes: Arc<AtomicU64>,
    state: Arc<Mutex<State>>,
    images: Arc<Vec<Image>>,
    update: Update,
}

impl Radio {
    pub fn load(update: Update) -> Self {
        let mode = fs::read_to_string(MODE_FILE)
            .ok()
            .and_then(|text| Mode::from_id(text.trim()))
            .unwrap_or(Mode::Off);
        let (images, problems) = images::load(&images::directory());
        for problem in problems {
            crate::log_warning!("radio image: {problem}");
        }
        Radio {
            mode: Arc::new(Mutex::new(mode)),
            store: Arc::new(Mutex::new(())),
            client: Arc::new(AtomicBool::new(false)),
            changes: Arc::new(AtomicU64::new(0)),
            state: Arc::new(Mutex::new(State::default())),
            images: Arc::new(images),
            update,
        }
    }

    pub fn mode(&self) -> Mode {
        *self.mode.lock().unwrap()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap();
        if state.pending.is_some_and(|(_, since)| since.elapsed() > PENDING_TIMEOUT) {
            state.pending = None;
            self.changes.fetch_add(1, Ordering::SeqCst);
        }
        state
    }

    fn changed(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
    }

    fn image(&self, firmware: Firmware) -> Option<&Image> {
        self.images.iter().find(|image| image.firmware == firmware)
    }

    pub fn offered(&self) -> Vec<Mode> {
        Mode::ALL
            .into_iter()
            .filter(|mode| match mode {
                Mode::Off | Mode::ZigbeeCoordinator => true,
                Mode::ZigbeeRouter => ROUTER_PROVEN && self.image(Firmware::ZigbeeRouter).is_some(),
                Mode::Thread => THREAD_READY && Path::new(OTBR_AGENT).exists() && self.image(Firmware::OpenThreadRcp).is_some(),
            })
            .collect()
    }

    pub fn shown_mode(&self) -> Mode {
        self.state().pending.map(|(mode, _)| mode).unwrap_or_else(|| self.mode())
    }

    fn store_mode(&self, mode: Mode) {
        let _store = self.store.lock().unwrap();
        if self.mode() == mode {
            return;
        }
        let stored = storage::write_durably(MODE_FILE, format!("{}\n", mode.id()).as_bytes());
        if let Err(error) = stored {
            crate::log_warning!("radio: cannot store mode, keeping {}: {error}", self.mode().label());
            self.changed();
            return;
        }
        *self.mode.lock().unwrap() = mode;
        self.changed();
    }

    pub fn select(&self, mode: Mode) {
        let mut state = self.state();
        if !self.offered().contains(&mode) || state.busy || state.job.is_some() {
            drop(state);
            self.changed();
            return;
        }
        if ready_for(&state, mode) {
            state.pending = None;
            drop(state);
            self.store_mode(mode);
        } else {
            state.pending = Some((mode, Instant::now()));
        }
        self.changed();
    }

    pub fn apply(&self) {
        let mut state = self.state();
        if state.busy || state.job.is_some() {
            return;
        }
        let target = state.pending.map(|(mode, _)| mode).or(state.marker).unwrap_or_else(|| self.mode());
        let in_bootloader = matches!(state.running, Some(Running::Bootloader(_)));
        if target.needs().is_none() || (ready_for(&state, target) && !in_bootloader) {
            state.pending = None;
            drop(state);
            self.store_mode(target);
        } else if self.client_connected() {
            state.last_error = HOST_CONNECTED.into();
        } else {
            state.job = Some(Job::Switch(target));
        }
        self.changed();
    }

    fn update_image(&self, state: &State) -> Option<&Image> {
        let running = state.running.as_ref()?;
        let firmware = running.firmware().filter(|firmware| *firmware != Firmware::ZigbeeRouter && self.mode().needs() == Some(*firmware))?;
        self.image(firmware).filter(|image| images::is_newer(&image.version, &running.version()))
    }

    pub fn install_update(&self) {
        let mut state = self.state();
        if state.busy || state.job.is_some() || self.update_image(&state).is_none() {
            return;
        }
        if self.client_connected() {
            state.last_error = HOST_CONNECTED.into();
        } else {
            state.job = Some(Job::Update);
        }
        self.changed();
    }

    pub fn update_report(&self) -> UpdateReport {
        let state = self.state();
        let current = state.running.as_ref().map(Running::version).unwrap_or_default();
        let update = self.update_image(&state);
        let title = state.running.as_ref().and_then(Running::firmware).map(Firmware::title).unwrap_or("Radio firmware");
        let summary = if update.is_some() {
            "First radio flash by WallView itself, not yet tested on a panel. The panel cannot go back to the old firmware; that needs a host flash by hand. Zigbee or Thread stops for about a minute. Back up ZHA first and stop any host connected to the radio."
        } else {
            ""
        };
        UpdateReport {
            latest: update.map(|image| image.version.clone()).unwrap_or_else(|| current.clone()),
            current,
            title: title.into(),
            summary: summary.into(),
            in_progress: (state.busy && !state.probing) || state.job.is_some(),
            progress: state.progress.map(f32::from),
        }
    }

    pub fn status(&self) -> String {
        let state = self.state();
        if state.busy || state.job.is_some() {
            let step = match state.progress {
                Some(percent) => format!("{} ({percent} %)", state.step),
                None if state.step.is_empty() => "Starting".into(),
                None => state.step.clone(),
            };
            return if flashing() { format!("{step}. {DO_NOT_POWER_OFF}") } else { step };
        }
        if flashing() {
            return format!("A host is uploading firmware to the radio's bootloader. {DO_NOT_POWER_OFF}");
        }
        if let Some((mode, _)) = state.pending {
            let firmware = mode.needs().map(Firmware::title).unwrap_or_default();
            return format!(
                "Press Apply radio mode to install {firmware} for {}. The radio is down for about a minute, and a Zigbee network on it is erased: back up ZHA first.",
                mode.label()
            );
        }
        if let Some(mode) = state.marker {
            let firmware = mode.needs().map(Firmware::title).unwrap_or("the radio firmware");
            return format!("A radio flash did not finish: press Apply radio mode to install {firmware} again.");
        }
        match &state.running {
            Some(Running::Bootloader(_)) => "The radio waits in its bootloader: choose a mode and press Apply radio mode.".into(),
            Some(Running::Silent) => "The radio does not answer.".into(),
            Some(_) if ready_for(&state, self.mode()) => "Ready".into(),
            Some(_) => "The radio firmware does not match the mode: press Apply radio mode.".into(),
            None => "Unknown".into(),
        }
    }

    pub fn progress(&self) -> Option<u8> {
        self.state().progress
    }

    pub fn last_error(&self) -> String {
        self.state().last_error.clone()
    }

    pub fn running(&self) -> String {
        self.state().running.as_ref().map(Running::describe).unwrap_or_else(|| "Unknown".into())
    }

    pub fn client_connected(&self) -> bool {
        self.client.load(Ordering::SeqCst)
    }

    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    fn set_client(&self, connected: bool) {
        if self.client.swap(connected, Ordering::SeqCst) != connected {
            self.changed();
        }
    }

    fn can_recover(&self, marker: Option<Mode>) -> bool {
        marker.and_then(Mode::needs).is_some_and(|firmware| self.image(firmware).is_some())
    }

    fn bridge_kind(&self, state: &State) -> Option<BridgeKind> {
        if state.busy || state.job.is_some() || state.reprobe {
            return None;
        }
        if matches!(state.running, Some(Running::Bootloader(_))) {
            let agent_flashes = self.can_recover(state.marker) && state.last_error.is_empty();
            return (!agent_flashes).then_some(BridgeKind::Recovery);
        }
        (self.mode() == Mode::ZigbeeCoordinator && state.marker.is_none()).then_some(BridgeKind::Coordinator)
    }

    fn wanted_bridge(&self) -> Option<BridgeKind> {
        let state = self.state();
        self.bridge_kind(&state)
    }

    fn keep_bridge(&self, kind: BridgeKind, host_connected: bool) -> bool {
        let mut state = self.state();
        if host_connected && state.job.take().is_some() {
            state.last_error = HOST_CONNECTED.into();
            self.changed();
        }
        self.bridge_kind(&state) == Some(kind)
    }

    fn request_probe(&self, after_upload: bool) {
        {
            let mut state = self.state();
            state.reprobe = true;
            state.probe_after_upload |= after_upload;
        }
        self.changed();
    }

    fn take_reprobe(&self) -> Option<bool> {
        let mut state = self.state();
        if !std::mem::take(&mut state.reprobe) {
            return None;
        }
        state.busy = true;
        state.probing = true;
        state.step = CHECKING.into();
        state.progress = None;
        Some(std::mem::take(&mut state.probe_after_upload))
    }

    fn reprobe(&self, after_upload: bool) {
        let (was_bootloader, marker) = {
            let state = self.state();
            (matches!(state.running, Some(Running::Bootloader(_))), state.marker)
        };
        let hint = marker.and_then(Mode::needs).or(self.mode().needs());
        let may_hold_xmodem = was_bootloader || after_upload;
        match Serial::open().and_then(|mut serial| probe_after_hand_flash(&mut serial, hint, may_hold_xmodem)) {
            Ok(running) => {
                self.set_running(Some(running.clone()));
                if let Some(mode) = marker.filter(|_| running.firmware().is_some()) {
                    self.clear_marker();
                    if mode.needs().is_some() && running.firmware() == mode.needs() {
                        self.store_mode(mode);
                    }
                }
            }
            Err(error) => crate::log_notice!("radio: probe: {error}"),
        }
        {
            let mut state = self.state();
            state.busy = false;
            state.probing = false;
            state.step.clear();
        }
        self.changed();
    }

    fn clear_marker(&self) {
        match storage::remove_durably(FLASH_FILE) {
            Ok(()) => {
                self.state().marker = None;
                self.changed();
            }
            Err(error) => crate::log_warning!("radio: cannot remove {FLASH_FILE}: {error}"),
        }
    }

    fn set_running(&self, running: Option<Running>) {
        if let Some(running) = &running {
            crate::log_info!("radio: running {}", running.describe());
        }
        self.state().running = running;
        self.changed();
    }

    fn report(&self, step: Step) {
        let mut state = self.state();
        let (text, progress) = match step {
            Step::Entering => ("Starting the radio bootloader".to_string(), None),
            Step::Uploading(name, percent) => (format!("Installing {name}"), Some(percent)),
            Step::Starting => ("Starting the new radio firmware".to_string(), None),
        };
        if state.step != text || state.progress != progress {
            state.step = text;
            state.progress = progress;
            drop(state);
            self.changed();
        }
    }

    fn start(&self) {
        let marker = fs::read_to_string(FLASH_FILE).ok();
        let marker = marker.as_deref().and_then(|text| {
            let mut words = text.split_whitespace();
            Some((words.next()?.to_string(), Mode::from_id(words.next()?)?))
        });
        self.state().marker = marker.as_ref().map(|(_, mode)| *mode);
        let mut serial = match Serial::open() {
            Ok(serial) => serial,
            Err(error) => {
                crate::log_notice!("radio: {}: {error}", link::serial_path());
                return;
            }
        };
        let hint = self.images.iter().map(|image| image.firmware).find(|firmware| marker.as_ref().is_some_and(|(id, _)| id == firmware.id()));
        let mut running = match flasher::probe(&mut serial, hint.or(self.mode().needs())) {
            Ok(running) => running,
            Err(error) => {
                crate::log_notice!("radio: probe: {error}");
                return;
            }
        };
        for _ in 0..MARKER_PROBES {
            if marker.is_none() || running != Running::Silent {
                break;
            }
            thread::sleep(MARKER_PROBE_GAP);
            match flasher::probe(&mut serial, hint) {
                Ok(again) => running = again,
                Err(error) => {
                    crate::log_notice!("radio: probe: {error}");
                    return;
                }
            }
        }
        self.set_running(Some(running.clone()));
        let Some((firmware_id, mode)) = marker else {
            return;
        };
        if let Running::Bootloader(_) = running {
            let image = self.images.iter().find(|image| image.firmware.id() == firmware_id).cloned();
            crate::log_notice!("radio: an interrupted flash left the radio in its bootloader, installing again");
            self.run_job(|radio| match image {
                Some(image) => radio.flash(&mut serial, mode, &image, &running),
                None => Err(format!("the image for the interrupted flash ({firmware_id}) is missing")),
            });
            return;
        }
        if running.firmware().is_none() {
            crate::log_notice!("radio: an interrupted flash left the radio silent, waiting for Apply radio mode");
            return;
        }
        self.clear_marker();
        if running.firmware().is_some_and(|firmware| firmware.id() == firmware_id) && fits(mode, Some(&running)) {
            self.store_mode(mode);
        }
    }

    fn run_job(&self, work: impl FnOnce(&Radio) -> Result<(), String>) {
        {
            let mut state = self.state();
            state.busy = true;
            state.step.clear();
            state.progress = None;
        }
        self.changed();
        let result = work(self);
        {
            let mut state = self.state();
            state.busy = false;
            state.step.clear();
            state.progress = None;
            state.pending = None;
            match result {
                Ok(()) => state.last_error.clear(),
                Err(error) => {
                    crate::log_warning!("radio: {error}");
                    state.last_error = error;
                }
            }
        }
        self.changed();
    }

    fn execute(&self, job: Job) {
        self.run_job(|radio| {
            let mut serial = Serial::open().map_err(|error| format!("cannot open the radio UART: {error}"))?;
            let hint = radio.state().running.as_ref().and_then(Running::firmware);
            let running = flasher::probe(&mut serial, hint).map_err(|error| format!("radio UART: {error}"))?;
            radio.set_running(Some(running.clone()));
            match job {
                Job::Switch(mode) => {
                    let firmware = mode.needs().ok_or("this mode needs no radio firmware")?;
                    if running.firmware() == Some(firmware) {
                        radio.clear_marker();
                        radio.store_mode(mode);
                        return Ok(());
                    }
                    let image = radio.image(firmware).cloned().ok_or_else(|| format!("This WallView OS carries no {} image.", firmware.title()))?;
                    radio.flash(&mut serial, mode, &image, &running)
                }
                Job::Update => {
                    let state = radio.state();
                    let image = radio.update_image(&state).cloned().ok_or("no newer radio firmware for the running firmware")?;
                    drop(state);
                    radio.flash(&mut serial, radio.mode(), &image, &running)
                }
            }
        });
    }

    fn payload(image: &Image) -> Result<Payload, String> {
        Ok(Payload { firmware: image.firmware, name: file_name(image), data: image.read()? })
    }

    fn flash(&self, serial: &mut Serial, mode: Mode, image: &Image, running: &Running) -> Result<(), String> {
        let mut hold = RebootHold::take(&self.update)?;
        let target = Radio::payload(image)?;
        let fallback = running
            .firmware()
            .and_then(|firmware| self.image(firmware))
            .or_else(|| self.image(Firmware::ZigbeeNcp))
            .and_then(|fallback| Radio::payload(fallback).ok());
        storage::write_durably(FLASH_FILE, format!("{} {}\n", image.firmware.id(), mode.id()).as_bytes())
            .map_err(|error| format!("cannot record the flash in {FLASH_FILE}: {error}"))?;
        self.state().marker = Some(mode);
        self.changed();
        crate::log_notice!("radio: installing {} ({}) over {}", target.name, image.sha256, running.describe());
        let outcome = flasher::install(serial, &target, fallback.as_ref(), running, &mut |step| {
            hold.renew();
            self.report(step);
        });
        let (now, result) = match outcome {
            Err(error) => {
                self.set_running(None);
                return Err(format!("the radio UART failed during the flash ({error}); the radio may wait in its bootloader"));
            }
            Ok(Outcome::Installed(now)) => {
                self.store_mode(mode);
                (now, Ok(()))
            }
            Ok(Outcome::FellBack { running: now, error }) => {
                let message = format!("installing {} failed ({error}); the radio runs {} again", target.name, now.describe());
                (now, Err(message))
            }
            Ok(Outcome::NotStarted { running: now, error }) | Ok(Outcome::Stuck { running: now, error }) => (now, Err(error)),
        };
        if now.firmware().is_some() {
            self.clear_marker();
        }
        if !fits(self.mode(), Some(&now)) {
            self.store_mode(Mode::Off);
        }
        crate::log_notice!("radio: now {}", now.describe());
        self.set_running(Some(now));
        result
    }

    fn take_job(&self) -> Option<Job> {
        let mut state = self.state();
        let job = state.job.take();
        state.busy |= job.is_some();
        job
    }
}

pub fn run(radio: Radio, node_name: String, friendly_name: String, serial_number: String) {
    radio.start();
    let mut retry = RETRY_FIRST;
    let mut last_error = String::new();
    loop {
        if let Some(after_upload) = radio.take_reprobe() {
            radio.reprobe(after_upload);
            continue;
        }
        if let Some(job) = radio.take_job() {
            radio.execute(job);
            continue;
        }
        let Some(kind) = radio.wanted_bridge() else {
            retry = RETRY_FIRST;
            last_error.clear();
            thread::sleep(IDLE);
            continue;
        };
        match bridge(&radio, kind, &node_name, &friendly_name, &serial_number) {
            Ok(()) => {
                retry = RETRY_FIRST;
                last_error.clear();
            }
            Err(error) => {
                let message = error.to_string();
                if message != last_error {
                    crate::log_notice!("radio: {message} (retrying)");
                    last_error = message;
                }
                let deadline = Instant::now() + retry;
                while Instant::now() < deadline && radio.wanted_bridge() == Some(kind) {
                    thread::sleep(IDLE);
                }
                retry = (retry * 2).min(RETRY_MAX);
            }
        }
    }
}

struct Advertisement {
    daemon: &'static ServiceDaemon,
    fullname: String,
}

impl Advertisement {
    fn start(node_name: &str, friendly_name: &str, serial_number: &str) -> Option<Self> {
        let daemon = crate::mdns::daemon()?;
        let properties = [("radio_type", "ezsp"), ("serial_number", serial_number), ("name", friendly_name)];
        let service =
            ServiceInfo::new(SERVICE_TYPE, friendly_name, &format!("{node_name}.local."), "", BRIDGE_PORT, &properties[..])
                .map_err(|error| crate::log_warning!("radio mdns: {error}"))
                .ok()?
                .enable_addr_auto();
        let fullname = service.get_fullname().to_string();
        daemon.register(service).map_err(|error| crate::log_warning!("radio mdns: {error}")).ok()?;
        Some(Advertisement { daemon, fullname })
    }
}

impl Drop for Advertisement {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
    }
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn hardware_flow_control() -> bool {
    fs::read_to_string(FLOW_CONTROL_FILE).map(|value| value.trim() == "hardware").unwrap_or(false)
}

fn open_serial(kind: BridgeKind) -> io::Result<File> {
    let path = link::serial_path();
    let hardware_flow = kind == BridgeKind::Coordinator && hardware_flow_control();
    crate::log_info!("radio: {path}, flow control {}", if hardware_flow { "hardware" } else { "none" });
    let file = link::open_raw(&path, hardware_flow)?;
    let fd = file.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        check(flags)?;
        check(libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK))?;
    }
    Ok(file)
}

fn flush_serial(serial: &File) {
    unsafe {
        libc::tcflush(serial.as_raw_fd(), libc::TCIOFLUSH);
    }
}

fn set_keepalive(stream: &TcpStream) -> io::Result<()> {
    let fd = stream.as_raw_fd();
    let set = |level, name, value: libc::c_int| unsafe {
        check(libc::setsockopt(
            fd,
            level,
            name,
            &value as *const libc::c_int as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        ))
    };
    set(libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1)?;
    set(libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, KEEPALIVE_IDLE_S)?;
    set(libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, KEEPALIVE_INTERVAL_S)?;
    set(libc::IPPROTO_TCP, libc::TCP_KEEPCNT, KEEPALIVE_COUNT)?;
    set(libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT, USER_TIMEOUT_MS)
}

fn bridge(radio: &Radio, kind: BridgeKind, node_name: &str, friendly_name: &str, serial_number: &str) -> io::Result<()> {
    let listener = TcpListener::bind(("0.0.0.0", BRIDGE_PORT))?;
    listener.set_nonblocking(true)?;
    let serial = open_serial(kind)?;
    let _advertisement = match kind {
        BridgeKind::Coordinator => {
            crate::log_info!("radio: Zigbee bridge on port {BRIDGE_PORT}");
            Advertisement::start(node_name, friendly_name, serial_number)
        }
        BridgeKind::Recovery => {
            crate::log_notice!("radio: the radio waits in its bootloader, recovery bridge on port {BRIDGE_PORT} for a flash by hand");
            None
        }
    };
    let mut session: Option<Session> = None;
    let mut refused_logged: Vec<std::net::IpAddr> = Vec::new();
    let close = |finished: Session| {
        let uploaded = finished.saw_upload();
        finished.stop(&serial);
        crate::log_info!("radio: Zigbee host disconnected");
        if kind == BridgeKind::Recovery || uploaded {
            radio.request_probe(uploaded);
        }
    };
    let reap = |session: &mut Option<Session>, refused_logged: &mut Vec<std::net::IpAddr>| {
        if session.as_ref().is_some_and(Session::finished) {
            close(session.take().unwrap());
            refused_logged.clear();
        }
    };

    loop {
        reap(&mut session, &mut refused_logged);
        if !radio.keep_bridge(kind, session.is_some()) {
            break;
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                reap(&mut session, &mut refused_logged);
                if session.is_some() {
                    if !refused_logged.contains(&peer.ip()) && refused_logged.len() < 16 {
                        crate::log_notice!("radio: refusing {}, another Zigbee host is connected", peer.ip());
                        refused_logged.push(peer.ip());
                    }
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }
                if !radio.keep_bridge(kind, false) {
                    let _ = stream.shutdown(Shutdown::Both);
                    break;
                }
                match Session::start(stream, &serial, radio.clone(), kind == BridgeKind::Recovery) {
                    Ok(started) => {
                        crate::log_info!("radio: Zigbee host {peer} connected");
                        session = Some(started);
                    }
                    Err(error) => crate::log_notice!("radio: {peer}: {error}"),
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(IDLE),
            Err(error) => {
                crate::log_notice!("radio: accept: {error}");
                thread::sleep(IDLE);
            }
        }
    }
    if let Some(session) = session {
        close(session);
    }
    Ok(())
}

fn probe_after_hand_flash(serial: &mut dyn link::Link, hint: Option<Firmware>, may_hold_xmodem: bool) -> io::Result<Running> {
    let mut running = flasher::probe(serial, hint)?;
    for _ in 0..REPROBES {
        if !may_hold_xmodem || running != Running::Silent {
            break;
        }
        bootloader::cancel(serial)?;
        thread::sleep(REPROBE_GAP);
        running = flasher::probe(serial, hint)?;
    }
    Ok(running)
}

#[derive(Default)]
struct Gate {
    uploading: AtomicBool,
    complete: AtomicBool,
    uploaded: AtomicBool,
}

impl Gate {
    fn drops_run(&self, recovery: bool) -> bool {
        let guarded = recovery || self.uploaded.load(Ordering::SeqCst);
        guarded && !self.uploading.load(Ordering::SeqCst) && !self.complete.load(Ordering::SeqCst)
    }
}

fn guard_upload(radio: &Radio, events: &[UploadEvent], hold: &mut Option<RebootHold>, gate: &Gate) -> bool {
    for event in events {
        match event {
            UploadEvent::Began => match RebootHold::take(&radio.update) {
                Ok(taken) => {
                    crate::log_notice!("radio: a host uploads firmware to the radio's bootloader");
                    *hold = Some(taken);
                    gate.complete.store(false, Ordering::SeqCst);
                    gate.uploading.store(true, Ordering::SeqCst);
                    gate.uploaded.store(true, Ordering::SeqCst);
                }
                Err(error) => {
                    crate::log_notice!("radio: closing the bridge: {error}");
                    radio.changed();
                    return false;
                }
            },
            UploadEvent::Completed => gate.complete.store(true, Ordering::SeqCst),
            UploadEvent::Aborted => gate.uploading.store(false, Ordering::SeqCst),
            UploadEvent::Ended => {
                crate::log_info!("radio: the bootloader upload by hand ended");
                gate.uploading.store(false, Ordering::SeqCst);
                *hold = None;
            }
        }
        radio.changed();
    }
    true
}

fn without_run_key(data: &[u8]) -> Vec<u8> {
    data.iter().copied().filter(|&byte| byte != RUN_KEY).collect()
}

struct Session {
    stream: TcpStream,
    stop: Arc<AtomicBool>,
    workers: Vec<thread::JoinHandle<()>>,
    radio: Radio,
    gate: Arc<Gate>,
}

impl Session {
    fn start(stream: TcpStream, serial: &File, radio: Radio, recovery: bool) -> io::Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_millis(200)))?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        set_keepalive(&stream)?;
        let mut from_serial = serial.try_clone()?;
        let mut to_serial = serial.try_clone()?;
        let mut to_client = stream.try_clone()?;
        let mut from_client = stream.try_clone()?;
        flush_serial(serial);
        let stop = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Gate::default());

        let uplink_stop = stop.clone();
        let uplink_radio = radio.clone();
        let uplink_gate = gate.clone();
        let uplink = thread::spawn(move || {
            let mut buffer = [0u8; BUFFER];
            let mut watch = UploadWatch::default();
            let mut hold: Option<RebootHold> = None;
            while !uplink_stop.load(Ordering::SeqCst) {
                if let Some(hold) = hold.as_mut() {
                    hold.renew();
                }
                match from_serial.read(&mut buffer) {
                    Ok(0) => {}
                    Ok(count) => {
                        let events = watch.feed(&buffer[..count]);
                        if !guard_upload(&uplink_radio, &events, &mut hold, &uplink_gate) {
                            break;
                        }
                        if to_client.write_all(&buffer[..count]).is_err() {
                            break;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => {
                        crate::log_notice!("radio: serial read: {error}");
                        break;
                    }
                }
            }
            uplink_stop.store(true, Ordering::SeqCst);
            if hold.take().is_some() {
                uplink_radio.changed();
            }
        });

        let downlink_stop = stop.clone();
        let downlink_gate = gate.clone();
        let downlink = thread::spawn(move || {
            let mut buffer = [0u8; BUFFER];
            let mut dropped_logged = false;
            while !downlink_stop.load(Ordering::SeqCst) {
                match from_client.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        let mut data = buffer[..count].to_vec();
                        if data.contains(&RUN_KEY) && downlink_gate.drops_run(recovery) {
                            data = without_run_key(&data);
                            if !dropped_logged {
                                crate::log_notice!("radio: dropped run (2) from the host: no upload in this connection has completed");
                                dropped_logged = true;
                            }
                        }
                        if let Err(error) = to_serial.write_all(&data) {
                            crate::log_notice!("radio: serial write: {error}");
                            break;
                        }
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => break,
                }
            }
            downlink_stop.store(true, Ordering::SeqCst);
        });

        radio.set_client(true);
        Ok(Session { stream, stop, workers: vec![uplink, downlink], radio, gate })
    }

    fn finished(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn saw_upload(&self) -> bool {
        self.gate.uploaded.load(Ordering::SeqCst)
    }

    fn stop(self, serial: &File) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.stream.shutdown(Shutdown::Both);
        unsafe {
            libc::tcflush(serial.as_raw_fd(), libc::TCOFLUSH);
        }
        for worker in self.workers {
            let _ = worker.join();
        }
        self.radio.set_client(false);
    }
}
