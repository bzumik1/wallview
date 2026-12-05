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
}

#[derive(Default)]
struct GpuPoll {
    features: Option<bool>,
    process: Option<bool>,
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
    software_polls: u32,
    reload_at: Option<Instant>,
    hang_deadline: Option<Instant>,
}

impl Monitor {
    pub fn new(url: &DashboardUrl, enforce_gpu: bool, now: Instant) -> Self {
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
            software_polls: 0,
            reload_at: None,
            hang_deadline: None,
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

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    pub fn next_deadline(&self) -> Instant {
        let mut deadline = self.next_gpu;
        if !self.ping_pending {
            deadline = deadline.min(self.next_ping);
        }
        for at in [self.reload_at, self.hang_deadline].into_iter().flatten() {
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
        self.loaded && !self.dialog && self.session.is_some() && self.reload_at.is_none()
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
                self.gpu_evaluate();
            }
            Purpose::GpuProcesses => {
                self.gpu.process = Some(!failed && has_gpu_process(result));
                self.gpu_evaluate();
            }
            Purpose::Attach if failed => self.effects.push(Effect::Restart("the kiosk page cannot be attached")),
            Purpose::Navigate if failed => {
                self.navigating = false;
                self.effects.push(Effect::Restart("the kiosk page cannot be navigated"));
            }
            Purpose::Discover if failed => self.effects.push(Effect::Restart("target discovery failed")),
            Purpose::Attach | Purpose::Navigate | Purpose::Discover | Purpose::Enable | Purpose::Close | Purpose::Dialog => {}
        }
    }

    fn gpu_evaluate(&mut self) {
        let (Some(features), Some(process)) = (self.gpu.features, self.gpu.process) else { return };
        self.gpu = GpuPoll::default();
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
                let error = frame["unreachableUrl"].as_str().is_some_and(|url| !url.is_empty());
                let page = if error { PageClass::Error } else { self.classify(frame["url"].as_str().unwrap_or("")) };
                self.set_page(page);
            }
            "Page.navigatedWithinDocument" => {
                if params["frameId"].as_str().is_some() && params["frameId"].as_str() == self.main_frame.as_deref() && self.page != PageClass::Error {
                    let page = self.classify(params["url"].as_str().unwrap_or(""));
                    self.set_page(page);
                }
            }
            "Page.loadEventFired" => {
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

    fn classify(&self, url: &str) -> PageClass {
        let Some((origin, path)) = split_url(url) else { return PageClass::Other };
        if origin != self.origin {
            return PageClass::Other;
        }
        if under(path, "/auth/authorize") {
            PageClass::Login
        } else if under(path, "/api/wallview/pair") {
            PageClass::Pair
        } else {
            PageClass::Dashboard
        }
    }

    pub fn tick(&mut self, now: Instant) {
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

fn is_devtools(info: &Value) -> bool {
    info["url"].as_str().is_some_and(|url| url.starts_with("devtools://"))
}

fn hardware_features(result: &Value) -> bool {
    let features = &result["gpu"]["featureStatus"];
    ["gpu_compositing", "rasterization"].iter().all(|name| features[name].as_str().is_some_and(|value| value.starts_with("enabled")))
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
