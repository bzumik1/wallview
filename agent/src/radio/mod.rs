mod bootloader;
mod border_router;
mod check;
mod ezsp;
mod flasher;
mod gbl;
mod images;
mod link;
mod rest_proxy;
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
use border_router::BorderRouter;
use flasher::{Outcome, Payload, Running, Step};
use images::{Firmware, Image};
use link::Serial;
use rest_proxy::RestProxy;

pub use check::command as check_command;
pub use rest_proxy::{forget_client as forget_rest_client, open_client as open_rest_client, ClientSession as RestClientSession};

const MODE_FILE: &str = "/data/wallview/radio-mode";
const FLOW_CONTROL_FILE: &str = "/data/wallview/radio-flow-control";
const FLASH_FILE: &str = "/data/wallview/radio-flash";
const BOOT_TOOL: &str = "wallview-boot";
const NO_REBOOT_FILE: &str = "/run/wallview/no-reboot";
const REBOOT_HOLD_SECONDS: &str = "600";
const TOOL_LIMIT: Duration = Duration::from_secs(10);
const HOLD_REREAD: Duration = Duration::from_millis(100);
const HOLD_RENEWAL: Duration = Duration::from_secs(120);
const HOLD_LIMIT: Duration = Duration::from_secs(900);
const ROUTER_PROVEN: bool = false;
const THREAD_PROVEN: bool = false;
const THREAD_PREVIEW_FILE: &str = "/data/wallview/radio-thread-preview";
const ROUTER_PREVIEW_FILE: &str = "/data/wallview/radio-router-preview";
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
const CTS_LOST: Duration = Duration::from_secs(1);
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

fn flashing() -> bool {
    FLASHING.load(Ordering::SeqCst)
}

fn parse_marker(text: &str) -> Option<(Firmware, Mode)> {
    let mut words = text.split_whitespace();
    let id = words.next()?;
    let firmware = Firmware::from_metadata(id).filter(|firmware| firmware.id() == id)?;
    let mode = Mode::from_id(words.next()?)?;
    (words.next().is_none() && mode.needs().is_none_or(|needed| needed == firmware)).then_some((firmware, mode))
}

fn read_marker() -> io::Result<Option<(Firmware, Mode)>> {
    match fs::symlink_metadata(FLASH_FILE) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
        Ok(metadata) if !metadata.is_file() => Err(io::Error::from(io::ErrorKind::InvalidData)),
        Ok(_) => parse_marker(&fs::read_to_string(FLASH_FILE)?).map(Some).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData)),
    }
}

pub(crate) fn flash_pending() -> io::Result<bool> {
    read_marker().map(|marker| marker.is_some())
}

fn uptime_seconds() -> Option<u64> {
    let text = fs::read_to_string("/proc/uptime").ok()?;
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    Some(seconds as u64)
}

pub(crate) fn reboots_held() -> bool {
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
    _upload: Option<crate::operation::Reservation>,
    held: bool,
    deadline: Option<String>,
    taken: Instant,
    renewed: Instant,
}

