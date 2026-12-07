use super::*;

struct Peer {
    monitor: Monitor,
    now: Instant,
    sent: Vec<Value>,
    effects: Vec<Effect>,
}

impl Peer {
    fn new(url: &str, enforce_gpu: bool) -> Self {
        let now = Instant::now();
        let monitor = Monitor::new(&DashboardUrl::parse(url).unwrap(), enforce_gpu, now);
        let mut peer = Self { monitor, now, sent: Vec::new(), effects: Vec::new() };
        peer.collect();
        peer
    }

    fn collect(&mut self) {
        for effect in self.monitor.take_effects() {
            match effect {
                Effect::Send(message) => self.sent.push(message),
                other => self.effects.push(other),
            }
        }
    }

    fn event(&mut self, message: Value) {
        self.monitor.message(&message, self.now);
        self.collect();
    }

    fn page_event(&mut self, method: &str, params: Value) {
        self.event(json!({"method": method, "params": params, "sessionId": "S1"}));
    }

    fn advance(&mut self, seconds: u64) {
        self.now += Duration::from_secs(seconds);
        self.monitor.tick(self.now);
        self.collect();
    }

    fn take_sent(&mut self, method: &str) -> Vec<Value> {
        let (matching, rest): (Vec<Value>, Vec<Value>) = self.sent.drain(..).partition(|message| message["method"] == method);
        self.sent = rest;
        matching
    }

    fn answer(&mut self, method: &str, result: Value) {
        for request in self.take_sent(method) {
            self.event(json!({"id": request["id"], "result": result}));
        }
    }

    fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects).into_iter().filter(|effect| !matches!(effect, Effect::Log(_))).collect()
    }

    fn logs(&self) -> Vec<String> {
        self.effects.iter().filter_map(|effect| if let Effect::Log(text) = effect { Some(text.clone()) } else { None }).collect()
    }

    fn start(url: &str, enforce_gpu: bool) -> Self {
        let mut peer = Self::new(url, enforce_gpu);
        peer.answer("Target.setDiscoverTargets", json!({}));
        peer.event(json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": "T1", "type": "page", "url": "about:blank", "attached": false}}}));
        let attach = peer.take_sent("Target.attachToTarget");
        assert_eq!(attach.len(), 1);
        assert_eq!(attach[0]["params"], json!({"targetId": "T1", "flatten": true}));
        peer.event(json!({"id": attach[0]["id"], "result": {"sessionId": "S1"}}));
        peer.event(json!({"method": "Target.attachedToTarget", "params": {"sessionId": "S1", "targetInfo": {"targetId": "T1", "type": "page"}, "waitingForDebugger": false}}));
        let enable = peer.take_sent("Page.enable");
        assert_eq!(enable.len(), 1);
        assert_eq!(enable[0]["sessionId"], "S1");
        peer
    }

    fn navigated(&mut self, url: &str) {
        self.page_event("Page.frameNavigated", json!({"frame": {"id": "F1", "loaderId": "L1", "url": url, "securityOrigin": "", "mimeType": "text/html"}, "type": "Navigation"}));
    }

    fn loaded(&mut self) {
        self.page_event("Page.loadEventFired", json!({"timestamp": 1.0}));
    }
}

