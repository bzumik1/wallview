pub mod channel;
mod install;
pub(crate) use install::rauc_busy;
pub mod outcome;

use std::fs::{self, File};
use std::io::Read;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::operation::{Gate, Kind as Operation, Reservation};
use crate::{clock, command, incidents, os_release, storage};
use channel::{Channel, Hold, Offer, Verdict};
use outcome::{Finished, Kind, Outcome, Pending, Phase, Resolution, Slot, Status};

const SETTINGS_FILE: &str = "/data/wallview/update";
const HOLD_FILE: &str = "/data/wallview/update-hold";
const RESULT_FILE: &str = "/data/wallview/update-result";
const PENDING_FILE: &str = "/data/wallview/update-pending";
const SWITCHED_FILE: &str = "/data/wallview/update-switched";
const STATE_TOOL: &str = "wallview-state";
const BOOT_TOOL: &str = "wallview-boot";
const SLOT_TOOL: &str = "/usr/lib/wallview/wallview-ab";
const TOOL_LIMIT: Duration = Duration::from_secs(10);
const SET_PRIMARY_LIMIT: Duration = Duration::from_secs(300);
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(5);
const RESTART_DELAY: Duration = Duration::from_secs(3);
const REBOOT_HOLD_SECONDS: &str = "900";
const VERIFY_INTERVAL: Duration = Duration::from_secs(10);
const WAIT_INTERVAL: Duration = Duration::from_secs(60);
const START_GRACE: Duration = Duration::from_secs(240);
const START_POLL: Duration = Duration::from_secs(5);
const RENEW_LIMIT: Duration = Duration::from_secs(15 * 60);
pub const DEFAULT_SOURCE: &str = "https://github.com/bzumik1/wallview/releases/download/channels";
const DEFAULT_TITLE: &str = "WallView OS";
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 3600);
const CHECK_JITTER: Duration = Duration::from_secs(30 * 60);
const RETRY_INTERVAL: Duration = Duration::from_secs(30 * 60);
const START_JITTER: Duration = Duration::from_secs(5 * 60);
const CLOCK_WAIT: Duration = Duration::from_secs(60);
const FETCH_LIMIT: Duration = Duration::from_secs(60);
const CHANNEL_FILE_LIMIT: &str = "65536";

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub channel: Channel,
    pub source: String,
    pub automatic: bool,
}

impl Settings {
    fn defaults(development: bool) -> Settings {
        Settings { channel: if development { Channel::Dev } else { Channel::Stable }, source: DEFAULT_SOURCE.into(), automatic: true }
    }

    fn parse(text: &str, development: bool) -> Settings {
        let mut settings = Settings::defaults(development);
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            match name.trim() {
                "channel" => {
                    if let Some(channel) = Channel::from_name(value.trim()).filter(|channel| Channel::offered(development).contains(channel)) {
                        settings.channel = channel;
                    }
                }
                "source" => {
                    if let Ok(source) = channel::normalize_source(value) {
                        settings.source = source;
                    }
                }
                "automatic" => settings.automatic = value.trim() != "0",
                _ => {}
            }
        }
        settings
    }

    fn format(&self) -> String {
        format!("channel={}\nsource={}\nautomatic={}\n", self.channel.name(), self.source, u8::from(self.automatic))
    }
}

#[derive(Debug, PartialEq)]
pub struct LastUpdate {
    pub phase: Phase,
    pub version: String,
    pub detail: String,
    pub progress: Option<f32>,
    pub result_id: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Report {
    pub current: String,
    pub latest: String,
    pub title: String,
    pub summary: String,
    pub url: String,
    pub in_progress: bool,
    pub progress: Option<f32>,
}

const NOT_AB: &str = "Updates are installed only on the A/B layout. This panel was not started from an A/B slot, so its system is installed by hand.";

fn compose(current: Option<&str>, offer: Option<&Offer>, hold: Option<&Hold>, channel: Channel, ab: Option<bool>) -> Report {
    let running = current.unwrap_or(os_release::UNKNOWN).to_string();
    let quiet = Report {
        current: running.clone(),
        latest: running,
        title: DEFAULT_TITLE.into(),
        summary: String::new(),
        url: String::new(),
        in_progress: false,
        progress: None,
    };
    if ab == Some(false) {
        return Report { summary: NOT_AB.into(), ..quiet };
    }
    let Some(offer) = offer else {
        return quiet;
    };
    let title = if offer.title.is_empty() { format!("{DEFAULT_TITLE} {}", offer.version) } else { offer.title.clone() };
    match channel::judge(current, offer, hold, channel) {
        Verdict::Offered => Report { latest: offer.version.clone(), title, summary: offer.notes.clone(), url: offer.release_url.clone(), ..quiet },
        Verdict::UpToDate => Report { title, summary: offer.notes.clone(), url: offer.release_url.clone(), ..quiet },
        Verdict::Refused(reason) => Report { summary: reason, ..quiet },
    }
}

fn present(mut report: Report, live: Option<&Live>, outcome: Option<&Outcome>) -> Report {
    if let Some(live) = live {
        report.in_progress = live.phase != Phase::Unknown;
        report.progress = live.progress;
    } else if let Some(outcome) = outcome.filter(|outcome| outcome.result.unsuccessful()) {
        let prefix = format!("**Last update {}:** {}", outcome.result.text(), outcome.detail());
        report.summary = if report.summary.is_empty() { prefix } else { format!("{prefix}\n\n{}", report.summary) };
    }
    report
}

fn random_number() -> u64 {
    let mut bytes = [0u8; 8];
    let read = File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes));
    if read.is_ok() {
        u64::from_le_bytes(bytes)
    } else {
        (clock::now() as u64) ^ (u64::from(std::process::id()) << 32)
    }
}

