use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::url::DashboardUrl;

pub const PING_INTERVAL: Duration = Duration::from_secs(10);
pub const PROBE_INTERVAL: Duration = Duration::from_secs(10);
pub const PROBE_MISSES: u32 = 3;
pub const GPU_INTERVAL: Duration = Duration::from_secs(30);
pub const GPU_SOFTWARE_POLLS: u32 = 2;
pub const CRASH_RELOAD_DELAY: Duration = Duration::from_secs(2);
pub const HANG_RECOVERY: Duration = Duration::from_secs(10);
pub const INCIDENT_INTERVAL: Duration = Duration::from_secs(600);
pub const READY_BACKOFF: [Duration; 4] = [Duration::from_secs(60), Duration::from_secs(120), Duration::from_secs(300), Duration::from_secs(600)];
pub const COVER_WAIT: Duration = Duration::from_secs(10);
pub const GUARD_DELAY: Duration = Duration::from_secs(10);
pub const GUARD_BACKOFF: [Duration; 3] = [Duration::from_secs(120), Duration::from_secs(300), Duration::from_secs(600)];
pub const GUARD_FAILURES: usize = 3;
pub const GUARD_WINDOW: Duration = Duration::from_secs(300);
pub const FRESH_AFTER_MISSES: u32 = 3;
pub const RESUME_WAIT: Duration = Duration::from_secs(10);
const READY_FRAGMENT: &str = "wallview-ready";
const WALLVIEW_PATH: &str = "/wallview";
const AUTHORIZE_PATH: &str = "/auth/authorize";
const PAIR_PATH: &str = "/api/wallview/pair";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageClass {
    Starting,
    Dashboard,
    Login,
    Pair,
    Error,
    Other,
}