impl RebootHold {
    fn take(upload: Option<crate::operation::Reservation>) -> Result<RebootHold, String> {
        FLASHING.store(true, Ordering::SeqCst);
        let mut hold = RebootHold { _upload: upload, held: false, deadline: None, taken: Instant::now(), renewed: Instant::now() };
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
enum Service {
    Bridge(BridgeKind),
    BorderRouter,
    Router,
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
enum BorderRouterState {
    #[default]
    Stopped,
    WaitingForWifi,
    Running,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Job {
    Repair(Mode),
    Switch(Mode),
    Resume(Firmware, Mode),
    Update,
}

#[derive(Default)]
struct State {
    pending: Option<(Mode, Instant)>,
    job: Option<Job>,
    reservation: Option<crate::operation::Reservation>,
    busy: bool,
    running: Option<Running>,
    step: String,
    progress: Option<u8>,
    last_error: String,
    marker: Option<Mode>,
    marker_firmware: Option<Firmware>,
    guard_line: String,
    reprobe: bool,
    probe_after_upload: bool,
    probing: bool,
    border_router: BorderRouterState,
    router: router::Network,
    router_up: bool,
    router_request: Option<router::Request>,
    leave_failure: String,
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

fn router_status(state: &State) -> String {
    if !state.leave_failure.is_empty() {
        state.leave_failure.clone()
    } else if !state.router_up || !state.router.known() {
        "Reading the Zigbee network state".into()
    } else if state.router.joined() {
        "Ready".into()
    } else {
        "Not joined: open Permit join in ZHA, then press Join Zigbee network".into()
    }
}

fn thread_open() -> bool {
    THREAD_PROVEN || Path::new(THREAD_PREVIEW_FILE).exists()
}

fn router_open() -> bool {
    ROUTER_PROVEN || Path::new(ROUTER_PREVIEW_FILE).exists()
}

fn stored_mode(text: Option<&str>, thread_open: bool, router_open: bool) -> Mode {
    text.and_then(|text| Mode::from_id(text.trim()))
        .filter(|mode| (*mode != Mode::Thread || thread_open) && (*mode != Mode::ZigbeeRouter || router_open))
        .unwrap_or(Mode::Off)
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
    thread_open: bool,
    router_open: bool,
}

impl Radio {
    pub fn load(update: Update) -> Self {
        let thread_open = thread_open();
        let router_open = router_open();
        let mode = stored_mode(fs::read_to_string(MODE_FILE).ok().as_deref(), thread_open, router_open);
        let (images, problems) = images::load(&images::directory());
        for problem in problems {
            crate::log_warning!("radio image: {problem}");
        }
        for pin in images::test_pins() {
            crate::log_warning!("radio image: test pin {pin}");
        }
        Radio {
            mode: Arc::new(Mutex::new(mode)),
            store: Arc::new(Mutex::new(())),
            client: Arc::new(AtomicBool::new(false)),
            changes: Arc::new(AtomicU64::new(0)),
            state: Arc::new(Mutex::new(State::default())),
            images: Arc::new(images),
            update,
            thread_open,
            router_open,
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
                Mode::ZigbeeRouter => self.router_open && self.image(Firmware::ZigbeeRouter).is_some(),
                Mode::Thread => {
                    self.thread_open && Path::new(&border_router::program()).exists() && self.image(Firmware::OpenThreadRcp).is_some()
                }
            })
            .collect()
    }

    pub fn shown_mode(&self) -> Mode {
        self.state().pending.map(|(mode, _)| mode).unwrap_or_else(|| self.mode())
    }

    fn store_mode(&self, mode: Mode) {
        let closed = (mode == Mode::Thread && !self.thread_open) || (mode == Mode::ZigbeeRouter && !self.router_open);
        let mode = if closed { Mode::Off } else { mode };
        let _store = self.store.lock().unwrap();
        if self.mode() == mode {
            return;
        }
        let stored = storage::write_setting(MODE_FILE, format!("{}\n", mode.id()).as_bytes());
        if let Err(error) = stored {
            crate::log_warning!("radio: cannot store mode, keeping {}: {error}", self.mode().label());
            self.changed();
            return;
        }
        *self.mode.lock().unwrap() = mode;
        self.state().leave_failure.clear();
        self.changed();
    }

    fn settle(&self, mut state: MutexGuard<'_, State>, mode: Mode) {
        let leaves = self.mode() == Mode::ZigbeeRouter
            && mode == Mode::Off
            && state.running.as_ref().and_then(Running::firmware) == Some(Firmware::ZigbeeRouter);
        if !leaves {
            state.pending = None;
            drop(state);
            self.store_mode(mode);
            return;
        }
        match self.router_refusal(&state) {
            Some(refusal) => {
                state.leave_failure = refusal.clone();
                state.last_error = refusal;
            }
            None => {
                state.pending = None;
                state.leave_failure.clear();
                state.last_error.clear();
                state.router_request = Some(router::Request::Leave(Some(mode)));
            }
        }
    }

    pub fn select(&self, mode: Mode) {
        let mut state = self.state();
        if !self.offered().contains(&mode) || state.busy || state.job.is_some() {
            drop(state);
            self.changed();
            return;
        }
        if !self.update.operations.radio_repair() && ready_for(&state, mode) {
            self.settle(state, mode);
        } else {
            state.pending = Some((mode, Instant::now()));
        }
        self.changed();
    }

    fn admit(&self, state: &mut State, job: Job) {
        match self.update.operations.reserve(crate::operation::Kind::Radio) {
            Ok(reservation) => {
                state.reservation = Some(reservation);
                state.job = Some(job);
            }
            Err(reason) => state.last_error = reason.into(),
        }
    }

    pub fn apply(&self) {
        let mut state = self.state();
        if state.busy || state.job.is_some() || state.reprobe {
            self.update.operations.refuse("The radio is busy. Check Radio status.");
            return;
        }
        let target = state.pending.map(|(mode, _)| mode).or(state.marker).unwrap_or_else(|| self.mode());
        if self.update.operations.radio_repair() {
            if self.client_connected() {
                state.last_error = HOST_CONNECTED.into();
            } else {
                self.admit(&mut state, Job::Repair(target));
            }
            drop(state);
            self.changed();
            return;
        }
        let resume = state
            .marker_firmware
            .filter(|firmware| {
            state.pending.is_none()
                && target.needs().is_none()
                && state.marker.is_some()
                && (*firmware != Firmware::OpenThreadRcp || self.thread_open)
                && (*firmware != Firmware::ZigbeeRouter || self.router_open)
        });
        if let Some(firmware) = resume {
            if self.client_connected() {
                state.last_error = HOST_CONNECTED.into();
            } else {
                self.admit(&mut state, Job::Resume(firmware, target));
            }
            drop(state);
            self.changed();
            return;
        }
        if (target == Mode::Thread && !self.thread_open) || (target == Mode::ZigbeeRouter && !self.router_open) {
            drop(state);
            self.changed();
            return;
        }
        let in_bootloader = matches!(state.running, Some(Running::Bootloader(_)));
        if target.needs().is_none() || (ready_for(&state, target) && !in_bootloader) {
            self.settle(state, target);
        } else if self.client_connected() {
            state.last_error = HOST_CONNECTED.into();
        } else {
            self.admit(&mut state, Job::Switch(target));
        }
        self.changed();
    }

    fn update_image(&self, state: &State) -> Option<&Image> {
        if self.update.operations.radio_repair() {
            return None;
        }
        let running = state.running.as_ref()?;
        let firmware = running.firmware().filter(|firmware| *firmware != Firmware::ZigbeeRouter && self.mode().needs() == Some(*firmware))?;
        self.image(firmware).filter(|image| images::is_newer(&image.version, &running.version()))
    }

    pub fn install_update(&self) {
        let mut state = self.state();
        if state.busy || state.job.is_some() || state.reprobe {
            self.update.operations.refuse("The radio is busy. Check Radio status.");
            return;
        }
        if self.update_image(&state).is_none() {
            return;
        }
        if self.client_connected() {
            state.last_error = HOST_CONNECTED.into();
        } else {
            self.admit(&mut state, Job::Update);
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
        if self.update.operations.radio_repair() {
            return "The radio flash record is invalid or unreadable. Select the running mode and press Apply radio mode to verify it. Check Radio last error if this fails.".into();
        }
        if let Some((mode, _)) = state.pending {
            let firmware = mode.needs().map(Firmware::title).unwrap_or_default();
            return format!(
                "Press Apply radio mode to install {firmware} for {}. The radio is down for about a minute, and a Zigbee network on it is erased: back up ZHA first.",
                mode.label()
            );
        }
        if (state.marker == Some(Mode::Thread) && !self.thread_open) || (state.marker == Some(Mode::ZigbeeRouter) && !self.router_open) {
            return "A radio flash did not finish: choose Zigbee coordinator and press Apply radio mode.".into();
        }
        if let Some(mode) = state.marker {
            let firmware = mode.needs().or(state.marker_firmware).map(Firmware::title).unwrap_or("the radio firmware");
            return format!("A radio flash did not finish: press Apply radio mode to install {firmware} again.");
        }
        match &state.running {
            Some(Running::Bootloader(_)) if !state.guard_line.is_empty() => {
                format!("The radio waits in its bootloader (the last firmware reported: {}): choose a mode and press Apply radio mode.", state.guard_line)
            }
            Some(Running::Bootloader(_)) => "The radio waits in its bootloader: choose a mode and press Apply radio mode.".into(),
            Some(Running::Silent) => "The radio does not answer.".into(),
            Some(_) if ready_for(&state, self.mode()) && self.mode() == Mode::Thread => match &state.border_router {
                BorderRouterState::Running => "Ready".into(),
                BorderRouterState::Stopped => "Starting the Thread border router".into(),
                BorderRouterState::WaitingForWifi => "The Thread border router waits for Wi-Fi".into(),
                BorderRouterState::Failed(error) if error == border_router::STRANGER => error.clone(),
                BorderRouterState::Failed(error) => format!("The Thread border router stopped ({error}); starting it again"),
            },
            Some(_) if ready_for(&state, self.mode()) && self.mode() == Mode::ZigbeeRouter => router_status(&state),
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
        let running = self.state().running.as_ref().map(Running::describe).unwrap_or_else(|| "Unknown".into());
        if images::carries_test_pins() {
            format!("{running} (test pins)")
        } else {
            running
        }
    }

    pub fn client_connected(&self) -> bool {
        self.client.load(Ordering::SeqCst)
    }

    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst).wrapping_add(self.update.operations.changes())
    }

    fn set_client(&self, connected: bool) {
        if self.client.swap(connected, Ordering::SeqCst) != connected {
            self.changed();
        }
    }

    fn can_recover(&self, marker: Option<Firmware>) -> bool {
        marker.is_some_and(|firmware| self.image(firmware).is_some())
    }

    fn bridge_kind(&self, state: &State) -> Option<BridgeKind> {
        if state.busy || state.job.is_some() || state.reprobe {
            return None;
        }
        if matches!(state.running, Some(Running::Bootloader(_))) {
            let agent_flashes = !self.update.operations.radio_repair() && self.can_recover(state.marker_firmware) && state.last_error.is_empty();
            return (!agent_flashes).then_some(BridgeKind::Recovery);
        }
        (self.mode() == Mode::ZigbeeCoordinator && state.marker.is_none() && !self.update.operations.radio_repair()).then_some(BridgeKind::Coordinator)
    }

    fn runs_border_router(&self, state: &State) -> bool {
        let rcp = state.running.as_ref().and_then(Running::firmware) == Some(Firmware::OpenThreadRcp);
        !(state.busy || state.job.is_some() || state.reprobe) && self.mode() == Mode::Thread && state.marker.is_none() && rcp
    }

    fn runs_router(&self, state: &State) -> bool {
        let router = state.running.as_ref().and_then(Running::firmware) == Some(Firmware::ZigbeeRouter);
        !(state.busy || state.job.is_some() || state.reprobe) && self.mode() == Mode::ZigbeeRouter && state.marker.is_none() && router
    }

    fn service(&self, state: &State) -> Option<Service> {
        if self.update.operations.radio_repair() {
            return self.bridge_kind(state).map(Service::Bridge);
        }
        match self.bridge_kind(state) {
            Some(kind) => Some(Service::Bridge(kind)),
            None if self.runs_border_router(state) => Some(Service::BorderRouter),
            None => self.runs_router(state).then_some(Service::Router),
        }
    }

    fn wanted_service(&self) -> Option<Service> {
        let state = self.state();
        self.service(&state)
    }

    fn keep_border_router(&self) -> bool {
        let state = self.state();
        self.service(&state) == Some(Service::BorderRouter)
    }

    fn check_uart(&self) -> Result<(), String> {
        let result = border_router::guard(&link::serial_path());
        let mut state = self.state();
        match &result {
            Ok(()) if state.last_error == border_router::STRANGER => state.last_error.clear(),
            Err(message) if state.last_error != *message => {
                crate::log_warning!("radio: {message}");
                state.last_error = message.clone();
            }
            _ => return result,
        }
        drop(state);
        self.changed();
        result
    }

    fn keep_router(&self) -> bool {
        let state = self.state();
        self.service(&state) == Some(Service::Router)
    }

    fn set_router_up(&self, up: bool) {
        let mut state = self.state();
        state.router_up = up;
        if !up {
            state.router = router::Network::default();
            if state.router_request.take().is_some() {
                state.leave_failure.clear();
                state.last_error = "The Zigbee router service stopped before it could run the request.".into();
            }
        }
        drop(state);
        self.changed();
    }

    fn set_router_network(&self, network: &router::Network) {
        let mut state = self.state();
        if state.router != *network {
            state.router = network.clone();
            drop(state);
            self.changed();
        }
    }

    fn take_router_request(&self) -> Option<router::Request> {
        self.state().router_request.take()
    }

    fn leave_requested(&self) -> bool {
        matches!(self.state().router_request, Some(router::Request::Leave(_)))
    }

    fn router_refusal(&self, state: &State) -> Option<String> {
        if self.mode() != Mode::ZigbeeRouter {
            return Some("Join and Leave work only in Zigbee router mode.".into());
        }
        if state.busy || state.job.is_some() {
            return Some("A radio flash is running: try again when it has finished.".into());
        }
        if !state.router_up {
            return Some("The Zigbee router service is not running: try again in a moment.".into());
        }
        if state.router_request.is_some() || state.router.busy() {
            return Some("A Zigbee network request is already running.".into());
        }
        None
    }

    fn request_router(&self, request: router::Request) {
        let mut state = self.state();
        let refusal = self.router_refusal(&state).or_else(|| {
            (request == router::Request::Join && state.router.joined()).then(|| "The router is already on a Zigbee network: leave it first.".to_string())
        });
        match refusal {
            Some(refusal) => state.last_error = refusal,
            None => {
                state.last_error.clear();
                state.leave_failure.clear();
                state.router_request = Some(request);
            }
        }
        drop(state);
        self.changed();
    }

    pub fn join_network(&self) {
        self.request_router(router::Request::Join);
    }

    pub fn leave_network(&self) {
        self.request_router(router::Request::Leave(None));
    }

    pub fn zigbee_network(&self) -> String {
        if self.mode() == Mode::ZigbeeRouter {
            self.state().router.text()
        } else {
            String::new()
        }
    }

    fn finish_leave(&self, result: &Result<(), String>, then: Option<Mode>) {
        match result {
            Ok(()) => {
                crate::log_notice!("radio: the router left its Zigbee network");
                {
                    let mut state = self.state();
                    state.leave_failure.clear();
                    state.last_error.clear();
                }
                match then {
                    Some(mode) => self.store_mode(mode),
                    None => self.changed(),
                }
            }
            Err(reason) => {
                let outcome = if then.is_some() { ", so the radio mode was not changed" } else { "" };
                let message = format!("The Zigbee router did not leave its network ({reason}){outcome}.");
                crate::log_warning!("radio: {message}");
                let mut state = self.state();
                if then.is_some() {
                    state.leave_failure = message.clone();
                }
                state.last_error = message;
                drop(state);
                self.changed();
            }
        }
    }

    fn leave_before_flash(&self, link: &mut dyn link::Link, running: &Running) -> Result<(), String> {
        if running.firmware() != Some(Firmware::ZigbeeRouter) {
            return Ok(());
        }
        self.state().leave_failure.clear();
        router::leave(link).map_err(|reason| {
            let message = format!("The Zigbee router did not leave its network ({reason}), so the radio firmware was not changed.");
            self.state().leave_failure = message.clone();
            message
        })
    }

    fn set_border_router(&self, border_router: BorderRouterState) {
        let mut state = self.state();
        if state.border_router != border_router {
            state.border_router = border_router;
            drop(state);
            self.changed();
        }
    }

    fn keep_bridge(&self, kind: BridgeKind, host_connected: bool) -> bool {
        let mut state = self.state();
        if host_connected && state.job.take().is_some() {
            state.reservation = None;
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
        let (was_bootloader, marker, marker_firmware) = {
            let state = self.state();
            (matches!(state.running, Some(Running::Bootloader(_))), state.marker, state.marker_firmware)
        };
        let hint = marker_firmware.or(self.mode().needs());
        let may_hold_xmodem = was_bootloader || after_upload;
        let probed = match self.check_uart() {
            Ok(()) => Serial::open().and_then(|mut serial| probe_after_hand_flash(&mut serial, hint, may_hold_xmodem)),
            Err(_) => {
                self.finish_probe();
                thread::sleep(IDLE);
                self.request_probe(after_upload);
                return;
            }
        };
        match probed {
            Ok(running) => {
                self.set_running(Some(running.clone()));
                if let Some(mode) = marker.filter(|_| running.firmware().is_some() && !self.update.operations.radio_repair()) {
                    self.clear_marker();
                    if mode.needs().is_some() && running.firmware() == mode.needs() {
                        self.store_mode(mode);
                    }
                }
            }
            Err(error) => crate::log_notice!("radio: probe: {error}"),
        }
        self.finish_probe();
    }

    fn finish_probe(&self) {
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
                let mut state = self.state();
                state.marker = None;
                state.marker_firmware = None;
                drop(state);
                self.changed();
            }
            Err(error) => crate::log_warning!("radio: cannot remove {FLASH_FILE}: {error}"),
        }
    }

    fn set_running(&self, running: Option<Running>) {
        if let Some(running) = &running {
            crate::log_info!("radio: running {}", running.describe());
        }
        let mut state = self.state();
        if running.as_ref().is_some_and(|running| running.firmware().is_some()) {
            state.guard_line.clear();
        }
        state.running = running;
        drop(state);
        self.changed();
    }

    fn report(&self, step: Step) {
        let mut state = self.state();
        let (text, progress) = match step {
            Step::Entering => ("Starting the radio bootloader".to_string(), None),
            Step::Uploading(name, percent) => (format!("Installing {name}"), Some(percent)),
            Step::Starting => ("Starting the new radio firmware".to_string(), None),
            Step::Guard(line) => {
                state.guard_line = line.to_string();
                drop(state);
                self.changed();
                return;
            }
        };
        if state.step != text || state.progress != progress {
            state.step = text;
            state.progress = progress;
            drop(state);
            self.changed();
        }
    }

    fn start(&self) {
        border_router::stop_leftover();
        let marker = match read_marker() {
            Ok(marker) => marker,
            Err(error) => {
                self.update.operations.set_radio_repair(true);
                crate::log_warning!("radio: cannot verify {FLASH_FILE}: {error}");
                self.changed();
                None
            }
        };
        {
            let mut state = self.state();
            state.marker = marker.map(|(_, mode)| mode);
            state.marker_firmware = marker.map(|(firmware, _)| firmware);
        }
        if self.check_uart().is_err() {
            self.request_probe(false);
            return;
        }
        let mut serial = match Serial::open() {
            Ok(serial) => serial,
            Err(error) => {
                crate::log_notice!("radio: {}: {error}", link::serial_path());
                return;
            }
        };
        let hint = marker.map(|(firmware, _)| firmware);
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
        let Some((firmware, mode)) = marker else {
            return;
        };
        if let Running::Bootloader(_) = running {
            let image = self.image(firmware).cloned();
            let firmware_id = firmware.id();
            crate::log_notice!("radio: an interrupted flash left the radio in its bootloader, installing again");
            let _reservation = match self.update.operations.reserve(crate::operation::Kind::Radio) {
                Ok(reservation) => reservation,
                Err(reason) => {
                    self.state().last_error = reason.into();
                    self.changed();
                    return;
                }
            };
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
        if running.firmware() == Some(firmware) && fits(mode, Some(&running)) {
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
            border_router::guard(&link::serial_path())?;
            let mut serial = Serial::open().map_err(|error| format!("cannot open the radio UART: {error}"))?;
            let hint = radio.state().running.as_ref().and_then(Running::firmware);
            let running = flasher::probe(&mut serial, hint).map_err(|error| format!("radio UART: {error}"))?;
            radio.set_running(Some(running.clone()));
            if !matches!(job, Job::Repair(_)) && (radio.update.operations.radio_repair() || read_marker().is_err()) {
                radio.update.operations.set_radio_repair(true);
                return Err("Check Radio status and verify the running firmware before writing.".into());
            }
            match job {
                Job::Repair(mode) => radio.repair_marker(mode, &running, || storage::remove_durably(FLASH_FILE)),
                Job::Switch(mode) => {
                    let firmware = mode.needs().ok_or("this mode needs no radio firmware")?;
                    radio.switch(&mut serial, mode, firmware, &running)
                }
                Job::Resume(firmware, mode) => radio.switch(&mut serial, mode, firmware, &running),
                Job::Update => {
                    let state = radio.state();
                    let image = radio.update_image(&state).cloned().ok_or("no newer radio firmware for the running firmware")?;
                    drop(state);
                    radio.flash(&mut serial, radio.mode(), &image, &running)
                }
            }
        });
    }

    fn repair_marker(&self, mode: Mode, running: &Running, remove: impl FnOnce() -> io::Result<()>) -> Result<(), String> {
        if running.firmware().is_none() || !fits(mode, Some(running)) {
            return Err("Cannot confirm the running firmware. Check the radio and select its matching mode before retrying.".into());
        }
        if self.mode() == Mode::ZigbeeRouter && running.firmware() == Some(Firmware::ZigbeeRouter) && mode != self.mode() {
            return Err("Verify Zigbee router mode before leaving the network.".into());
        }
        self.store_mode(mode);
        if self.mode() != mode {
            return Err("Cannot save the verified radio mode. Check storage before retrying.".into());
        }
        remove().map_err(|error| format!("cannot remove {FLASH_FILE}: {error}. Check storage over SSH and retry Apply radio mode."))?;
        {
            let mut state = self.state();
            state.marker = None;
            state.marker_firmware = None;
        }
        self.update.operations.set_radio_repair(false);
        Ok(())
    }

    fn switch(&self, serial: &mut Serial, mode: Mode, firmware: Firmware, running: &Running) -> Result<(), String> {
        if running.firmware() == Some(firmware) {
            self.clear_marker();
            self.store_mode(mode);
            return Ok(());
        }
        let image = self.image(firmware).cloned().ok_or_else(|| format!("This WallView OS carries no {} image.", firmware.title()))?;
        self.flash(serial, mode, &image, running)
    }

    fn payload(image: &Image) -> Result<Payload, String> {
        Ok(Payload { firmware: image.firmware, name: image.file_name(), data: image.read()? })
    }

    fn mode_for(&self, firmware: Firmware) -> Mode {
        let mode = self.mode();
        if mode.needs() == Some(firmware) {
            mode
        } else {
            Mode::Off
        }
    }

    fn record_flash(&self, firmware: Firmware, mode: Mode) -> Result<(), String> {
        storage::write_durably(FLASH_FILE, format!("{} {}\n", firmware.id(), mode.id()).as_bytes())
            .map_err(|error| format!("cannot record the flash in {FLASH_FILE}: {error}"))?;
        {
            let mut state = self.state();
            state.marker = Some(mode);
            state.marker_firmware = Some(firmware);
        }
        self.changed();
        Ok(())
    }

    fn flash(&self, serial: &mut Serial, mode: Mode, image: &Image, running: &Running) -> Result<(), String> {
        let mut hold = RebootHold::take(None)?;
        let target = Radio::payload(image)?;
        let fallback = running
            .firmware()
            .and_then(|firmware| self.image(firmware))
            .or_else(|| self.image(Firmware::ZigbeeNcp))
            .and_then(|fallback| Radio::payload(fallback).ok());
        self.record_flash(image.firmware, mode)?;
        if let Err(error) = self.leave_before_flash(serial, running) {
            self.clear_marker();
            return Err(error);
        }
        self.state().guard_line.clear();
        crate::log_notice!("radio: installing {} ({}) over {}", target.name, image.sha256, running.describe());
        let outcome = flasher::install(
            serial,
            &target,
            fallback.as_ref(),
            running,
            &mut |payload| self.record_flash(payload.firmware, self.mode_for(payload.firmware)),
            &mut |step| {
                hold.renew();
                self.report(step);
            },
        );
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
            Ok(Outcome::Rejected { running: now, error }) => {
                self.clear_marker();
                (now, Err(error))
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

    fn take_job(&self) -> Option<(Job, crate::operation::Reservation)> {
        let mut state = self.state();
        let job = state.job.take()?;
        let reservation = state.reservation.take()?;
        state.busy = true;
        Some((job, reservation))
    }
}

pub fn run(radio: Radio, node_name: String, friendly_name: String, serial_number: String) {
    radio.start();
    let mut retry = RETRY_FIRST;
    let mut last_error = String::new();
    loop {
        if let Some((job, _reservation)) = radio.take_job() {
            radio.execute(job);
            continue;
        }
        if let Some(after_upload) = radio.take_reprobe() {
            radio.reprobe(after_upload);
            continue;
        }
        let Some(service) = radio.wanted_service() else {
            retry = RETRY_FIRST;
            last_error.clear();
            thread::sleep(IDLE);
            continue;
        };
        let result = match service {
            Service::Bridge(kind) => bridge(&radio, kind, &node_name, &friendly_name, &serial_number),
            Service::BorderRouter => border_router(&radio),
            Service::Router => router_service(&radio),
        };
        match result {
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
                while Instant::now() < deadline && radio.wanted_service() == Some(service) {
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FlowChoice {
    None,
    Hardware,
    Automatic,
}

fn flow_choice(kind: BridgeKind, setting: Option<&str>, running: Option<&Running>) -> FlowChoice {
    if kind != BridgeKind::Coordinator {
        return FlowChoice::None;
    }
    match setting.map(str::trim) {
        Some("hardware") => FlowChoice::Hardware,
        Some("none") => FlowChoice::None,
        _ => match running {
            Some(Running::Ezsp(info)) if info.flow_control == Some(ezsp::FlowControl::Hardware) => FlowChoice::Automatic,
            _ => FlowChoice::None,
        },
    }
}

fn border_router_flow(setting: Option<&str>) -> bool {
    setting.map(str::trim) == Some("hardware")
}

struct FlowGuard {
    hardware: bool,
    deasserted_since: Option<Instant>,
}

impl FlowGuard {
    fn new(hardware: bool) -> Self {
        FlowGuard { hardware, deasserted_since: None }
    }

    fn session_started(&mut self) {
        self.deasserted_since = None;
    }

    fn release(&mut self, clear_to_send: bool, bootloader: bool, now: Instant) -> Option<&'static str> {
        if !self.hardware {
            return None;
        }
        if bootloader {
            self.hardware = false;
            return Some("the bootloader is uploading");
        }
        if clear_to_send {
            self.deasserted_since = None;
            return None;
        }
        let since = *self.deasserted_since.get_or_insert(now);
        if now.duration_since(since) < CTS_LOST {
            return None;
        }
        self.hardware = false;
        Some("CTS stayed deasserted")
    }

    fn check(&mut self, serial: &File, events: &[UploadEvent]) {
        if !self.hardware {
            return;
        }
        let clear_to_send = link::clear_to_send(serial).unwrap_or(false);
        let Some(reason) = self.release(clear_to_send, events.contains(&UploadEvent::Began), Instant::now()) else {
            return;
        };
        match link::set_hardware_flow(serial, false) {
            Ok(()) => crate::log_notice!("radio: {reason}, hardware flow control off until the bridge opens again"),
            Err(error) => {
                self.hardware = true;
                crate::log_warning!("radio: {reason}, cannot turn hardware flow control off: {error}");
            }
        }
    }
}

fn resolve_flow(choice: FlowChoice, clear_to_send: impl FnOnce() -> io::Result<bool>) -> (bool, Option<String>) {
    match choice {
        FlowChoice::None => (false, None),
        FlowChoice::Hardware => (true, None),
        FlowChoice::Automatic => match clear_to_send() {
            Ok(true) => (true, None),
            Ok(false) => (false, Some("the NCP uses hardware flow control but CTS is not asserted, running without".into())),
            Err(error) => (false, Some(format!("cannot read CTS ({error}), running without flow control"))),
        },
    }
}

fn open_serial(kind: BridgeKind, running: Option<&Running>, blocking: bool) -> io::Result<(File, bool)> {
    let path = link::serial_path();
    let setting = fs::read_to_string(FLOW_CONTROL_FILE).ok();
    let file = link::open_raw(&path, false)?;
    let (hardware_flow, notice) = resolve_flow(flow_choice(kind, setting.as_deref(), running), || link::clear_to_send(&file));
    if let Some(notice) = notice {
        crate::log_notice!("radio: {notice}");
    }
    if hardware_flow {
        link::set_hardware_flow(&file, true)?;
    }
    crate::log_info!("radio: {path}, flow control {}", if hardware_flow { "hardware" } else { "none" });
    if blocking {
        let fd = file.as_raw_fd();
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            check(flags)?;
            check(libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK))?;
        }
    }
    Ok((file, hardware_flow))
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
    let running = radio.state().running.clone();
    let (serial, hardware_flow) = open_serial(kind, running.as_ref(), true)?;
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
    let flow = Arc::new(Mutex::new(FlowGuard::new(hardware_flow)));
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
                match Session::start(stream, &serial, radio.clone(), kind == BridgeKind::Recovery, flow.clone()) {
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
    if flow.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).hardware {
        let _ = link::set_hardware_flow(&serial, false);
    }
    crate::log_info!("radio: bridge on port {BRIDGE_PORT} closed");
    Ok(())
}

enum BorderRouterExit {
    Stopped,
    WifiChanged,
}

fn wait_for_backbone(radio: &Radio) -> bool {
    loop {
        if !radio.keep_border_router() {
            return false;
        }
        if border_router::backbone_index().is_some() {
            return true;
        }
        radio.set_border_router(BorderRouterState::WaitingForWifi);
        thread::sleep(IDLE);
    }
}

fn router_service(radio: &Radio) -> io::Result<()> {
    let running = radio.state().running.clone();
    let (file, hardware_flow) = open_serial(BridgeKind::Coordinator, running.as_ref(), false)?;
    let handle = file.try_clone()?;
    let mut serial = Serial::from_file(file);
    crate::log_info!("radio: Zigbee router service started");
    radio.set_router_up(true);
    let result = router::serve(radio, &mut serial);
    radio.set_router_up(false);
    if hardware_flow {
        let _ = link::set_hardware_flow(&handle, false);
    }
    crate::log_info!("radio: Zigbee router service stopped");
    result
}

fn border_router(radio: &Radio) -> io::Result<()> {
    let serial = link::serial_path();
    let hardware_flow = border_router_flow(fs::read_to_string(FLOW_CONTROL_FILE).ok().as_deref());
    let proxy = match RestProxy::start() {
        Ok(proxy) => proxy,
        Err(error) => {
            radio.set_border_router(BorderRouterState::Failed(error.to_string()));
            return Err(error);
        }
    };
    let result = loop {
        if !wait_for_backbone(radio) {
            break Ok(BorderRouterExit::Stopped);
        }
        if let Err(message) = border_router::guard(&serial) {
            radio.set_border_router(BorderRouterState::Failed(message.clone()));
            return Err(io::Error::other(message));
        }
        let Some(index) = border_router::backbone_index() else {
            continue;
        };
        let mut router = match BorderRouter::start(&serial, hardware_flow) {
            Ok(router) => router,
            Err(error) => {
                radio.set_border_router(BorderRouterState::Failed(error.to_string()));
                return Err(error);
            }
        };
        crate::log_notice!(
            "radio: otbr-agent started on {serial}, flow control {}, REST API behind the proxy on port {}",
            if hardware_flow { "hardware" } else { "none" },
            rest_proxy::LISTEN_PORT
        );
        radio.set_border_router(BorderRouterState::Running);
        let exit = loop {
            if !radio.keep_border_router() {
                break Ok(BorderRouterExit::Stopped);
            }
            if border_router::backbone_index() != Some(index) {
                break Ok(BorderRouterExit::WifiChanged);
            }
            match router.exited() {
                Ok(Some(status)) => break Err(io::Error::other(format!("otbr-agent exited, {status}"))),
                Ok(None) => thread::sleep(IDLE),
                Err(error) => break Err(error),
            }
        };
        drop(router);
        crate::log_notice!("radio: otbr-agent stopped");
        match exit {
            Ok(BorderRouterExit::WifiChanged) => {
                crate::log_notice!("radio: the Wi-Fi interface changed, restarting otbr-agent");
                radio.set_border_router(BorderRouterState::Stopped);
            }
            other => break other,
        }
    };
    drop(proxy);
    radio.set_border_router(match &result {
        Ok(_) => BorderRouterState::Stopped,
        Err(error) => BorderRouterState::Failed(error.to_string()),
    });
    result.map(|_| ())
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

fn host_upload(radio: &Radio, hold: &mut Option<RebootHold>) -> Result<(), String> {
    if hold.is_none() {
        let reservation = radio.update.operations.reserve(crate::operation::Kind::Radio)?;
        *hold = Some(RebootHold::take(Some(reservation))?);
    }
    Ok(())
}

fn guard_upload(radio: &Radio, events: &[UploadEvent], hold: &mut Option<RebootHold>, gate: &Gate) -> bool {
    for event in events {
        match event {
            UploadEvent::Began => match host_upload(radio, hold) {
                Ok(()) => {
                    crate::log_notice!("radio: a host uploads firmware to the radio's bootloader");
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
    fn start(stream: TcpStream, serial: &File, radio: Radio, recovery: bool, flow: Arc<Mutex<FlowGuard>>) -> io::Result<Self> {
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
        flow.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).session_started();
        let stop = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Gate::default());

        let upload = Arc::new(Mutex::new(None::<RebootHold>));
        let uplink_upload = upload.clone();
        let uplink_stop = stop.clone();
        let uplink_radio = radio.clone();
        let uplink_gate = gate.clone();
        let uplink = thread::spawn(move || {
            let mut buffer = [0u8; BUFFER];
            let mut watch = UploadWatch::default();
            while !uplink_stop.load(Ordering::SeqCst) {
                if let Some(hold) = uplink_upload.lock().unwrap().as_mut() {
                    hold.renew();
                }
                let read = from_serial.read(&mut buffer);
                let events = match &read {
                    Ok(count) => watch.feed(&buffer[..*count]),
                    Err(_) => Vec::new(),
                };
                flow.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).check(&from_serial, &events);
                match read {
                    Ok(0) => {}
                    Ok(count) => {
                        if !guard_upload(&uplink_radio, &events, &mut uplink_upload.lock().unwrap(), &uplink_gate) {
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
            if uplink_upload.lock().unwrap().take().is_some() {
                uplink_radio.changed();
            }
        });

        let downlink_radio = radio.clone();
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
                        if recovery && data.contains(&b'1') {
                            if let Err(error) = host_upload(&downlink_radio, &mut upload.lock().unwrap()) {
                                crate::log_notice!("radio: closing the recovery bridge: {error}");
                                break;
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