fn random_fraction() -> f64 {
    (random_number() % 1_000_000) as f64 / 1_000_000.0
}

fn jittered(base: Duration, jitter: Duration) -> Duration {
    base.saturating_sub(jitter) + jitter.mul_f64(2.0 * random_fraction())
}

fn read_hold() -> Option<Hold> {
    fs::read_to_string(HOLD_FILE).ok().and_then(|text| channel::parse_hold(&text))
}

pub fn read_status() -> Option<Status> {
    command::output(STATE_TOOL, &["status"], TOOL_LIMIT).map(|text| Status::parse(&text))
}

fn read_record<T>(path: &str, parse: impl FnOnce(&str) -> Option<T>) -> std::io::Result<Option<T>> {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text).map(Some).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("invalid record in {path}"))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_pending() -> std::io::Result<Option<Pending>> {
    read_record(PENDING_FILE, Pending::parse)
}

pub(crate) fn pending_change() -> Result<Option<Pending>, &'static str> {
    read_pending().map_err(|_| "Cannot read the pending OS change. Check update-pending over SSH.")
}

fn first_boot_due(busy: Option<bool>, status: Option<&Status>, pending: &Pending, running: &str) -> bool {
    let install = if busy == Some(false) { outcome::InstallState::Idle } else { outcome::InstallState::Writing };
    matches!(outcome::resolve(status, Some(pending), None, running, install), Resolution::Waiting(_))
}

pub(crate) fn awaits_first_boot(pending: &Pending) -> bool {
    let busy = install::rauc_busy();
    first_boot_due(busy, read_status().as_ref(), pending, os_release::version_or_unknown())
}

fn write_pending(pending: &Pending) -> Result<(), String> {
    if !storage::ready() {
        return Err("/data is not ready to record the update".into());
    }
    storage::write_durably(PENDING_FILE, pending.format().as_bytes()).map_err(|error| format!("cannot record the update on /data: {error}"))
}