impl PageClass {
    pub fn name(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Dashboard => "dashboard",
            Self::Login => "login",
            Self::Pair => "pair",
            Self::Error => "error",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compositing {
    Unknown,
    Hardware,
    Software,
}

impl Compositing {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Hardware => "hardware",
            Self::Software => "software",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Send(Value),
    Heartbeat,
    StatusChanged,
    KillRenderers,
    Restart(&'static str),
    Incident(&'static str),
    Log(String),
    Agent(String),
    Loaded,
    Crashed,
    FreshProfile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    Discover,
    Attach,
    Enable,
    Close,
    Ping,
    Probe,
    GpuInfo,
    GpuProcesses,
    Navigate,
    Dialog,
    AgentPing(u64),
}

#[derive(Default)]
struct GpuPoll {
    features: Option<bool>,
    process: Option<bool>,
    info: String,
    processes: String,
}

#[derive(Default)]
pub struct Incidents {
    last: HashMap<&'static str, Instant>,
}

impl Incidents {
    pub fn due(&mut self, detail: &'static str, now: Instant) -> bool {
        if self.last.get(detail).is_some_and(|last| now < *last + INCIDENT_INTERVAL) {
            return false;
        }
        self.last.insert(detail, now);
        true
    }
}

pub struct Monitor {
    start_url: String,
    origin: String,
    enforce_gpu: bool,
    next_id: u64,
    pending: HashMap<u64, Purpose>,
    effects: Vec<Effect>,
    kiosk_target: Option<String>,
    session: Option<String>,
    main_frame: Option<String>,
    page: PageClass,
    compositing: Compositing,
    loaded: bool,
    dialog: bool,
    navigating: bool,
    ping_pending: bool,
    next_ping: Instant,
    probe: Option<(u64, Instant)>,
    probe_misses: u32,
    next_probe: Instant,
    next_gpu: Instant,
    gpu: GpuPoll,
    gpu_logged: String,
    software_polls: u32,
    reload_at: Option<Instant>,
    hang_deadline: Option<Instant>,
    dashboard_url: String,
    dashboard_path: String,
    wallview: bool,
    fresh_allowed: bool,
    current_url: Option<String>,
    wire: Option<(&'static str, String)>,
    mark: bool,
    ready: bool,
    ever_loaded: bool,
    document_loaded: bool,
    started_navigating_seen: bool,
    cover: Option<Instant>,
    episode: Option<Instant>,
    episode_reported: bool,
    misses: u32,
    outside_since: Option<Instant>,
    guard_pending: Option<Instant>,
    guard_failed: Vec<Instant>,
    guard_level: usize,
    guard_reported: bool,
    paused: bool,
    dashboard_since: Option<Instant>,
}

impl Monitor {
    pub fn new(url: &DashboardUrl, enforce_gpu: bool, now: Instant) -> Self {
        let dashboard_url = without_fragment(url.as_str()).to_string();
        let dashboard_path = split_url(&dashboard_url).map_or_else(|| "/".to_string(), |(_, path)| trim_path(path).to_string());
        let wallview = under(&dashboard_path, WALLVIEW_PATH);
        let mut monitor = Self {
            start_url: url.as_str().to_string(),
            origin: normalize_origin(&url.origin()),
            enforce_gpu,
            next_id: 1,
            pending: HashMap::new(),
            effects: Vec::new(),
            kiosk_target: None,
            session: None,
            main_frame: None,
            page: PageClass::Starting,
            compositing: Compositing::Unknown,
            loaded: false,
            dialog: false,
            navigating: false,
            ping_pending: false,
            next_ping: now,
            probe: None,
            probe_misses: 0,
            next_probe: now,
            next_gpu: now + GPU_INTERVAL,
            gpu: GpuPoll::default(),
            gpu_logged: String::new(),
            software_polls: 0,
            reload_at: None,
            hang_deadline: None,
            dashboard_url,
            dashboard_path,
            wallview,
            fresh_allowed: false,
            current_url: None,
            wire: None,
            mark: false,
            ready: false,
            ever_loaded: false,
            document_loaded: false,
            started_navigating_seen: false,
            cover: None,
            episode: None,
            episode_reported: false,
            misses: 0,
            outside_since: None,
            guard_pending: None,
            guard_failed: Vec::new(),
            guard_level: 0,
            guard_reported: false,
            paused: false,
            dashboard_since: None,
        };
        monitor.command(Purpose::Discover, "Target.setDiscoverTargets", json!({"discover": true}), false);
        monitor
    }

    pub fn page(&self) -> PageClass {
        self.page
    }

    pub fn compositing(&self) -> Compositing {
        self.compositing
    }

    pub fn allow_fresh_profile(&mut self, allowed: bool) {
        self.fresh_allowed = allowed;
    }

    pub fn ever_loaded(&self) -> bool {
        self.ever_loaded
    }

    pub fn document_loaded(&self) -> bool {
        self.document_loaded
    }

    pub fn dashboard_since(&self) -> Option<Instant> {
        self.dashboard_since
    }

    pub fn hello(&self) -> String {
        match &self.wire {
            Some((class, origin)) => format!("hello chromium {class} {origin}"),
            None => "hello chromium".into(),
        }
    }

    pub fn navigate(&mut self, url: &str) -> bool {
        if self.paused || self.session.is_none() {
            return false;
        }
        self.navigating = true;
        self.command(Purpose::Navigate, "Page.navigate", json!({"url": url}), true);
        true
    }

    pub fn reload(&mut self) -> bool {
        let url = self.current_url.clone().filter(|url| split_url(url).is_some()).unwrap_or_else(|| self.dashboard_url.clone());
        self.navigate(&url)
    }

    pub fn agent_ping(&mut self, id: u64) {
        if !self.paused {
            self.command(Purpose::AgentPing(id), "Browser.getVersion", json!({}), false);
        }
    }

    pub fn pause(&mut self) {
        self.paused = true;
        if let Some((id, _)) = self.probe.take() {
            self.pending.remove(&id);
        }
    }

    pub fn resume(&mut self, now: Instant) {
        if !self.paused {
            return;
        }
        self.paused = false;
        self.probe_misses = 0;
        self.next_probe = now + RESUME_WAIT;
        self.next_gpu = now + RESUME_WAIT;
        self.software_polls = 0;
        self.ping_pending = false;
        self.next_ping = now;
        if self.episode.is_some() {
            self.episode = Some(now + self.ready_backoff());
        }
        if self.cover.is_some() {
            self.cover = Some(now + COVER_WAIT);
        }
        self.outside_since = self.outside_since.map(|_| now);
        self.guard_pending = self.guard_pending.map(|_| now);
    }

    fn agent(&mut self, line: String) {
        self.effects.push(Effect::Agent(line));
    }

    fn ready_backoff(&self) -> Duration {
        READY_BACKOFF[(self.misses as usize).min(READY_BACKOFF.len() - 1)]
    }

    fn guard_delay(&self) -> Duration {
        match self.guard_level {
            0 => GUARD_DELAY,
            level => GUARD_BACKOFF[(level - 1).min(GUARD_BACKOFF.len() - 1)],
        }
    }

    fn in_dashboard(&self, url: &str) -> bool {
        split_url(url).is_some_and(|(origin, path)| origin == self.origin && under(path, &self.dashboard_path))
    }

    fn update_outside(&mut self, now: Instant) {
        let outside = self.wallview
            && matches!(self.page, PageClass::Dashboard | PageClass::Other)
            && self.current_url.as_deref().is_some_and(|url| !self.in_dashboard(url));
        match (outside, self.outside_since) {
            (true, None) => self.outside_since = Some(now),
            (false, Some(_)) => self.outside_since = None,
            _ => {}
        }
    }

    fn became_ready(&mut self, now: Instant) {
        self.ready = true;
        self.cover = None;
        self.episode = None;
        self.episode_reported = false;
        self.misses = 0;
        self.guard_pending = None;
        self.guard_failed.clear();
        self.guard_level = 0;
        self.guard_reported = false;
        self.dashboard_since.get_or_insert(now);
        self.log("dashboard ready");
        self.agent("dashboard-ready".into());
    }

    fn navigation_started(&mut self, now: Instant) {
        if !self.wallview {
            return;
        }
        self.agent("navigation-started".into());
        if self.ready {
            self.cover = Some(now + COVER_WAIT);
        } else if self.episode.is_none() {
            self.episode = Some(now + self.ready_backoff());
        }
    }

    fn miss(&mut self, now: Instant) {
        self.misses += 1;
        self.log(format!("dashboard ready signal missed ({})", self.misses));
        if !self.episode_reported {
            self.episode_reported = true;
            self.effects.push(Effect::Incident("dashboard ready signal missed"));
        }
        self.episode = Some(now + self.ready_backoff());
        if self.misses == FRESH_AFTER_MISSES && self.fresh_allowed {
            self.fresh_allowed = false;
            self.effects.push(Effect::FreshProfile);
            return;
        }
        if self.dialog {
            self.command(Purpose::Dialog, "Page.handleJavaScriptDialog", json!({"accept": true}), true);
        }
        let url = self.dashboard_url.clone();
        self.navigate(&url);
    }

    fn guard_return(&mut self, now: Instant) {
        if let Some(at) = self.guard_pending.take() {
            self.guard_failed.push(at);
        }
        if self.guard_level > 0 {
            self.guard_level += 1;
        }
        self.guard_problem(now);
        if !self.guard_reported {
            self.guard_reported = true;
            self.effects.push(Effect::Incident("URL guard returned to the dashboard"));
        }
        self.log("outside the dashboard path, returning");
        self.guard_pending = Some(now);
        self.outside_since = Some(now);
        let url = self.dashboard_url.clone();
        self.navigate(&url);
    }

    fn guard_problem(&mut self, now: Instant) {
        self.guard_failed.retain(|at| now.saturating_duration_since(*at) < GUARD_WINDOW);
        if self.guard_level == 0 && self.guard_failed.len() >= GUARD_FAILURES {
            self.guard_level = 1;
            self.log("the dashboard does not stay on its path, the URL guard backs off");
        }
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    pub fn next_deadline(&self) -> Instant {
        let mut deadline = self.next_gpu;
        if !self.ping_pending {
            deadline = deadline.min(self.next_ping);
        }
        if self.paused {
            return deadline;
        }
        let guard = self.outside_since.map(|since| since + self.guard_delay());
        let pending = self.guard_pending.map(|at| at + READY_BACKOFF[0]);
        for at in [self.reload_at, self.hang_deadline, self.cover, self.episode, guard, pending].into_iter().flatten() {
            deadline = deadline.min(at);
        }
        if self.probing() {
            deadline = deadline.min(match self.probe {
                Some((_, sent)) => sent + PROBE_INTERVAL,
                None => self.next_probe,
            });
        }
        deadline
    }

    fn probing(&self) -> bool {
        !self.paused && self.loaded && !self.dialog && self.session.is_some() && self.reload_at.is_none()
    }

    fn command(&mut self, purpose: Purpose, method: &str, params: Value, on_session: bool) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut message = json!({"id": id, "method": method, "params": params});
        if on_session {
            if let Some(session) = &self.session {
                message["sessionId"] = json!(session);
            }
        }
        self.pending.insert(id, purpose);
        self.effects.push(Effect::Send(message));
        id
    }

    fn log(&mut self, message: impl Into<String>) {
        self.effects.push(Effect::Log(message.into()));
    }

    fn set_page(&mut self, page: PageClass) {
        if self.page != page {
            self.page = page;
            self.log(format!("page {}", page.name()));
            self.effects.push(Effect::StatusChanged);
        }
    }

    fn set_compositing(&mut self, compositing: Compositing) {
        if self.compositing != compositing {
            self.compositing = compositing;
            self.log(format!("compositing {}", compositing.name()));
            self.effects.push(Effect::StatusChanged);
            if compositing == Compositing::Software {
                self.agent("gpu-software".into());
            }
        }
    }

    pub fn message(&mut self, message: &Value, now: Instant) {
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            if let Some(purpose) = self.pending.remove(&id) {
                self.reply(purpose, id, message, now);
            }
            return;
        }
        let Some(method) = message.get("method").and_then(Value::as_str) else { return };
        let params = message.get("params").unwrap_or(&Value::Null);
        let session = message.get("sessionId").and_then(Value::as_str);
        if session.is_some() {
            if session == self.session.as_deref() {
                self.page_event(method, params, now);
            }
            return;
        }
        match method {
            "Target.targetCreated" => self.target_created(&params["targetInfo"]),
            "Target.targetInfoChanged" => self.target_changed(&params["targetInfo"]),
            "Target.attachedToTarget" => self.attached(params),
            "Target.detachedFromTarget" => self.detached(params),
            "Target.targetCrashed" => self.crashed(params, now),
            "Target.targetDestroyed" => self.destroyed(params),
            _ => {}
        }
    }

    fn reply(&mut self, purpose: Purpose, id: u64, message: &Value, now: Instant) {
        let failed = message.get("error").is_some();
        let result = message.get("result").unwrap_or(&Value::Null);
        match purpose {
            Purpose::Ping => {
                self.ping_pending = false;
                self.next_ping = now + PING_INTERVAL;
                self.effects.push(Effect::Heartbeat);
            }
            Purpose::Probe => {
                self.probe_misses = 0;
                if self.probe.is_some_and(|(sent, _)| sent == id) {
                    self.probe = None;
                }
            }
            Purpose::GpuInfo => {
                self.gpu.features = Some(!failed && hardware_features(result));
                self.gpu.info = gpu_summary(result);
                self.gpu_evaluate();
            }
            Purpose::GpuProcesses => {
                self.gpu.process = Some(!failed && has_gpu_process(result));
                self.gpu.processes = process_types(result);
                self.gpu_evaluate();
            }
            Purpose::Attach if failed => self.effects.push(Effect::Restart("the kiosk page cannot be attached")),
            Purpose::Navigate if failed => {
                self.navigating = false;
                self.effects.push(Effect::Restart("the kiosk page cannot be navigated"));
            }
            Purpose::Discover if failed => self.effects.push(Effect::Restart("target discovery failed")),
            Purpose::AgentPing(agent_id) => {
                if !failed {
                    self.agent(format!("pong {agent_id}"));
                }
            }
            Purpose::Attach | Purpose::Navigate | Purpose::Discover | Purpose::Enable | Purpose::Close | Purpose::Dialog => {}
        }
    }

    fn gpu_evaluate(&mut self) {
        let (Some(features), Some(process)) = (self.gpu.features, self.gpu.process) else { return };
        let summary = format!("gpu {} processes {}", self.gpu.info, self.gpu.processes);
        self.gpu = GpuPoll::default();
        if summary != self.gpu_logged {
            self.gpu_logged = summary.clone();
            self.log(summary);
        }
        if features && process {
            self.software_polls = 0;
            self.set_compositing(Compositing::Hardware);
            return;
        }
        self.set_compositing(Compositing::Software);
        if !self.enforce_gpu {
            return;
        }
        self.software_polls += 1;
        if self.software_polls >= GPU_SOFTWARE_POLLS {
            self.software_polls = 0;
            self.effects.push(Effect::Incident("software compositing, browser restarted"));
            self.effects.push(Effect::Restart("compositing or rasterization is not on the GPU"));
        }
    }

    fn target_created(&mut self, info: &Value) {
        let Some(target) = info["targetId"].as_str().map(String::from) else { return };
        if is_devtools(info) {
            self.close(target, "a DevTools target");
            return;
        }
        let page = info["type"].as_str() == Some("page") && info["subtype"].as_str().is_none_or(str::is_empty);
        if !page {
            return;
        }
        match &self.kiosk_target {
            None => {
                self.kiosk_target = Some(target.clone());
                self.command(Purpose::Attach, "Target.attachToTarget", json!({"targetId": target, "flatten": true}), false);
            }
            Some(kiosk) if *kiosk != target => self.close(target, "a new window"),
            Some(_) => {}
        }
    }

    fn target_changed(&mut self, info: &Value) {
        let Some(target) = info["targetId"].as_str().map(String::from) else { return };
        if is_devtools(info) && self.kiosk_target.as_deref() != Some(target.as_str()) {
            self.close(target, "a DevTools target");
        }
    }

    fn close(&mut self, target: String, what: &str) {
        self.log(format!("closing {what}"));
        self.command(Purpose::Close, "Target.closeTarget", json!({"targetId": target}), false);
    }

    fn attached(&mut self, params: &Value) {
        let target = params["targetInfo"]["targetId"].as_str();
        if target.is_none() || target != self.kiosk_target.as_deref() {
            return;
        }
        let Some(session) = params["sessionId"].as_str() else { return };
        self.session = Some(session.to_string());
        self.command(Purpose::Enable, "Page.enable", json!({}), true);
    }

    fn detached(&mut self, params: &Value) {
        if params["sessionId"].as_str().is_none() || params["sessionId"].as_str() != self.session.as_deref() {
            return;
        }
        self.session = None;
        self.probe = None;
        if let Some(target) = self.kiosk_target.clone() {
            self.command(Purpose::Attach, "Target.attachToTarget", json!({"targetId": target, "flatten": true}), false);
        }
    }

    fn crashed(&mut self, params: &Value, now: Instant) {
        if params["targetId"].as_str().is_none() || params["targetId"].as_str() != self.kiosk_target.as_deref() {
            return;
        }
        self.log("the kiosk page crashed, reloading");
        self.effects.push(Effect::Incident("crash reload"));
        self.effects.push(Effect::Crashed);
        self.agent("crashed".into());
        self.ready = false;
        self.document_loaded = false;
        self.cover = None;
        self.dashboard_since = None;
        self.set_page(PageClass::Starting);
        self.hang_deadline = None;
        self.loaded = false;
        self.dialog = false;
        self.probe = None;
        self.probe_misses = 0;
        self.reload_at = Some(now + CRASH_RELOAD_DELAY);
    }

    fn destroyed(&mut self, params: &Value) {
        if params["targetId"].as_str().is_some() && params["targetId"].as_str() == self.kiosk_target.as_deref() {
            self.effects.push(Effect::Restart("the kiosk page was closed"));
        }
    }

    fn page_event(&mut self, method: &str, params: &Value, now: Instant) {
        match method {
            "Page.frameNavigated" => {
                let frame = &params["frame"];
                if frame.get("parentId").and_then(Value::as_str).is_some() {
                    return;
                }
                self.main_frame = frame["id"].as_str().map(String::from);
                self.navigating = false;
                let url = frame["url"].as_str().unwrap_or("");
                let unreachable = frame["unreachableUrl"].as_str().filter(|url| !url.is_empty());
                let page = if unreachable.is_some() { PageClass::Error } else { self.classify(url) };
                self.committed(url, unreachable, page, now);
            }
            "Page.navigatedWithinDocument" => {
                if params["frameId"].as_str().is_some() && params["frameId"].as_str() == self.main_frame.as_deref() && self.page != PageClass::Error {
                    let url = params["url"].as_str().unwrap_or("");
                    self.within_document(url, now);
                }
            }
            "Page.frameStartedNavigating" => {
                if self.is_main_frame(params["frameId"].as_str()) {
                    self.started_navigating_seen = true;
                    let kind = params["navigationType"].as_str().unwrap_or("");
                    if !kind.to_ascii_lowercase().contains("samedocument") {
                        self.navigation_started(now);
                    }
                }
            }
            "Page.frameStartedLoading" => {
                if !self.started_navigating_seen && self.is_main_frame(params["frameId"].as_str()) {
                    self.navigation_started(now);
                }
            }
            "Page.loadEventFired" => {
                self.document_loaded = true;
                self.effects.push(Effect::StatusChanged);
                if let Some((class, origin)) = self.wire.clone() {
                    self.agent(format!("page-loaded {class} {origin}"));
                }
                if !self.ever_loaded {
                    self.ever_loaded = true;
                    self.effects.push(Effect::Loaded);
                }
                if !self.wallview && self.page == PageClass::Dashboard {
                    self.dashboard_since.get_or_insert(now);
                }
                if !self.loaded {
                    self.loaded = true;
                    self.probe_misses = 0;
                    self.next_probe = now + PROBE_INTERVAL;
                }
            }
            "Page.javascriptDialogOpening" => {
                self.dialog = true;
                self.probe = None;
                self.probe_misses = 0;
                if self.navigating && params["type"].as_str() == Some("beforeunload") {
                    self.command(Purpose::Dialog, "Page.handleJavaScriptDialog", json!({"accept": true}), true);
                }
            }
            "Page.javascriptDialogClosed" => {
                self.dialog = false;
                self.next_probe = now + PROBE_INTERVAL;
            }
            _ => {}
        }
    }

    fn is_main_frame(&self, frame: Option<&str>) -> bool {
        frame.is_some() && (self.main_frame.is_none() || frame == self.main_frame.as_deref())
    }

    fn committed(&mut self, url: &str, unreachable: Option<&str>, page: PageClass, now: Instant) {
        self.cover = None;
        self.ready = false;
        self.document_loaded = false;
        self.mark = has_ready_mark(url);
        self.current_url = Some(without_fragment(url).to_string());
        let wire = wire_class(url, unreachable);
        if wire.0 == "authorize" && wire.1 != "-" {
            self.agent(format!("authorize-seen {}", wire.1));
        }
        self.wire = Some(wire);
        self.effects.push(Effect::StatusChanged);
        self.set_page(page);
        if page != PageClass::Dashboard {
            self.dashboard_since = None;
        }
        if self.wallview {
            match page {
                PageClass::Dashboard if unreachable.is_none() && self.in_dashboard(url) => {
                    if self.episode.is_none() {
                        self.episode = Some(now + self.ready_backoff());
                    }
                }
                PageClass::Dashboard => {}
                _ => {
                    self.episode = None;
                    self.episode_reported = false;
                }
            }
            self.update_outside(now);
        }
    }

    fn within_document(&mut self, url: &str, now: Instant) {
        let had_mark = self.mark;
        self.mark = has_ready_mark(url);
        self.current_url = Some(without_fragment(url).to_string());
        let page = self.classify(url);
        self.set_page(page);
        if page != PageClass::Dashboard {
            self.dashboard_since = None;
        }
        if self.wallview {
            if self.mark && !had_mark && self.in_dashboard(url) {
                self.became_ready(now);
            }
            self.update_outside(now);
        }
    }

    fn classify(&self, url: &str) -> PageClass {
        let Some((origin, path)) = split_url(url) else { return PageClass::Other };
        if origin != self.origin {
            return PageClass::Other;
        }
        if under(path, AUTHORIZE_PATH) {
            PageClass::Login
        } else if under(path, PAIR_PATH) {
            PageClass::Pair
        } else {
            PageClass::Dashboard
        }
    }

    pub fn tick(&mut self, now: Instant) {
        if self.paused {
            return;
        }
        self.tick_dashboard(now);
        if !self.ping_pending && now >= self.next_ping {
            self.ping_pending = true;
            self.command(Purpose::Ping, "Browser.getVersion", json!({}), false);
        }
        if self.reload_at.is_some_and(|at| now >= at) {
            self.reload_at = None;
            if self.session.is_some() {
                self.navigating = true;
                let url = self.start_url.clone();
                self.command(Purpose::Navigate, "Page.navigate", json!({"url": url}), true);
            } else {
                self.effects.push(Effect::Restart("the crashed kiosk page has no session"));
            }
        }
        if self.hang_deadline.is_some_and(|at| now >= at) {
            self.hang_deadline = None;
            self.effects.push(Effect::Restart("the kiosk page did not recover from the hang kill"));
        }
        if self.probing() {
            if let Some((id, sent)) = self.probe {
                if now >= sent + PROBE_INTERVAL {
                    self.pending.remove(&id);
                    self.probe = None;
                    self.probe_misses += 1;
                    self.log(format!("hang probe miss {}", self.probe_misses));
                    if self.probe_misses >= PROBE_MISSES {
                        self.probe_misses = 0;
                        self.loaded = false;
                        self.hang_deadline = Some(now + HANG_RECOVERY);
                        self.effects.push(Effect::Incident("hang kill"));
                        self.effects.push(Effect::KillRenderers);
                    }
                }
            }
            if self.probing() && self.probe.is_none() && (now >= self.next_probe || self.probe_misses > 0) {
                let id = self.command(Purpose::Probe, "Page.getLayoutMetrics", json!({}), true);
                self.probe = Some((id, now));
                self.next_probe = now + PROBE_INTERVAL;
            }
        }
        if now >= self.next_gpu {
            self.next_gpu = now + GPU_INTERVAL;
            self.gpu = GpuPoll::default();
            self.pending.retain(|_, purpose| !matches!(purpose, Purpose::GpuInfo | Purpose::GpuProcesses));
            self.command(Purpose::GpuInfo, "SystemInfo.getInfo", json!({}), false);
            self.command(Purpose::GpuProcesses, "SystemInfo.getProcessInfo", json!({}), false);
        }
    }
}

impl Monitor {
    fn tick_dashboard(&mut self, now: Instant) {
        if self.cover.is_some_and(|at| now >= at) {
            self.cover = None;
            if self.ready {
                self.log("the navigation did not commit, the cover drops");
                self.agent("dashboard-ready".into());
            }
        }
        if let Some(at) = self.guard_pending.filter(|at| now >= *at + READY_BACKOFF[0]) {
            self.guard_pending = None;
            self.guard_failed.push(at);
            self.guard_problem(now);
        }
        let recovering = self.probe_misses > 0 || self.hang_deadline.is_some() || self.reload_at.is_some() || self.session.is_none();
        if self.episode.is_some_and(|at| now >= at) && !recovering {
            self.miss(now);
        }
        if self.outside_since.is_some_and(|since| now >= since + self.guard_delay()) && !recovering {
            self.guard_return(now);
        }
    }
}

pub fn trim_path(path: &str) -> &str {
    match path.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    }
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or("")
}

fn has_ready_mark(url: &str) -> bool {
    url.split_once('#').is_some_and(|(_, fragment)| fragment == READY_FRAGMENT)
}

pub fn wire_class(url: &str, unreachable: Option<&str>) -> (&'static str, String) {
    if let Some(failed) = unreachable {
        return ("error", split_url(failed).map_or_else(|| "-".to_string(), |(origin, _)| origin));
    }
    match split_url(url) {
        None => ("local", "-".into()),
        Some((origin, path)) if under(path, AUTHORIZE_PATH) => ("authorize", origin),
        Some((origin, path)) if under(path, PAIR_PATH) => ("hand-over", origin),
        Some((origin, _)) => ("dashboard", origin),
    }
}

fn is_devtools(info: &Value) -> bool {
    info["url"].as_str().is_some_and(|url| url.starts_with("devtools://"))
}

fn hardware_features(result: &Value) -> bool {
    let features = &result["gpu"]["featureStatus"];
    ["gpu_compositing", "rasterization"].iter().all(|name| features[name].as_str().is_some_and(|value| value.starts_with("enabled")))
}

fn printable(value: &Value) -> String {
    value.as_str().unwrap_or("-").chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(100).collect()
}

fn gpu_summary(result: &Value) -> String {
    let gpu = &result["gpu"];
    let renderer = gpu["auxAttributes"].as_object().and_then(|attributes| attributes.iter().find(|(key, _)| key.to_ascii_lowercase().contains("glrenderer") || key.to_ascii_lowercase().contains("gl_renderer")).map(|(_, value)| printable(value))).unwrap_or_else(|| "-".into());
    let device = printable(&gpu["devices"][0]["deviceString"]);
    let status = |name: &str| printable(&gpu["featureStatus"][name]);
    format!("renderer \"{renderer}\" device \"{device}\" gpu_compositing {} rasterization {}", status("gpu_compositing"), status("rasterization"))
}

fn process_types(result: &Value) -> String {
    let mut types: Vec<String> = result["processInfo"].as_array().map(|processes| processes.iter().map(|process| printable(&process["type"])).collect()).unwrap_or_default();
    types.sort();
    types.dedup();
    if types.is_empty() { "-".into() } else { types.join(",") }
}

fn has_gpu_process(result: &Value) -> bool {
    result["processInfo"].as_array().is_some_and(|processes| processes.iter().any(|process| process["type"].as_str() == Some("GPU")))
}

fn under(path: &str, prefix: &str) -> bool {
    path == prefix || path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
}

fn normalize_origin(origin: &str) -> String {
    let lower = origin.to_ascii_lowercase();
    lower.strip_suffix(":80").filter(|_| lower.starts_with("http://")).or_else(|| lower.strip_suffix(":443").filter(|_| lower.starts_with("https://"))).unwrap_or(&lower).to_string()
}

fn split_url(url: &str) -> Option<(String, &str)> {
    let url = url.split(['#', '?']).next().unwrap_or("");
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.contains('@') || authority.is_empty() {
        return None;
    }
    let path = if end < rest.len() { &rest[end..] } else { "/" };
    Some((normalize_origin(&format!("{scheme}://{authority}")), path))
}

#[cfg(test)]
mod tests;