#[test]
fn discovery_attaches_to_the_first_page_only() {
    let mut peer = Peer::new("http://ha.example:8123/lovelace", false);
    let discover = peer.take_sent("Target.setDiscoverTargets");
    assert_eq!(discover[0]["params"], json!({"discover": true}));
    let mut peer = Peer::start("http://ha.example:8123/lovelace", false);
    peer.event(json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": "T2", "type": "page", "url": "http://ha.example:8123/other", "openerId": "T1"}}}));
    let close = peer.take_sent("Target.closeTarget");
    assert_eq!(close[0]["params"], json!({"targetId": "T2"}));
    peer.event(json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": "T3", "type": "page", "subtype": "prerender", "url": "http://ha.example:8123/"}}}));
    peer.event(json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": "T4", "type": "service_worker", "url": "http://ha.example:8123/sw.js"}}}));
    assert!(peer.take_sent("Target.closeTarget").is_empty());
    assert!(peer.take_sent("Target.attachToTarget").is_empty());
}

#[test]
fn devtools_targets_are_closed() {
    let mut peer = Peer::start("http://ha.example:8123", false);
    peer.event(json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": "D1", "type": "other", "url": "devtools://devtools/bundled/inspector.html"}}}));
    peer.event(json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": "D2", "type": "page", "url": "about:blank"}}}));
    peer.event(json!({"method": "Target.targetInfoChanged", "params": {"targetInfo": {"targetId": "D3", "type": "other", "url": "devtools://devtools/"}}}));
    let closed: Vec<Value> = peer.take_sent("Target.closeTarget").into_iter().map(|message| message["params"]["targetId"].clone()).collect();
    assert_eq!(closed, vec![json!("D1"), json!("D2"), json!("D3")]);
}

#[test]
fn page_classes_without_urls_in_logs() {
    let mut peer = Peer::start("https://ha.example:443/dashboard-wall", false);
    peer.navigated("https://ha.example/api/wallview/pair?next=x");
    assert_eq!(peer.monitor.page(), PageClass::Pair);
    peer.navigated("https://ha.example/auth/authorize?client_id=secret");
    assert_eq!(peer.monitor.page(), PageClass::Login);
    peer.navigated("https://ha.example/dashboard-wall/0");
    assert_eq!(peer.monitor.page(), PageClass::Dashboard);
    peer.page_event("Page.navigatedWithinDocument", json!({"frameId": "F1", "url": "https://elsewhere.example/#token=secret", "navigationType": "historyApi"}));
    assert_eq!(peer.monitor.page(), PageClass::Other);
    peer.page_event("Page.frameNavigated", json!({"frame": {"id": "F1", "url": "chrome-error://chromewebdata/", "unreachableUrl": "https://ha.example/#token=secret"}}));
    assert_eq!(peer.monitor.page(), PageClass::Error);
    peer.page_event("Page.frameNavigated", json!({"frame": {"id": "F2", "parentId": "F1", "url": "https://foreign.example/"}}));
    assert_eq!(peer.monitor.page(), PageClass::Error);
    peer.navigated("https://ha.example.evil/dashboard-wall");
    assert_eq!(peer.monitor.page(), PageClass::Other);
    peer.navigated("https://ha.example/auth/authorizefoo");
    assert_eq!(peer.monitor.page(), PageClass::Dashboard);
    assert!(peer.take_effects().contains(&Effect::StatusChanged));
    assert!(peer.logs().iter().all(|line| !line.contains("secret") && !line.contains("example")));
}

#[test]
fn ping_writes_the_heartbeat() {
    let mut peer = Peer::start("http://ha.example:8123", false);
    peer.advance(0);
    assert_eq!(peer.take_sent("Browser.getVersion").len(), 1);
    peer.advance(5);
    assert!(peer.take_sent("Browser.getVersion").is_empty());
    peer.now += Duration::from_secs(1);
    let pending: Vec<u64> = peer.monitor.pending.iter().filter(|(_, purpose)| **purpose == Purpose::Ping).map(|(id, _)| *id).collect();
    peer.event(json!({"id": pending[0], "result": {"product": "Chrome/156"}}));
    assert_eq!(peer.take_effects(), vec![Effect::Heartbeat]);
    peer.advance(9);
    assert!(peer.take_sent("Browser.getVersion").is_empty());
    peer.advance(1);
    assert_eq!(peer.take_sent("Browser.getVersion").len(), 1);
}

#[test]
fn crash_reloads_the_start_url_after_two_seconds() {
    let mut peer = Peer::start("http://ha.example:8123/lovelace", false);
    peer.navigated("http://ha.example:8123/lovelace/0");
    peer.loaded();
    peer.take_effects();
    peer.event(json!({"method": "Target.targetCrashed", "params": {"targetId": "T2", "status": "crashed", "errorCode": 11}}));
    assert!(peer.take_effects().is_empty());
    peer.event(json!({"method": "Target.targetCrashed", "params": {"targetId": "T1", "status": "killed", "errorCode": 9}}));
    assert_eq!(peer.take_effects(), vec![Effect::Incident("crash reload"), Effect::Crashed, Effect::Agent("crashed".into()), Effect::StatusChanged]);
    peer.advance(1);
    assert!(peer.take_sent("Page.navigate").is_empty());
    assert!(peer.take_sent("Page.getLayoutMetrics").is_empty());
    peer.advance(1);
    let navigate = peer.take_sent("Page.navigate");
    assert_eq!(navigate[0]["params"], json!({"url": "http://ha.example:8123/lovelace"}));
    assert_eq!(navigate[0]["sessionId"], "S1");
    peer.page_event("Page.javascriptDialogOpening", json!({"url": "", "message": "", "type": "beforeunload", "hasBrowserHandler": true}));
    let accept = peer.take_sent("Page.handleJavaScriptDialog");
    assert_eq!(accept[0]["params"], json!({"accept": true}));
    peer.event(json!({"id": navigate[0]["id"], "error": {"code": -32000, "message": "Cannot navigate"}}));
    assert_eq!(peer.take_effects(), vec![Effect::Restart("the kiosk page cannot be navigated")]);
}

#[test]
fn three_probe_misses_kill_the_renderers() {
    let mut peer = Peer::start("http://ha.example:8123", false);
    peer.advance(30);
    assert!(peer.take_sent("Page.getLayoutMetrics").is_empty());
    peer.loaded();
    peer.advance(10);
    let probe = peer.take_sent("Page.getLayoutMetrics");
    assert_eq!(probe.len(), 1);
    assert_eq!(probe[0]["sessionId"], "S1");
    peer.event(json!({"id": probe[0]["id"], "error": {"code": -32001, "message": "Session with given id not found."}}));
    peer.advance(10);
    assert_eq!(peer.take_sent("Page.getLayoutMetrics").len(), 1);
    peer.advance(10);
    assert_eq!(peer.take_sent("Page.getLayoutMetrics").len(), 1);
    peer.advance(10);
    let late = peer.take_sent("Page.getLayoutMetrics");
    assert_eq!(late.len(), 1);
    peer.now += Duration::from_secs(5);
    peer.event(json!({"id": late[0]["id"], "result": {}}));
    peer.advance(5);
    assert_eq!(peer.take_sent("Page.getLayoutMetrics").len(), 1);
    peer.advance(10);
    peer.advance(10);
    assert_eq!(peer.take_sent("Page.getLayoutMetrics").len(), 2);
    assert!(!peer.take_effects().contains(&Effect::KillRenderers));
    peer.advance(10);
    assert_eq!(peer.take_effects(), vec![Effect::Incident("hang kill"), Effect::KillRenderers]);
    peer.take_sent("Page.getLayoutMetrics");
    peer.advance(9);
    assert!(peer.take_sent("Page.getLayoutMetrics").is_empty());
    assert!(peer.take_effects().is_empty());
    peer.advance(1);
    assert_eq!(peer.take_effects(), vec![Effect::Restart("the kiosk page did not recover from the hang kill")]);
}

fn hang(peer: &mut Peer) {
    peer.advance(10);
    for _ in 0..3 {
        peer.take_sent("Page.getLayoutMetrics");
        peer.advance(10);
    }
}

#[test]
fn a_crash_after_the_hang_kill_reloads() {
    let mut peer = Peer::start("http://ha.example:8123", false);
    peer.navigated("http://ha.example:8123/lovelace/0");
    peer.loaded();
    peer.take_effects();
    hang(&mut peer);
    assert_eq!(peer.take_effects(), vec![Effect::Incident("hang kill"), Effect::KillRenderers]);
    peer.event(json!({"method": "Target.targetCrashed", "params": {"targetId": "T1", "status": "killed", "errorCode": 9}}));
    assert_eq!(peer.take_effects(), vec![Effect::Incident("crash reload"), Effect::Crashed, Effect::Agent("crashed".into()), Effect::StatusChanged]);
    peer.advance(2);
    assert_eq!(peer.take_sent("Page.navigate").len(), 1);
    peer.advance(30);
    assert!(peer.take_effects().is_empty());
}

#[test]
fn incidents_are_reported_once_per_interval_and_kind() {
    let mut incidents = Incidents::default();
    let now = Instant::now();
    assert!(incidents.due("crash reload", now));
    assert!(incidents.due("hang kill", now));
    assert!(!incidents.due("crash reload", now + INCIDENT_INTERVAL - Duration::from_secs(1)));
    assert!(incidents.due("crash reload", now + INCIDENT_INTERVAL));
}

#[test]
fn an_open_dialog_pauses_the_probe() {
    let mut peer = Peer::start("http://ha.example:8123", false);
    peer.loaded();
    peer.advance(10);
    assert_eq!(peer.take_sent("Page.getLayoutMetrics").len(), 1);
    peer.page_event("Page.javascriptDialogOpening", json!({"url": "", "message": "", "type": "alert", "hasBrowserHandler": false}));
    for _ in 0..6 {
        peer.advance(10);
    }
    assert!(peer.take_sent("Page.getLayoutMetrics").is_empty());
    assert!(peer.take_sent("Page.handleJavaScriptDialog").is_empty());
    assert!(!peer.take_effects().contains(&Effect::KillRenderers));
    peer.page_event("Page.javascriptDialogClosed", json!({"result": true, "userInput": ""}));
    peer.advance(5);
    assert!(peer.take_sent("Page.getLayoutMetrics").is_empty());
    peer.advance(5);
    assert_eq!(peer.take_sent("Page.getLayoutMetrics").len(), 1);
}

fn gpu_poll(peer: &mut Peer, compositing: &str, rasterization: &str, gpu_process: bool) {
    peer.advance(GPU_INTERVAL.as_secs());
    peer.answer("SystemInfo.getInfo", json!({"gpu": {"devices": [], "featureStatus": {"gpu_compositing": compositing, "rasterization": rasterization}}, "modelName": "", "modelVersion": "", "commandLine": ""}));
    let processes = if gpu_process { json!([{"type": "browser", "id": 1, "cpuTime": 0}, {"type": "GPU", "id": 2, "cpuTime": 0}]) } else { json!([{"type": "browser", "id": 1, "cpuTime": 0}]) };
    peer.answer("SystemInfo.getProcessInfo", json!({"processInfo": processes}));
}

#[test]
fn software_compositing_restarts_the_browser() {
    let mut peer = Peer::start("http://ha.example:8123", true);
    assert_eq!(peer.monitor.compositing(), Compositing::Unknown);
    gpu_poll(&mut peer, "enabled", "enabled", true);
    assert_eq!(peer.monitor.compositing(), Compositing::Hardware);
    gpu_poll(&mut peer, "enabled", "disabled_software", true);
    assert_eq!(peer.monitor.compositing(), Compositing::Software);
    assert!(!peer.take_effects().iter().any(|effect| matches!(effect, Effect::Restart(_))));
    gpu_poll(&mut peer, "enabled", "enabled", false);
    assert_eq!(peer.take_effects(), vec![Effect::Incident("software compositing, browser restarted"), Effect::Restart("compositing or rasterization is not on the GPU")]);
    gpu_poll(&mut peer, "unavailable_software", "enabled", true);
    peer.advance(GPU_INTERVAL.as_secs());
    let info = peer.take_sent("SystemInfo.getInfo");
    peer.event(json!({"id": info[0]["id"], "error": {"code": -32000, "message": "failed"}}));
    peer.answer("SystemInfo.getProcessInfo", json!({"processInfo": [{"type": "GPU", "id": 2, "cpuTime": 0}]}));
    assert!(peer.take_effects().iter().any(|effect| matches!(effect, Effect::Restart(_))));
}

#[test]
fn without_a_gpu_software_compositing_is_only_reported() {
    let mut peer = Peer::start("http://ha.example:8123", false);
    for _ in 0..4 {
        gpu_poll(&mut peer, "disabled_software", "disabled_software", true);
    }
    assert_eq!(peer.monitor.compositing(), Compositing::Software);
    assert!(!peer.take_effects().iter().any(|effect| matches!(effect, Effect::Restart(_) | Effect::Incident(_))));
}

#[test]
fn lost_session_is_reattached_and_closed_page_restarts() {
    let mut peer = Peer::start("http://ha.example:8123", false);
    peer.event(json!({"method": "Target.detachedFromTarget", "params": {"sessionId": "S1", "targetId": "T1"}}));
    assert_eq!(peer.take_sent("Target.attachToTarget")[0]["params"]["targetId"], "T1");
    peer.event(json!({"method": "Target.targetDestroyed", "params": {"targetId": "T1"}}));
    assert_eq!(peer.take_effects(), vec![Effect::Restart("the kiosk page was closed")]);
}

fn agent_lines(peer: &mut Peer) -> Vec<String> {
    let (lines, rest): (Vec<Effect>, Vec<Effect>) = std::mem::take(&mut peer.effects).into_iter().partition(|effect| matches!(effect, Effect::Agent(_)));
    peer.effects = rest;
    lines.into_iter().filter_map(|effect| if let Effect::Agent(line) = effect { Some(line) } else { None }).collect()
}

fn incidents(peer: &mut Peer) -> Vec<Effect> {
    peer.take_effects().into_iter().filter(|effect| !matches!(effect, Effect::StatusChanged | Effect::Agent(_))).collect()
}

const WALLVIEW: &str = "https://ha.example:8123/wallview/0?panel=0123456789abcdef0123456789abcdef";

fn within(peer: &mut Peer, url: &str) {
    peer.page_event("Page.navigatedWithinDocument", json!({"frameId": "F1", "url": url, "navigationType": "historyApi"}));
}

fn started(peer: &mut Peer) {
    peer.page_event("Page.frameStartedNavigating", json!({"frameId": "F1", "url": "", "loaderId": "L2", "navigationType": "differentDocument"}));
}

#[test]
fn reports_page_classes_and_events_to_the_agent() {
    let mut peer = Peer::start("http://ha.example:8123/lovelace", true);
    assert_eq!(peer.monitor.hello(), "hello chromium");
    peer.navigated("http://HA.example:8123/auth/authorize?client_id=x#y");
    assert_eq!(agent_lines(&mut peer), vec!["authorize-seen http://ha.example:8123"]);
    peer.loaded();
    assert_eq!(agent_lines(&mut peer), vec!["page-loaded authorize http://ha.example:8123"]);
    assert_eq!(peer.monitor.hello(), "hello chromium authorize http://ha.example:8123");
    peer.navigated("http://ha.example:8123/api/wallview/pair#tokens=secret");
    peer.loaded();
    peer.navigated("https://elsewhere.example:443/x");
    peer.loaded();
    peer.navigated("about:blank");
    peer.loaded();
    peer.page_event("Page.frameNavigated", json!({"frame": {"id": "F1", "url": "chrome-error://chromewebdata/", "unreachableUrl": "http://ha.example:8123/lovelace?x#y"}}));
    peer.loaded();
    assert_eq!(
        agent_lines(&mut peer),
        vec!["page-loaded hand-over http://ha.example:8123", "page-loaded dashboard https://elsewhere.example", "page-loaded local -", "page-loaded error http://ha.example:8123"]
    );
    started(&mut peer);
    assert!(agent_lines(&mut peer).is_empty());
    peer.monitor.agent_ping(42);
    peer.collect();
    peer.answer("Browser.getVersion", json!({"product": "Chrome/156"}));
    assert_eq!(agent_lines(&mut peer), vec!["pong 42"]);
    for _ in 0..2 {
        peer.advance(30);
        gpu_poll(&mut peer, "disabled_software", "enabled", true);
    }
    assert_eq!(agent_lines(&mut peer), vec!["gpu-software"]);
}

#[test]
fn the_ready_mark_counts_only_as_a_change() {
    let mut peer = Peer::start(WALLVIEW, false);
    started(&mut peer);
    peer.navigated("https://ha.example:8123/wallview/0?panel=0123456789abcdef0123456789abcdef");
    within(&mut peer, "https://ha.example:8123/wallview/0?panel=0123456789abcdef0123456789abcdef");
    within(&mut peer, "https://other.example:8123/wallview/0#wallview-ready");
    assert_eq!(agent_lines(&mut peer), vec!["navigation-started"]);
    peer.navigated("https://ha.example:8123/wallview/0#wallview-ready");
    within(&mut peer, "https://ha.example:8123/wallview/0#wallview-ready");
    assert!(agent_lines(&mut peer).is_empty());
    within(&mut peer, "https://ha.example:8123/wallview/0");
    within(&mut peer, "https://ha.example:8123/wallview/0/#wallview-ready");
    assert_eq!(agent_lines(&mut peer), vec!["dashboard-ready"]);
    assert!(peer.monitor.dashboard_since().is_some());
}

#[test]
fn ready_misses_back_off_and_the_third_asks_for_a_fresh_profile() {
    let mut peer = Peer::start(WALLVIEW, false);
    peer.monitor.allow_fresh_profile(true);
    peer.navigated("https://ha.example:8123/wallview/0");
    peer.advance(59);
    assert!(peer.take_sent("Page.navigate").is_empty());
    peer.page_event("Page.javascriptDialogOpening", json!({"url": "", "message": "", "type": "alert", "hasBrowserHandler": true}));
    peer.advance(1);
    assert_eq!(peer.take_sent("Page.handleJavaScriptDialog")[0]["params"], json!({"accept": true}));
    let navigate = peer.take_sent("Page.navigate");
    assert_eq!(navigate[0]["params"], json!({"url": WALLVIEW}));
    assert_eq!(incidents(&mut peer), vec![Effect::Incident("dashboard ready signal missed")]);
    peer.page_event("Page.javascriptDialogClosed", json!({"result": true, "userInput": ""}));
    peer.navigated("https://ha.example:8123/wallview/0");
    peer.advance(119);
    assert!(peer.take_sent("Page.navigate").is_empty());
    peer.advance(1);
    assert_eq!(peer.take_sent("Page.navigate").len(), 1);
    assert!(incidents(&mut peer).is_empty());
    peer.advance(300);
    assert!(peer.take_sent("Page.navigate").is_empty());
    assert_eq!(incidents(&mut peer), vec![Effect::FreshProfile]);
    peer.advance(600);
    assert_eq!(peer.take_sent("Page.navigate").len(), 1);
    within(&mut peer, "https://ha.example:8123/wallview/0#wallview-ready");
    peer.advance(600);
    assert!(peer.take_sent("Page.navigate").is_empty());
}

#[test]
fn another_page_class_ends_the_episode() {
    let mut peer = Peer::start(WALLVIEW, false);
    peer.navigated("https://ha.example:8123/wallview/0");
    peer.advance(30);
    peer.navigated("https://ha.example:8123/auth/authorize");
    peer.advance(60);
    assert!(peer.take_sent("Page.navigate").is_empty());
    peer.navigated("https://ha.example:8123/wallview/0");
    peer.advance(59);
    assert!(peer.take_sent("Page.navigate").is_empty());
    peer.advance(1);
    assert_eq!(peer.take_sent("Page.navigate").len(), 1);
}

#[test]
fn the_cover_drops_when_a_navigation_of_a_ready_page_does_not_commit() {
    let mut peer = Peer::start(WALLVIEW, false);
    peer.navigated("https://ha.example:8123/wallview/0");
    within(&mut peer, "https://ha.example:8123/wallview/0#wallview-ready");
    agent_lines(&mut peer);
    started(&mut peer);
    assert_eq!(agent_lines(&mut peer), vec!["navigation-started"]);
    peer.advance(9);
    assert!(agent_lines(&mut peer).is_empty());
    peer.advance(1);
    assert_eq!(agent_lines(&mut peer), vec!["dashboard-ready"]);
    started(&mut peer);
    peer.navigated("https://ha.example:8123/wallview/0");
    peer.advance(10);
    assert_eq!(agent_lines(&mut peer), vec!["navigation-started"]);
}

#[test]
fn the_url_guard_returns_and_backs_off_after_three_failed_returns() {
    let mut peer = Peer::start(WALLVIEW, false);
    peer.navigated("https://ha.example:8123/wallview/0");
    within(&mut peer, "https://ha.example:8123/wallview/0#wallview-ready");
    within(&mut peer, "https://ha.example:8123/config/areas");
    peer.advance(9);
    assert!(peer.take_sent("Page.navigate").is_empty());
    peer.advance(1);
    assert_eq!(peer.take_sent("Page.navigate")[0]["params"], json!({"url": WALLVIEW}));
    assert_eq!(incidents(&mut peer), vec![Effect::Incident("URL guard returned to the dashboard")]);
    peer.navigated("https://ha.example:8123/wallview/0");
    within(&mut peer, "https://ha.example:8123/wallview/0#wallview-ready");
    for _ in 0..4 {
        peer.navigated("https://ha.example:8123/lovelace/0");
        peer.advance(10);
        assert_eq!(peer.take_sent("Page.navigate").len(), 1);
        peer.navigated("https://ha.example:8123/wallview/0");
    }
    peer.navigated("https://ha.example:8123/lovelace/0");
    peer.advance(19);
    assert!(peer.take_sent("Page.navigate").is_empty());
    assert_eq!(peer.monitor.guard_delay(), GUARD_BACKOFF[0]);
    peer.navigated("https://ha.example:8123/auth/authorize");
    assert!(peer.monitor.outside_since.is_none());
    peer.navigated("https://ha.example:8123/wallview/0");
    within(&mut peer, "https://ha.example:8123/wallview/0#wallview-ready");
    assert_eq!(peer.monitor.guard_delay(), GUARD_DELAY);
}

#[test]
fn a_freeze_stops_every_timer_and_a_thaw_restarts_them_in_full() {
    let mut peer = Peer::start(WALLVIEW, false);
    peer.navigated("https://ha.example:8123/wallview/0");
    peer.loaded();
    peer.advance(50);
    peer.take_sent("Page.getLayoutMetrics");
    peer.sent.clear();
    peer.monitor.pause();
    peer.advance(300);
    assert!(peer.sent.is_empty());
    assert!(!peer.monitor.navigate("https://ha.example:8123/wallview/0"));
    peer.monitor.resume(peer.now);
    peer.advance(9);
    assert!(peer.take_sent("Page.getLayoutMetrics").is_empty());
    assert!(peer.take_sent("Page.navigate").is_empty());
    peer.advance(1);
    assert_eq!(peer.take_sent("Page.getLayoutMetrics").len(), 1);
    peer.advance(50);
    assert_eq!(peer.take_sent("Page.navigate").len(), 1);
}

#[test]
fn a_dashboard_outside_wallview_has_no_ready_rules() {
    let mut peer = Peer::start("http://ha.example:8123/lovelace", false);
    peer.navigated("http://ha.example:8123/config");
    started(&mut peer);
    peer.advance(600);
    assert!(peer.take_sent("Page.navigate").is_empty());
    assert!(agent_lines(&mut peer).is_empty());
    assert!(peer.monitor.dashboard_since().is_none());
    peer.loaded();
    assert!(peer.monitor.dashboard_since().is_some());
    assert!(peer.monitor.reload());
    peer.collect();
    assert_eq!(peer.take_sent("Page.navigate")[0]["params"], json!({"url": "http://ha.example:8123/config"}));
}

#[test]
fn the_gpu_summary_is_logged_when_it_changes() {
    let mut peer = Peer::start("http://ha.example:8123", true);
    peer.advance(GPU_INTERVAL.as_secs());
    peer.answer("SystemInfo.getInfo", json!({"gpu": {"devices": [{"deviceString": "Mali-G31"}], "auxAttributes": {"glRenderer": "Mali-G31 (Panfrost)\n"}, "featureStatus": {"gpu_compositing": "enabled", "rasterization": "enabled"}}}));
    peer.answer("SystemInfo.getProcessInfo", json!({"processInfo": [{"type": "GPU", "id": 2}, {"type": "browser", "id": 1}, {"type": "renderer", "id": 3}, {"type": "renderer", "id": 4}]}));
    let summary = "gpu renderer \"Mali-G31 (Panfrost)\" device \"Mali-G31\" gpu_compositing enabled rasterization enabled processes GPU,browser,renderer";
    assert_eq!(peer.logs().iter().filter(|line| line.starts_with("gpu ")).collect::<Vec<_>>(), vec![summary]);
    peer.take_effects();
    gpu_poll(&mut peer, "enabled", "enabled", true);
    gpu_poll(&mut peer, "enabled", "enabled", true);
    assert_eq!(peer.logs().iter().filter(|line| line.starts_with("gpu ")).count(), 1);
}