fn new_pending(kind: Kind, version: &str, from: &str, slot: Slot, boot: String) -> Pending {
    Pending {
        kind,
        version: version.into(),
        from: from.into(),
        slot,
        id: format!("{:016x}", random_number()),
        boot,
        requested: None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallBoot {
    Current,
    Other,
    Unknown,
}

fn valid_boot_id(saved: &str) -> bool {
    saved.len() == 8 && saved.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn install_boot(saved: &str, current: Option<&str>, following: bool) -> InstallBoot {
    if following {
        return InstallBoot::Current;
    }
    match current {
        Some(id) if valid_boot_id(saved) => {
            if saved.eq_ignore_ascii_case(id) { InstallBoot::Current } else { InstallBoot::Other }
        }
        _ => InstallBoot::Unknown,
    }
}

#[derive(Default)]
struct Identity {
    pending_id: String,
    saved: String,
    confirmed: bool,
    retried: bool,
}

struct Writer {
    identity: Identity,
    start: Instant,
    grace: Duration,
    next_renewal: Duration,
    polling: bool,
    held: bool,
    reservation: Option<Reservation>,
}

impl Writer {
    fn new(start: Instant, grace: Duration) -> Self {
        Self { identity: Identity::default(), start, grace, next_renewal: Duration::ZERO, polling: false, held: false, reservation: None }
    }

    fn identify(&mut self, id: &str, saved: &str, current: Option<&str>, following: bool) -> InstallBoot {
        if self.identity.pending_id != id || self.identity.saved != saved {
            self.identity = Identity { pending_id: id.into(), saved: saved.into(), ..Identity::default() };
        }
        let boot = install_boot(saved, current, following);
        if boot == InstallBoot::Unknown && self.identity.confirmed {
            return InstallBoot::Current;
        }
        self.identity.confirmed = boot == InstallBoot::Current;
        boot
    }

    fn retry_identity(&mut self) -> bool {
        if self.identity.retried || self.identity.confirmed || !valid_boot_id(&self.identity.saved) {
            return false;
        }
        self.identity.retried = true;
        self.polling = true;
        true
    }

    fn waiting(&mut self, busy: Option<bool>, now: Instant) -> bool {
        if busy == Some(true) {
            self.grace = Duration::ZERO;
        }
        self.polling = busy != Some(false) || now.duration_since(self.start) < self.grace;
        self.polling
    }

    fn renew_at(&mut self, now: Instant) -> bool {
        let elapsed = now.duration_since(self.start);
        if elapsed >= RENEW_LIMIT || elapsed < self.next_renewal {
            return false;
        }
        self.next_renewal = elapsed + WAIT_INTERVAL;
        true
    }

    fn renew(&mut self) {
        if self.renew_at(Instant::now()) {
            if command::run(BOOT_TOOL, &["hold", REBOOT_HOLD_SECONDS], TOOL_LIMIT) {
                self.held = true;
            } else {
                self.next_renewal = Duration::ZERO;
                crate::log_warning!("update: cannot renew the reboot hold while waiting for RAUC");
            }
        }
    }
}

fn finish_switch(outcome: &Outcome, slot: Slot) -> std::io::Result<()> {
    storage::write_durably(SWITCHED_FILE, format!("{}\n", slot.letter()).as_bytes())?;
    let complete = Outcome { switched: None, ..outcome.clone() };
    storage::write_durably(RESULT_FILE, complete.format().as_bytes())
}

fn commit_result(outcome: &Outcome, pending: bool, retire_switch: bool) -> std::io::Result<()> {
    if !storage::ready() {
        return Err(std::io::Error::other("/data is not ready"));
    }
    if pending && read_pending()?.is_some_and(|record| record.id != outcome.id) {
        return Err(std::io::Error::other("the pending update id changed"));
    }
    if let Some(hold) = &outcome.hold {
        let text = format!("version={}\nreason={}\n", hold.version, outcome::one_line(&hold.reason));
        storage::write_durably(HOLD_FILE, text.as_bytes())?;
    }
    storage::write_durably(RESULT_FILE, outcome.format().as_bytes())?;
    if let Some(slot) = outcome.switched {
        finish_switch(outcome, slot)?;
    }
    if retire_switch {
        storage::remove_durably(SWITCHED_FILE)?;
    }
    if pending {
        storage::remove_durably(PENDING_FILE)?;
    }
    Ok(())
}

fn release_reboots() {
    if !command::run(BOOT_TOOL, &["release"], TOOL_LIMIT) {
        crate::log_warning!("update: cannot release the reboot hold of the health supervisor");
    }
}

fn refused(version: &str, reason: impl Into<String>) -> Finished {
    Finished { result: Phase::Refused, version: version.into(), reason: reason.into(), hold: None, switched: None, id: None }
}

fn failed(version: &str, reason: impl Into<String>) -> Finished {
    Finished { result: Phase::Failed, version: version.into(), reason: reason.into(), hold: None, switched: None, id: None }
}

fn ready_for_change() -> Result<Slot, String> {
    if !storage::ready() {
        return Err("/data is not ready".into());
    }
    let booted = read_status().ok_or("cannot read the A/B state")?.ready_for_change()?;
    if read_pending().map_err(|_| "cannot read the pending update")?.is_some() {
        return Err("an earlier update has not finished".into());
    }
    Ok(booted)
}

#[derive(Clone, Debug, PartialEq)]
struct Live {
    phase: Phase,
    version: String,
    detail: String,
    progress: Option<f32>,
}

impl Live {
    fn new(phase: Phase, version: &str, detail: impl Into<String>, progress: Option<f32>) -> Live {
        Live { phase, version: version.into(), detail: outcome::one_line(&detail.into()), progress }
    }

    fn awaiting_restart(version: &str) -> Live {
        let detail = format!("{version} starts at the next restart. Press Restart to start it.");
        Live::new(Phase::Installing, version, detail, None)
    }
}

struct State {
    settings: Settings,
    hold: Option<Hold>,
    offer: Option<Offer>,
    generation: u64,
    manual: bool,
    next: Option<Instant>,
    live: Option<Live>,
    outcome: Option<Outcome>,
    busy: bool,
    saving_hold: bool,
    ab: Option<bool>,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    store: Mutex<()>,
    changes: AtomicU64,
}

struct Job {
    generation: u64,
    channel: Channel,
    source: String,
}

#[derive(Clone)]
pub struct Update {
    shared: Arc<Shared>,
    pub(crate) operations: Gate,
}

impl Update {
    pub fn load() -> Self {
        let development = os_release::development();
        let settings = fs::read_to_string(SETTINGS_FILE).map_or_else(|_| Settings::defaults(development), |text| Settings::parse(&text, development));
        let next = settings.automatic.then(|| Instant::now() + START_JITTER.mul_f64(random_fraction()));
        Update {
            operations: Gate::shared(),
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    settings,
                    hold: read_hold(),
                    offer: None,
                    generation: 0,
                    manual: false,
                    next,
                    live: None,
                    outcome: None,
                    busy: false,
                    saving_hold: false,
                    ab: read_status().map(|status| status.booted.is_some()),
                }),
                wake: Condvar::new(),
                store: Mutex::new(()),
                changes: AtomicU64::new(0),
            }),
        }
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst).wrapping_add(self.operations.changes())
    }

    pub fn settings(&self) -> Settings {
        self.shared.state.lock().unwrap().settings.clone()
    }

    pub fn channels(&self) -> Vec<Channel> {
        Channel::offered(os_release::development())
    }

    pub fn report(&self) -> Report {
        let state = self.shared.state.lock().unwrap();
        let report = compose(os_release::version(), state.offer.as_ref(), state.hold.as_ref(), state.settings.channel, state.ab);
        present(report, state.live.as_ref(), state.outcome.as_ref())
    }

    pub fn last_update(&self) -> LastUpdate {
        let state = self.shared.state.lock().unwrap();
        match (&state.live, &state.outcome) {
            (Some(live), _) => LastUpdate { phase: live.phase, version: live.version.clone(), detail: live.detail.clone(), progress: live.progress, result_id: None },
            (None, Some(outcome)) => LastUpdate {
                phase: outcome.result,
                version: outcome.version.clone(),
                detail: outcome.detail(),
                progress: None,
                result_id: Some(outcome.id.clone()),
            },
            (None, None) => LastUpdate { phase: Phase::Idle, version: String::new(), detail: String::new(), progress: None, result_id: None },
        }
    }

    pub fn result(&self) -> Option<Outcome> {
        self.shared.state.lock().unwrap().outcome.clone()
    }

    fn changed(&self) {
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
        self.shared.wake.notify_all();
    }

    fn store(&self, change: impl FnOnce(&mut Settings)) {
        let _store = self.shared.store.lock().unwrap();
        let mut settings = self.settings();
        let before = settings.clone();
        change(&mut settings);
        if settings == before {
            self.changed();
            return;
        }
        if !storage::ready() {
            crate::log_warning!("update: cannot store the update settings while /data is not ready");
            self.changed();
            return;
        }
        if let Err(error) = storage::write_setting(SETTINGS_FILE, settings.format().as_bytes()) {
            crate::log_warning!("update: cannot store the update settings: {error}");
            self.changed();
            return;
        }
        let mut state = self.shared.state.lock().unwrap();
        if settings.channel != before.channel || settings.source != before.source {
            state.offer = None;
            state.generation += 1;
            if settings.automatic {
                state.next = Some(Instant::now());
            }
        }
        if settings.automatic != before.automatic {
            state.next = settings.automatic.then(|| Instant::now() + START_JITTER.mul_f64(random_fraction()));
        }
        state.settings = settings;
        drop(state);
        self.changed();
    }

    pub fn set_channel(&self, label: &str) {
        let channel = Channel::from_label(label).filter(|channel| self.channels().contains(channel));
        self.store(|settings| {
            if let Some(channel) = channel {
                settings.channel = channel;
            }
        });
    }

    pub fn set_source(&self, text: &str) {
        let source = if text.trim().is_empty() { Ok(DEFAULT_SOURCE.to_string()) } else { channel::normalize_source(text) };
        if let Err(reason) = &source {
            crate::log_warning!("update: {reason}, keeping the previous source");
        }
        self.store(|settings| {
            if let Ok(source) = source {
                settings.source = source;
            }
        });
    }

    pub fn set_automatic(&self, automatic: bool) {
        self.store(|settings| settings.automatic = automatic);
    }

    pub fn check_now(&self, release_hold: bool) {
        if release_hold {
            let _store = self.shared.store.lock().unwrap();
            if !self.shared.state.lock().unwrap().saving_hold && read_hold().is_some() {
                if !storage::ready() {
                    crate::log_warning!("update: cannot release the hold while /data is not ready");
                } else {
                    match storage::remove_durably(HOLD_FILE) {
                        Ok(()) => crate::log_info!("update: the hold is released"),
                        Err(error) => crate::log_warning!("update: cannot release the hold: {error}"),
                    }
                }
            }
        }
        let mut state = self.shared.state.lock().unwrap();
        state.manual = true;
        if !state.saving_hold {
            state.hold = read_hold();
        }
        drop(state);
        self.changed();
    }

    pub fn install(&self) {
        let Some((reservation, (offer, hold, channel, source))) = self.begin(Operation::Install, Live::new(Phase::Downloading, "", "checking whether the update can be installed", None), |state| {
            (state.offer.clone(), state.hold.clone(), state.settings.channel, state.settings.source.clone())
        }) else {
            return;
        };
        let update = self.clone();
        thread::spawn(move || {
            update.install_offer(offer, hold, channel, source, reservation);
        });
    }

    pub fn previous_version(&self) {
        if let Some((reservation, ())) = self.begin(Operation::Previous, Live::new(Phase::Installing, "", "checking whether the previous version can be started", None), |_| ()) {
            let update = self.clone();
            thread::spawn(move || {
                update.switch_back(reservation);
            });
        }
    }

    fn begin<T>(&self, kind: Operation, live: Live, take: impl FnOnce(&State) -> T) -> Option<(Reservation, T)> {
        let reservation = self.operations.reserve(kind).ok()?;
        let mut state = self.shared.state.lock().unwrap();
        if state.busy {
            self.operations.refuse("The previous OS change is still being checked.");
            return None;
        }
        state.busy = true;
        state.live = Some(live);
        let taken = take(&state);
        drop(state);
        self.changed();
        Some((reservation, taken))
    }

    fn show(&self, live: Live) {
        let mut state = self.shared.state.lock().unwrap();
        if state.live.as_ref() == Some(&live) {
            return;
        }
        state.live = Some(live);
        drop(state);
        self.changed();
    }

    fn hide(&self) {
        let mut state = self.shared.state.lock().unwrap();
        if state.live.take().is_some() {
            drop(state);
            self.changed();
        }
    }

    fn accept(offer: Option<Offer>, hold: Option<&Hold>, channel: Channel, source: &str) -> Result<(Offer, String, Slot, String), Finished> {
        let offer = offer.ok_or_else(|| refused("", "no update is offered; press Check for updates first"))?;
        let version = offer.version.clone();
        match channel::judge(os_release::version(), &offer, hold, channel) {
            Verdict::Offered => {}
            Verdict::UpToDate => return Err(refused(&version, format!("{version} is already running"))),
            Verdict::Refused(reason) => return Err(refused(&version, reason)),
        }
        let booted = ready_for_change().map_err(|reason| refused(&version, reason))?;
        let boot = clock::boot_id().ok_or_else(|| refused(&version, "cannot read the boot id to record the update"))?;
        install::check_space(offer.size).map_err(|reason| refused(&version, reason))?;
        let url = install::bundle_url(source, &offer.bundle).map_err(|reason| refused(&version, reason))?;
        Ok((offer, url, booted, boot))
    }

    fn install_offer(&self, offer: Option<Offer>, hold: Option<Hold>, channel: Channel, source: String, reservation: Reservation) {
        let (offer, url, booted, boot) = match Update::accept(offer, hold.as_ref(), channel, &source) {
            Ok(accepted) => accepted,
            Err(finished) => return self.conclude(finished),
        };
        let version = offer.version.clone();
        let target = booted.other();
        crate::log_info!("update: installing {version} from {url} into slot {}", target.letter());
        let mut pending = new_pending(Kind::Install, &version, os_release::version_or_unknown(), target, boot);
        let progress = |phase: Phase, percent: f32| {
            let detail = match phase {
                Phase::Downloading => format!("downloading {version}"),
                _ => format!("writing {version} to slot {}", target.letter()),
            };
            self.show(Live::new(phase, &version, detail, Some(percent.floor())));
        };
        let mut recorded = false;
        match install::run(&url, &offer, &progress, || {
            pending.requested = Some(clock::uptime() as u64);
            let result = write_pending(&pending);
            recorded = result.is_ok() || self.owns_pending(&pending);
            result
        }) {
            Ok(()) => self.restart(reservation, &version, format!("{version} is written to slot {}, restarting", target.letter()), &format!("update to {version}")),
            Err(failure) if failure.uncertain => {
                crate::log_warning!("update: the install of {version} has an uncertain ending: {}", failure.reason);
                self.show(Live::new(Phase::Unknown, &version, format!("{}; waiting for RAUC", outcome::one_line(&failure.reason)), None));
                self.follow(&pending, reservation);
            }
            Err(failure) => {
                if failure.written {
                    release_reboots();
                }
                let id = recorded.then_some(pending.id);
                self.conclude(Finished { result: failure.result, version, reason: failure.reason, hold: None, switched: None, id });
            }
        }
    }

    fn switch_back(&self, reservation: Reservation) {
        let running = os_release::version_or_unknown().to_string();
        let accepted = ready_for_change().and_then(|booted| {
            let status = read_status().ok_or("cannot read the A/B state")?;
            let other = booted.other();
            let slot = status.slot(other);
            if slot.status != "good" || slot.version.is_empty() {
                let state = if slot.status.is_empty() { "unknown" } else { slot.status.as_str() };
                return Err(format!("Previous version needs slot {} to be good with a WallView version; it is {state}", other.letter()));
            }
            Ok((other, slot.version.clone()))
        });
        let (target, version) = match accepted {
            Ok(accepted) => accepted,
            Err(reason) => return self.conclude(refused("", reason)),
        };
        let pending = new_pending(Kind::Previous, &version, &running, target, clock::boot_id().unwrap_or_default());
        if let Err(reason) = write_pending(&pending) {
            let id = self.owns_pending(&pending).then_some(pending.id);
            return self.conclude(Finished { id, ..failed(&version, reason) });
        }
        if !command::run(BOOT_TOOL, &["hold", REBOOT_HOLD_SECONDS], TOOL_LIMIT) {
            return self.conclude(Finished { id: Some(pending.id), ..failed(&version, "cannot hold the reboots of the health supervisor") });
        }
        self.show(Live::new(Phase::Installing, &version, format!("switching to {version} in slot {}", target.letter()), None));
        if !command::run(SLOT_TOOL, &["set-primary", target.letter()], SET_PRIMARY_LIMIT) {
            release_reboots();
            let failure = failed(&version, format!("cannot make slot {} the primary slot", target.letter()));
            return self.conclude(Finished { id: Some(pending.id), ..failure });
        }
        self.restart(reservation, &version, format!("{version} starts from slot {}, restarting", target.letter()), &format!("Previous version {version}"));
    }

    fn restart(&self, reservation: Reservation, version: &str, detail: String, reason: &str) {
        self.show(Live::new(Phase::Installing, version, detail, None));
        release_reboots();
        crate::log_notice!("update: restarting for {reason}");
        thread::sleep(RESTART_DELAY);
        command::run("wallview-log", &["shutdown", "--by", "update", reason], SHUTDOWN_LIMIT);
        let restarted = Command::new("reboot").status().is_ok_and(|status| status.success());
        if restarted {
            reservation.restarting();
        } else {
            crate::log_warning!("update: the restart failed");
        }
        let mut state = self.shared.state.lock().unwrap();
        state.busy = false;
        state.live = Some(if restarted {
            Live::new(Phase::Installing, version, format!("{version} starts at the next restart"), None)
        } else {
            Live::awaiting_restart(version)
        });
        drop(state);
        self.changed();
    }

    fn conclude(&self, finished: Finished) {
        let pending = finished.id.is_some();
        let outcome = Outcome {
            result: finished.result,
            version: finished.version,
            reason: outcome::one_line(&finished.reason),
            id: finished.id.unwrap_or_else(|| format!("{:016x}", random_number())),
            stored: false,
            hold: finished.hold,
            switched: finished.switched,
        };
        self.save_result(outcome, pending, false);
    }

    fn save_result(&self, outcome: Outcome, pending: bool, retire_switch: bool) {
        if let Some(hold) = &outcome.hold {
            let _store = self.shared.store.lock().unwrap();
            let mut state = self.shared.state.lock().unwrap();
            state.hold = Some(hold.clone());
            state.saving_hold = true;
        }
        let mut delay = START_POLL;
        loop {
            let store = self.shared.store.lock().unwrap();
            let result = commit_result(&outcome, pending, retire_switch);
            drop(store);
            let Err(error) = result else { break };
            crate::log_warning!("update: cannot store the update result: {error}");
            if !pending && outcome.switched.is_none() {
                break;
            }
            self.show(Live::new(Phase::Unknown, &outcome.version, "waiting to save the update result on /data", None));
            thread::sleep(delay);
            delay = (delay * 2).min(WAIT_INTERVAL);
        }
        let detail = outcome.detail();
        match outcome.result {
            Phase::Good => crate::log_info!("update: {} is good", outcome.version),
            result => crate::log_warning!("update: {} {}: {detail}", result.text(), outcome.version),
        }
        let incident = match outcome.result {
            Phase::RolledBack => Some("update_rolled_back"),
            Phase::Failed => Some("update_failed"),
            _ => None,
        };
        if let Some(kind) = incident {
            incidents::record_update(kind, &format!("{} {}: {detail}", outcome.result.text(), outcome.version));
        }
        let mut state = self.shared.state.lock().unwrap();
        state.saving_hold = false;
        state.outcome = Some(outcome);
        state.live = None;
        state.busy = false;
        drop(state);
        self.changed();
    }

    fn retry_record<T>(&self, mut read: impl FnMut() -> std::io::Result<T>) -> T {
        let mut delay = START_POLL;
        loop {
            match read() {
                Ok(value) => return value,
                Err(error) => {
                    crate::log_warning!("update: cannot reconcile the update records: {error}");
                    self.show(Live::new(Phase::Unknown, "", "waiting to read the update records on /data", None));
                    thread::sleep(delay);
                    delay = (delay * 2).min(WAIT_INTERVAL);
                }
            }
        }
    }

    fn owns_pending(&self, pending: &Pending) -> bool {
        self.retry_record(read_pending).as_ref() == Some(pending)
    }

    fn saved_result(&self, pending: Option<&Pending>, status: Option<&Status>) -> Option<Outcome> {
        self.retry_record(|| {
            let saved = read_record(RESULT_FILE, |text| Outcome::for_pending(text, pending));
            if pending.is_some() {
                return Ok(saved?.flatten());
            }
            let Some(status) = status.filter(|state| state.valid) else { return Ok(None) };
            let mut stored = match saved {
                Err(_) if status.switched_by_golden == Some(false) => return Ok(None),
                result => result?.flatten(),
            };
            if let Some(outcome) = stored.as_mut() {
                if let Some(slot) = outcome.switched {
                    finish_switch(outcome, slot)?;
                    outcome.switched = None;
                }
            }
            Ok(stored)
        })
    }

    fn reported_switch(&self, status: Option<&Status>, pending: bool) -> Option<Slot> {
        let status = status.filter(|state| state.valid)?;
        if !status.switched_by_golden? {
            if self.retry_record(|| std::path::Path::new(SWITCHED_FILE).try_exists()) {
                self.retry_record(|| storage::remove_durably(SWITCHED_FILE));
            }
            return None;
        }
        if pending {
            return None;
        }
        self.retry_record(|| read_record(SWITCHED_FILE, |text| Slot::parse(text.trim())))
    }

    fn settle(&self, owner: Option<&Pending>, writer: &mut Option<Writer>) -> Option<Duration> {
        let following = owner.is_some();
        if !following && !writer.as_ref().is_some_and(|watch| watch.polling) {
            let mut state = self.shared.state.lock().unwrap();
            if state.busy {
                return Some(WAIT_INTERVAL);
            }
            state.busy = true;
        }
        let pending = owner.cloned().or_else(|| self.retry_record(read_pending));
        let install = pending.as_ref().filter(|record| record.kind == Kind::Install);
        let boot = install.map(|record| {
            let watch = writer.get_or_insert_with(|| {
                let elapsed = record.requested.filter(|_| record.from == os_release::version_or_unknown()).map(|time| (clock::uptime() as u64).saturating_sub(time));
                let grace = elapsed.map_or(Duration::ZERO, |secs| START_GRACE.saturating_sub(Duration::from_secs(secs)));
                Writer::new(Instant::now(), grace)
            });
            watch.identify(&record.id, &record.boot, clock::boot_id().as_deref(), following)
        });
        let mut poll = WAIT_INTERVAL;
        let writing = writer.as_mut().filter(|_| matches!(boot, Some(InstallBoot::Current | InstallBoot::Unknown))).is_some_and(|watch| {
            let busy = install::rauc_busy();
            if busy == Some(false) && boot == Some(InstallBoot::Current) && install::refusal().is_some() {
                watch.grace = Duration::ZERO;
            }
            if !watch.waiting(busy, Instant::now()) {
                return false;
            }
            watch.renew();
            if watch.start.elapsed() < WAIT_INTERVAL.max(watch.grace) {
                poll = START_POLL;
            }
            true
        });
        let (status, stored) = if writing {
            (None, None)
        } else {
            let refusal = (boot == Some(InstallBoot::Current)).then(install::refusal).flatten();
            if writer.as_mut().is_some_and(|watch| std::mem::take(&mut watch.held)) || refusal.is_some() {
                release_reboots();
            }
            let status = read_status();
            let stored = self.saved_result(pending.as_ref(), status.as_ref());
            if let (Some(record), Some(outcome)) = (&pending, &stored) {
                if record.id == outcome.id {
                    let clear = status.as_ref().is_some_and(|state| state.valid && state.switched_by_golden == Some(false));
                    self.save_result(outcome.clone(), true, clear);
                    return None;
                }
            }
            if boot == Some(InstallBoot::Unknown) && writer.as_mut().is_some_and(Writer::retry_identity) {
                self.show(Live::new(Phase::Unknown, install.map_or("", |record| record.version.as_str()), "waiting to confirm the install boot id", None));
                return Some(START_POLL);
            }
            if let (Some(record), Some(reason)) = (install, refusal) {
                self.conclude(Finished { id: Some(record.id.clone()), ..refused(&record.version, reason) });
                return None;
            }
            (status, stored)
        };
        let reported = self.reported_switch(status.as_ref(), pending.is_some());
        let install_state = match (writing, boot) {
            (true, _) => outcome::InstallState::Writing,
            (false, Some(InstallBoot::Current)) => outcome::InstallState::IdleOnInstallBoot,
            _ => outcome::InstallState::Idle,
        };
        let resolution = outcome::resolve(status.as_ref(), pending.as_ref(), reported, os_release::version_or_unknown(), install_state);
        let (live, interval) = match resolution {
            Resolution::Nothing => {
                if let Some(outcome) = stored.filter(|_| status.as_ref().is_some_and(|state| state.valid && state.booted.is_some() && state.switched_by_golden.is_some())) {
                    let mut state = self.shared.state.lock().unwrap();
                    if state.outcome.is_none() {
                        state.outcome = Some(outcome);
                        drop(state);
                        self.changed();
                    }
                }
                (None, None)
            }
            Resolution::Verifying(version) => (Some(Live::new(Phase::Verifying, &version, format!("{version} runs on trial until it is marked good"), None)), Some(VERIFY_INTERVAL)),
            Resolution::Waiting(version) => {
                if let Some(watch) = writer.as_mut() {
                    watch.reservation = None;
                }
                (Some(Live::awaiting_restart(&version)), Some(WAIT_INTERVAL))
            }
            Resolution::Unknown(reason) => (Some(Live::new(Phase::Unknown, pending.as_ref().map_or("", |pending| pending.version.as_str()), reason, None)), Some(poll)),
            Resolution::Finished(finished) => {
                self.conclude(finished);
                return None;
            }
        };
        match live {
            Some(live) => self.show(live),
            None => self.hide(),
        }
        if (!following && !writing) || interval.is_none() {
            self.shared.state.lock().unwrap().busy = false;
        }
        interval
    }

    fn follow(&self, pending: &Pending, reservation: Reservation) {
        let mut watch = Writer::new(Instant::now(), START_GRACE);
        watch.reservation = Some(reservation);
        watch.renew();
        let mut writer = Some(watch);
        while let Some(interval) = self.settle(Some(pending), &mut writer) {
            thread::sleep(interval);
        }
    }

    fn next_job(&self) -> Job {
        let mut state = self.shared.state.lock().unwrap();
        loop {
            let now = Instant::now();
            let due = state.next.is_some_and(|next| next <= now);
            if due && !state.manual && !clock::system_known() {
                state.next = Some(now + CLOCK_WAIT);
                continue;
            }
            if state.manual || due {
                state.manual = false;
                state.next = None;
                return Job { generation: state.generation, channel: state.settings.channel, source: state.settings.source.clone() };
            }
            state = match state.next {
                Some(next) => self.shared.wake.wait_timeout(state, next - now).unwrap().0,
                None => self.shared.wake.wait(state).unwrap(),
            };
        }
    }

    fn finish(&self, job: Job, result: Result<Offer, String>) {
        let mut state = self.shared.state.lock().unwrap();
        if !state.saving_hold {
            state.hold = read_hold();
        }
        if job.generation != state.generation {
            return;
        }
        let interval = match result {
            Ok(offer) => {
                crate::log_info!("update: the {} channel offers {}", job.channel.label(), offer.version);
                state.offer = Some(offer);
                jittered(CHECK_INTERVAL, CHECK_JITTER)
            }
            Err(reason) => {
                crate::log_warning!("update: the check failed, keeping the last result: {reason}");
                jittered(RETRY_INTERVAL, RETRY_INTERVAL / 6)
            }
        };
        if state.settings.automatic && state.next.is_none() {
            state.next = Some(Instant::now() + interval);
        }
        drop(state);
        self.changed();
    }
}

fn fetch(source: &str, channel: Channel) -> Result<Offer, String> {
    let url = format!("{source}/{}.json", channel.name());
    let protocol = format!("={}", channel::scheme(source));
    let arguments = [
        "-q",
        "--silent",
        "--globoff",
        "--fail",
        "--location",
        "--max-redirs",
        "5",
        "--proto",
        &protocol,
        "--proto-redir",
        &protocol,
        "--max-filesize",
        CHANNEL_FILE_LIMIT,
        "--connect-timeout",
        "15",
        "--max-time",
        "45",
        &url,
    ];
    let body = command::output("curl", &arguments, FETCH_LIMIT).ok_or_else(|| format!("cannot fetch {url}"))?;
    channel::parse(&body, channel)
}

pub fn run(update: Update) {
    loop {
        let job = update.next_job();
        let result = fetch(&job.source, job.channel);
        update.finish(job, result);
    }
}

pub fn watch(update: Update) {
    install::unmount();
    storage::wait_until_ready("the update result");
    let mut writer = None;
    while let Some(interval) = update.settle(None, &mut writer) {
        thread::sleep(interval);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_confirmed_other_boot_skips_the_writer() {
        assert_eq!(install_boot("", None, false), InstallBoot::Unknown);
        assert_eq!(install_boot("", Some("12345678"), false), InstallBoot::Unknown);
        assert_eq!(install_boot("12345678", None, false), InstallBoot::Unknown);
        assert_eq!(install_boot("12345678", Some("12345678"), false), InstallBoot::Current);
        assert_eq!(install_boot("12345678", Some("abcdef01"), false), InstallBoot::Other);
        assert_eq!(install_boot("12345678", None, true), InstallBoot::Current);
        assert_eq!(install_boot("", None, true), InstallBoot::Current);
    }

    #[test]
    fn a_matching_boot_survives_a_failed_read_only_for_the_same_record() {
        let mut writer = Writer::new(Instant::now(), Duration::ZERO);
        assert_eq!(writer.identify("first", "12345678", Some("12345678"), false), InstallBoot::Current);
        assert_eq!(writer.identify("first", "12345678", None, false), InstallBoot::Current);
        assert_eq!(writer.identify("second", "12345678", None, false), InstallBoot::Unknown);
        assert!(writer.retry_identity());
        assert!(!writer.retry_identity());
        assert_eq!(writer.identify("second", "12345678", Some("12345678"), false), InstallBoot::Current);
        assert_eq!(writer.identify("second", "", Some("12345678"), false), InstallBoot::Unknown);
        assert!(!writer.retry_identity());
    }

    #[test]
    fn no_completion_and_unavailable_probes_keep_a_bounded_hold() {
        let start = Instant::now();
        let second = Duration::from_secs;
        let mut writer = Writer::new(start, START_GRACE);
        let mut expires = second(900) - install::INSTALL_LIMIT;
        for t in (0..=1800).step_by(5) {
            let at = second(t);
            if t < 900 {
                assert!(at < expires);
            }
            if writer.renew_at(start + at) {
                assert!(t < 900);
                expires = at + second(900);
            }
            assert!(writer.waiting(None, start + at));
        }
        assert!(expires <= second(1800));
        assert!(!writer.waiting(Some(false), start + second(1801)));
    }

    #[test]
    fn a_queued_call_can_appear_idle_before_it_starts() {
        let start = Instant::now();
        let mut writer = Writer::new(start, Duration::from_secs(3));
        assert!(writer.waiting(Some(false), start));
        assert!(writer.waiting(Some(true), start + Duration::from_secs(1)));
        assert!(!writer.waiting(Some(false), start + Duration::from_secs(2)));
        let mut absent = Writer::new(start, Duration::from_secs(3));
        assert!(!absent.waiting(Some(false), start + Duration::from_secs(3)));
    }

    #[test]
    fn only_a_written_change_on_an_idle_installer_awaits_its_first_boot() {
        let status = |primary: &str, booted: &str, target: &str| {
            Status::parse(&format!(
                "booted=A\nrecord=valid\nprimary={primary}\nswitched_by_golden=0\nslot_a_status={booted}\nslot_a_version=2026.12.0\nslot_b_status={target}\nslot_b_reason=none\nslot_b_version=2026.12.1\n"
            ))
        };
        let waiting = status("B", "good", "trial");
        for kind in [Kind::Install, Kind::Previous] {
            let pending = new_pending(kind, "2026.12.1", "2026.12.0", Slot::B, "0123abcd".into());
            let due = |busy, status: Option<&Status>| first_boot_due(busy, status, &pending, "2026.12.0");
            assert!(due(Some(false), Some(&waiting)));
            assert!(!due(Some(true), Some(&waiting)));
            assert!(!due(None, Some(&waiting)));
            assert!(!due(Some(false), None));
            assert!(!due(Some(false), Some(&Status { valid: false, ..waiting.clone() })));
            assert!(!due(Some(false), Some(&Status { booted: None, ..waiting.clone() })));
            for other in [status("A", "good", "trial"), status("A", "good", "installing"), status("B", "trial", "good"), status("B", "good", "bad")] {
                assert!(!due(Some(false), Some(&other)), "{other:?}");
            }
        }
    }

    fn offer(version: &str) -> Offer {
        Offer {
            version: version.into(),
            min_version: None,
            bundle: "wallview.raucb".into(),
            size: 1,
            sha256: "0".repeat(64),
            title: String::new(),
            release_url: "https://example.com/release".into(),
            notes: "Notes.".into(),
        }
    }

    #[test]
    fn settings_fall_back_to_the_variant_defaults() {
        assert_eq!(Settings::parse("", true), Settings { channel: Channel::Dev, source: DEFAULT_SOURCE.into(), automatic: true });
        assert_eq!(Settings::parse("channel=dev\n", false).channel, Channel::Stable);
        let stored = Settings { channel: Channel::Beta, source: "http://192.0.2.10:8080".into(), automatic: false };
        assert_eq!(Settings::parse(&stored.format(), false), stored);
        assert_eq!(Settings::parse("source=http://nas.local\n", false).source, DEFAULT_SOURCE);
    }

    #[test]
    fn the_entity_reports_the_running_version_unless_an_update_is_offered() {
        let quiet = compose(Some("2026.12.0"), None, None, Channel::Stable, None);
        assert_eq!((quiet.current.as_str(), quiet.latest.as_str(), quiet.title.as_str()), ("2026.12.0", "2026.12.0", "WallView OS"));
        let offered = compose(Some("2026.12.0"), Some(&offer("2026.12.1")), None, Channel::Stable, None);
        assert_eq!(offered.latest, "2026.12.1");
        assert_eq!(offered.title, "WallView OS 2026.12.1");
        assert_eq!(offered.summary, "Notes.");
        assert_eq!(offered.url, "https://example.com/release");
        let current = compose(Some("2026.12.1"), Some(&offer("2026.12.1")), None, Channel::Stable, None);
        assert_eq!((current.latest.as_str(), current.summary.as_str()), ("2026.12.1", "Notes."));
        let held = Hold { version: "2026.12.1".into(), reason: "it failed its trial on this panel".into() };
        let refused = compose(Some("2026.12.0"), Some(&offer("2026.12.1")), Some(&held), Channel::Stable, None);
        assert_eq!(refused.latest, "2026.12.0");
        assert!(refused.summary.contains("held"));
        assert_eq!(refused.url, "");
        let unknown = compose(None, Some(&offer("2026.12.1")), None, Channel::Stable, None);
        assert_eq!((unknown.current.as_str(), unknown.latest.as_str()), ("unknown", "unknown"));
    }

    #[test]
    fn a_panel_not_started_from_an_ab_slot_is_offered_nothing() {
        let legacy = compose(Some("2026.12.0"), Some(&offer("2026.12.1")), None, Channel::Stable, Some(false));
        assert_eq!((legacy.current.as_str(), legacy.latest.as_str(), legacy.url.as_str()), ("2026.12.0", "2026.12.0", ""));
        assert!(legacy.summary.contains("A/B"));
        let ab = compose(Some("2026.12.0"), Some(&offer("2026.12.1")), None, Channel::Stable, Some(true));
        assert_eq!(ab.latest, "2026.12.1");
        let unread = compose(Some("2026.12.0"), Some(&offer("2026.12.1")), None, Channel::Stable, None);
        assert_eq!(unread.latest, "2026.12.1");
    }

    #[test]
    fn jitter_stays_around_the_interval() {
        for _ in 0..100 {
            let interval = jittered(CHECK_INTERVAL, CHECK_JITTER);
            assert!(interval >= CHECK_INTERVAL - CHECK_JITTER && interval <= CHECK_INTERVAL + CHECK_JITTER);
        }
    }
}
