use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::device::Device;
use crate::engine::{Command as EngineCommand, Event, Page, PageClass, Reach};
use crate::{clock, command};
use crate::storage;
use crate::webkit;

pub const TOKENS_FILE: &str = "/data/wallview/tokens";
const SIGNED_IN_MARKER: &str = "signed-in";
const SIGNED_IN_UNKNOWN: u8 = 0;
const SIGNED_IN_NO: u8 = 1;
const SIGNED_IN_YES: u8 = 2;
const CHECK_CACHE: Duration = Duration::from_secs(30);
const CALM: Duration = Duration::from_secs(5 * 60);
const SETTLE: Duration = Duration::from_secs(30);
const MAX_INSTALLS: u32 = 2;
const MAX_REQUESTS: u32 = 3;
const REQUEST_INTERVAL: Duration = Duration::from_secs(60 * 60);
const RETRY: Duration = Duration::from_secs(30);
const PAIRING_WAIT: Duration = Duration::from_secs(600);
const TICK: Duration = Duration::from_secs(5);
const HTTP_LIMIT: Duration = Duration::from_secs(20);
const PROBE_LIMIT: Duration = Duration::from_secs(10);
const MAX_BODY: &str = "65536";
const CERTIFICATE_FAILURES: [i32; 7] = [51, 58, 60, 77, 83, 90, 91];
const NOT_SENT_FAILURES: [i32; 4] = [5, 6, 7, 45];
const REFUSED_CERTIFICATES: [i32; 5] = [51, 60, 83, 90, 91];
const UNREACHABLE_FAILURES: [i32; 2] = [6, 7];
const TIMED_OUT: i32 = 28;

pub const NOT_SIGNED_IN: &str = "Not signed in";
pub const SIGNED_IN: &str = "Signed in";
const PAIRING_REFUSED: &str = "Pairing refused by Home Assistant";
const PAIRING_WAITS: &str = "Pairing waits for the browser";
const PAIRING_EXPIRED: &str = "Pairing dropped: the browser did not connect within 10 minutes";
const PAIRING_CLOSED: &str = "Pairing dropped: its Home Assistant connection closed";
const NO_ORIGIN: &str = "Pairing not possible: the Dashboard URL has no valid origin";
const UNREACHABLE: &str = "Home Assistant not reachable";
const ANSWER_LOST: &str = "Signed out: the pairing answer was lost, new pairing requested";
const CERTIFICATE: &str = "Certificate not trusted";
const REVOKED: &str = "Signed out: sign-in revoked, new pairing requested";
const MISSING: &str = "Signed out: new pairing requested";
const REFUSED: &str = "Signed out: Home Assistant refuses the sign-in";
const INSTALL_LIMIT: &str = "Signed out: the dashboard keeps returning to the login page";
const NOT_STORED: &str = "Signed in, but the sign-in could not be stored";
const OTHER_ORIGIN: &str = "Dashboard URL names another Home Assistant; use Sign in again first";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApiLink {
    pub id: u64,
    pub local: Option<IpAddr>,
}

pub enum Request {
    Pair { secret: String, link: ApiLink },
    ApiClosed(u64),
    SignInAgain(Option<Held>),
    SignOut(Option<Held>),
    UrlRefused,
    ConnectionOpened,
    Engine(Event),
}

#[derive(Clone)]
pub struct Tokens {
    sender: Sender<Request>,
    receiver: Arc<Mutex<Option<Receiver<Request>>>>,
    status: Arc<Mutex<String>>,
    changes: Arc<AtomicU64>,
    signed_in: Arc<AtomicU8>,
}

impl Default for Tokens {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Tokens {
            sender,
            receiver: Arc::new(Mutex::new(Some(receiver))),
            status: Arc::new(Mutex::new(NOT_SIGNED_IN.into())),
            changes: Arc::new(AtomicU64::new(0)),
            signed_in: Arc::new(AtomicU8::new(SIGNED_IN_UNKNOWN)),
        }
    }
}

impl Tokens {
    pub fn pair(&self, secret: &str, link: ApiLink) {
        let _ = self.sender.send(Request::Pair { secret: secret.into(), link });
    }

    pub fn api_closed(&self, id: u64) {
        let _ = self.sender.send(Request::ApiClosed(id));
    }

    pub fn sign_in_again(&self) {
        let _ = self.sender.send(Request::SignInAgain(take_held()));
    }

    pub fn sign_out(&self) {
        let _ = self.sender.send(Request::SignOut(take_held()));
    }

    pub fn url_refused(&self) {
        let _ = self.sender.send(Request::UrlRefused);
    }

    pub fn connection_opened(&self) {
        let _ = self.sender.send(Request::ConnectionOpened);
    }

    pub fn status(&self) -> String {
        self.status.lock().unwrap().clone()
    }

    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    pub fn signed_in(&self) -> Option<bool> {
        match self.signed_in.load(Ordering::SeqCst) {
            SIGNED_IN_UNKNOWN => None,
            state => Some(state == SIGNED_IN_YES),
        }
    }

    fn set_signed_in(&self, signed_in: bool) {
        self.signed_in.store(if signed_in { SIGNED_IN_YES } else { SIGNED_IN_NO }, Ordering::SeqCst);
    }

    fn set_status(&self, status: &str) {
        let mut current = self.status.lock().unwrap();
        if *current != status {
            crate::log_notice!("sign-in: {status}");
            *current = status.into();
            self.changes.fetch_add(1, Ordering::SeqCst);
        }
    }
}

fn take_held() -> Option<Held> {
    let held = Held::load(Path::new(TOKENS_FILE));
    let _ = fs::remove_file(TOKENS_FILE);
    held
}

pub fn held_origin() -> Option<String> {
    Held::load(Path::new(TOKENS_FILE)).map(|held| held.origin)
}

pub fn held_refresh_token() -> Option<String> {
    Held::load(Path::new(TOKENS_FILE)).map(|held| held.refresh_token)
}

pub fn probe(dashboard_url: &str, error_origin: &str) -> Option<Reach> {
    if origin(dashboard_url).as_deref() != Some(error_origin) {
        return None;
    }
    Some(trusted_reach(reach(error_origin), clock::system_trusted()))
}

fn trusted_reach(reach: Reach, time_trusted: bool) -> Reach {
    match reach {
        Reach::Certificate if !time_trusted => Reach::Unknown,
        reach => reach,
    }
}

fn reach(origin: &str) -> Reach {
    let url = format!("{origin}/");
    let arguments = ["--disable", "--silent", "--globoff", "--noproxy", "*", "--proto", "=http,https", "--max-time", "5", "--max-filesize", MAX_BODY, "--output", "/dev/null", "--write-out", "%{num_connects}", "--", &url];
    match command::exchange("curl", &arguments, b"", PROBE_LIMIT) {
        Some((code, connects)) => reach_from(code, &connects),
        None => Reach::Unknown,
    }
}

fn reach_from(code: Option<i32>, connects: &[u8]) -> Reach {
    match code {
        Some(0) => Reach::Answered,
        Some(code) if REFUSED_CERTIFICATES.contains(&code) => Reach::Certificate,
        Some(code) if UNREACHABLE_FAILURES.contains(&code) => Reach::Unreachable,
        Some(TIMED_OUT) if connects == b"0" => Reach::Unreachable,
        _ => Reach::Unknown,
    }
}

pub fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => ":80",
        "https" => ":443",
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    let host = host.strip_suffix(default_port).unwrap_or(&host);
    let valid = !host.is_empty() && host.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-:[]_".contains(&byte));
    valid.then(|| format!("{scheme}://{host}"))
}

pub fn form_encode(fields: &[(&str, &str)]) -> String {
    let encode = |text: &str| {
        text.bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (byte as char).to_string(),
                _ => format!("%{byte:02X}"),
            })
            .collect::<String>()
    };
    fields.iter().map(|(name, value)| format!("{}={}", encode(name), encode(value))).collect::<Vec<_>>().join("&")
}

#[derive(Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: Value,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Certificate,
    Unreachable,
    Lost,
}

pub trait Http {
    fn post(&self, url: &str, content_type: &str, body: &str, local: Option<IpAddr>) -> Result<Response, Failure>;
}

pub struct Curl;

impl Http for Curl {
    fn post(&self, url: &str, content_type: &str, body: &str, local: Option<IpAddr>) -> Result<Response, Failure> {
        let header = format!("Content-Type: {content_type}");
        let interface = local.map(|address| address.to_string());
        let mut arguments = vec![
            "--disable",
            "--silent",
            "--noproxy",
            "*",
            "--proto",
            "=http,https",
            "--connect-timeout",
            "5",
            "--max-time",
            "15",
            "--max-filesize",
            MAX_BODY,
            "--header",
            &header,
            "--data-binary",
            "@-",
            "--write-out",
            "\n%{http_code}",
        ];
        match (&local, &interface) {
            (Some(IpAddr::V4(_)), Some(interface)) => arguments.extend(["--ipv4", "--interface", interface]),
            (Some(IpAddr::V6(_)), Some(interface)) => arguments.extend(["--ipv6", "--interface", interface]),
            _ => {}
        }
        arguments.extend(["--", url]);
        let (code, output) = command::exchange("curl", &arguments, body.as_bytes(), HTTP_LIMIT).ok_or(Failure::Lost)?;
        match code {
            Some(0) => parse_output(&String::from_utf8_lossy(&output)).ok_or(Failure::Lost),
            Some(code) if CERTIFICATE_FAILURES.contains(&code) => Err(Failure::Certificate),
            Some(code) if NOT_SENT_FAILURES.contains(&code) => Err(Failure::Unreachable),
            _ => Err(Failure::Lost),
        }
    }
}

fn parse_output(output: &str) -> Option<Response> {
    let (body, status) = output.rsplit_once('\n')?;
    Some(Response { status: status.trim().parse().ok()?, body: serde_json::from_str(body).unwrap_or(Value::Null) })
}

pub trait Panel {
    fn dashboard_url(&self) -> String;
    fn engine_connected(&self) -> bool;
    fn page_class(&self) -> Option<PageClass>;
    fn navigate(&self, url: &str) -> bool;
    fn ask_for_sign_in(&self);
    fn pair_in_launcher(&self, secret: &str);
    fn kiosk_runs_webkit(&self) -> bool;
    fn restart_for_sign_in(&self);
    fn api_key(&self) -> bool;
    fn home_assistant_connected(&self) -> bool;
}

impl Panel for Device {
    fn dashboard_url(&self) -> String {
        self.url()
    }

    fn engine_connected(&self) -> bool {
        self.engine.connected()
    }

    fn page_class(&self) -> Option<PageClass> {
        self.engine.page().map(|page| page.class)
    }

    fn navigate(&self, url: &str) -> bool {
        self.engine.send(&EngineCommand::Navigate(url.into()))
    }

    fn ask_for_sign_in(&self) {
        self.count_sign_in_request();
    }

    fn pair_in_launcher(&self, secret: &str) {
        self.start_pairing_in_launcher(secret);
    }

    fn kiosk_runs_webkit(&self) -> bool {
        Device::kiosk_runs_webkit(self)
    }

    fn restart_for_sign_in(&self) {
        self.request_sign_in();
    }

    fn api_key(&self) -> bool {
        Path::new(crate::API_KEY).exists()
    }

    fn home_assistant_connected(&self) -> bool {
        crate::esphome::home_assistant_connected()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    origin: String,
    refresh_token: String,
}

impl Held {
    fn load(path: &Path) -> Option<Self> {
        let value: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
        let origin = value.get("origin")?.as_str()?.to_string();
        let refresh_token = value.get("refresh_token")?.as_str()?.to_string();
        (Some(origin.as_str()) == self::origin(&origin).as_deref() && !refresh_token.is_empty()).then_some(Held { origin, refresh_token })
    }

    fn store(&self, path: &Path) -> std::io::Result<()> {
        let text = json!({"origin": self.origin, "refresh_token": self.refresh_token}).to_string();
        storage::write_private_durably(path, text.as_bytes())
    }
}

struct Access {
    token: String,
    expires_in: u64,
    obtained: Instant,
}

struct Waiting {
    secret: String,
    link: ApiLink,
    since: Instant,
}

enum Check {
    Valid(String, u64),
    Revoked,
    Refused,
    Failed(Failure),
}

pub struct Custody<H: Http, P: Panel> {
    http: H,
    panel: P,
    tokens: Tokens,
    path: PathBuf,
    held: Option<Held>,
    access: Option<Access>,
    installs: u32,
    calm_since: Option<Instant>,
    requests: u32,
    last_request: Option<Instant>,
    retry_at: Option<Instant>,
    pending: bool,
    refused: bool,
    dashboard_since: Option<Instant>,
    home_assistant_seen: bool,
    waiting: Option<Waiting>,
}

impl<H: Http, P: Panel> Custody<H, P> {
    pub fn new(http: H, panel: P, tokens: Tokens, path: PathBuf) -> Self {
        let held = Held::load(&path);
        let custody = Custody {
            http,
            panel,
            tokens,
            path,
            held,
            access: None,
            installs: 0,
            calm_since: None,
            requests: 0,
            last_request: None,
            retry_at: None,
            pending: false,
            refused: false,
            dashboard_since: None,
            home_assistant_seen: false,
            waiting: None,
        };
        custody.tokens.set_status(if custody.held.is_some() { SIGNED_IN } else { NOT_SIGNED_IN });
        let marked = custody.marker().exists();
        let keyed = custody.panel.api_key();
        if marked && !keyed {
            custody.unmark_signed_in();
        } else if custody.held.is_some() && keyed && !marked {
            custody.mark_signed_in();
        } else {
            custody.tokens.set_signed_in(marked);
        }
        custody
    }

    fn marker(&self) -> PathBuf {
        self.path.with_file_name(SIGNED_IN_MARKER)
    }

    fn mark_signed_in(&self) {
        if !self.marker().exists() {
            if let Err(error) = storage::write_private_durably(self.marker(), b"1\n") {
                crate::log_warning!("sign-in: cannot store the signed-in marker: {error}");
            }
        }
        self.tokens.set_signed_in(true);
    }

    fn mark_seen_sign_in(&self) {
        if self.panel.api_key() {
            self.mark_signed_in();
        }
    }

    pub fn resume(&mut self, page: Option<&Page>, now: Instant) {
        if page.is_some_and(|page| self.on_dashboard(page)) && self.may_settle() {
            self.dashboard_since.get_or_insert(now);
        }
    }

    fn home_assistant_connected(&mut self) -> bool {
        let connected = self.panel.home_assistant_connected();
        self.home_assistant_seen |= connected;
        connected
    }

    fn may_settle(&mut self) -> bool {
        let seen = self.home_assistant_seen;
        self.home_assistant_connected() || !seen
    }

    fn unmark_signed_in(&self) {
        if let Err(error) = storage::remove_durably(self.marker()) {
            crate::log_warning!("sign-in: cannot remove the signed-in marker: {error}");
        }
        self.tokens.set_signed_in(false);
    }

    pub fn handle(&mut self, request: Request, now: Instant) {
        match request {
            Request::Pair { secret, link } => {
                self.pair(Waiting { secret, link, since: now }, now);
            }
            Request::ApiClosed(id) => {
                if self.waiting.as_ref().is_some_and(|waiting| waiting.link.id == id) {
                    self.waiting = None;
                    self.tokens.set_status(PAIRING_CLOSED);
                }
            }
            Request::SignInAgain(held) => self.sign_in_again(held),
            Request::SignOut(held) => {
                self.dashboard_since = None;
                self.unmark_signed_in();
                self.forget(held);
            }
            Request::UrlRefused => self.tokens.set_status(OTHER_ORIGIN),
            Request::ConnectionOpened => self.requests = 0,
            Request::Engine(event) => self.engine_event(event, now),
        }
    }

    pub fn tick(&mut self, now: Instant) {
        self.expire_waiting(now);
        let connected = self.home_assistant_connected();
        let settled = self.dashboard_since.is_some_and(|since| now.duration_since(since) >= SETTLE);
        if settled && connected && self.panel.api_key() && self.panel.page_class() == Some(PageClass::Dashboard) {
            self.dashboard_since = None;
            self.mark_signed_in();
        }
        if self.calm_since.is_some_and(|since| now.duration_since(since) >= CALM) {
            self.calm_since = None;
            self.installs = 0;
        }
        if self.retry_at.is_some_and(|at| now >= at) {
            self.retry_at = None;
            match self.panel.page_class() {
                Some(PageClass::Authorize) => self.authorize_seen(now),
                Some(PageClass::Local) if self.pending => self.install(now),
                _ if self.pending => self.retry_at = Some(now + RETRY),
                _ => {}
            }
        }
    }

    fn dashboard_origin(&self) -> Option<String> {
        origin(&self.panel.dashboard_url())
    }

    fn expire_waiting(&mut self, now: Instant) {
        if self.waiting.as_ref().is_some_and(|waiting| now.saturating_duration_since(waiting.since) >= PAIRING_WAIT) {
            self.waiting = None;
            self.tokens.set_status(PAIRING_EXPIRED);
        }
    }

    fn pair(&mut self, waiting: Waiting, now: Instant) -> bool {
        self.waiting = None;
        if !self.panel.engine_connected() {
            if self.panel.kiosk_runs_webkit() {
                self.hand_to_launcher(&waiting.secret, webkit::HANDED_TO_LAUNCHER);
                return false;
            }
            self.tokens.set_status(PAIRING_WAITS);
            self.waiting = Some(waiting);
            return false;
        }
        let Waiting { secret, link, .. } = waiting;
        let Some(origin) = self.dashboard_origin() else {
            self.not_redeemed(&secret, webkit::HANDED_TO_LAUNCHER, NO_ORIGIN);
            return false;
        };
        let body = json!({"secret": secret, "client_id": format!("{origin}/")}).to_string();
        let tokens = match self.http.post(&format!("{origin}/api/wallview/pair"), "application/json", &body, link.local) {
            Ok(response) if response.status == 200 => response.body,
            Ok(_) => {
                self.not_redeemed(&secret, webkit::PAIRING_REFUSED, PAIRING_REFUSED);
                return false;
            }
            Err(failure @ (Failure::Certificate | Failure::Unreachable)) => {
                let status = if failure == Failure::Certificate { CERTIFICATE } else { UNREACHABLE };
                self.not_redeemed(&secret, status, status);
                return false;
            }
            Err(Failure::Lost) => {
                self.tokens.set_status(ANSWER_LOST);
                self.request_sign_in(now);
                return false;
            }
        };
        let (Some(access_token), Some(refresh_token), Some(expires_in)) =
            (tokens["access_token"].as_str(), tokens["refresh_token"].as_str(), tokens["expires_in"].as_u64())
        else {
            self.tokens.set_status(MISSING);
            self.request_sign_in(now);
            return false;
        };
        let held = Held { origin, refresh_token: refresh_token.into() };
        let stored = held.store(&self.path).is_ok();
        self.mark_signed_in();
        self.held = Some(held);
        self.access = Some(Access { token: access_token.into(), expires_in, obtained: now });
        self.installs = 0;
        self.requests = 0;
        self.last_request = None;
        self.refused = false;
        self.pending = true;
        if !stored {
            self.tokens.set_status(NOT_STORED);
        }
        self.install(now);
        true
    }

    fn not_redeemed(&mut self, secret: &str, webkit_status: &str, status: &str) {
        if self.panel.kiosk_runs_webkit() {
            self.hand_to_launcher(secret, webkit_status);
        } else {
            self.tokens.set_status(status);
        }
    }

    fn hand_to_launcher(&mut self, secret: &str, status: &str) {
        self.tokens.set_status(status);
        self.panel.pair_in_launcher(secret);
    }

    fn on_dashboard(&self, page: &Page) -> bool {
        page.class == PageClass::Dashboard && page.origin.is_some() && page.origin == self.dashboard_origin()
    }

    fn settling(&mut self, event: &Event, now: Instant) -> Option<Instant> {
        match event {
            Event::Connected { page: Some(page), .. } | Event::PageLoaded(page) => (self.on_dashboard(page) && self.may_settle()).then_some(now),
            Event::Connected { page: None, .. } => None,
            Event::NavigationStarted | Event::AuthorizeSeen { .. } | Event::Crashed | Event::BrowserExited | Event::Held | Event::Frozen | Event::Disconnected => None,
            Event::Pong(_) | Event::DashboardReady | Event::GpuSoftware | Event::StartFailing | Event::StartOk => self.dashboard_since,
        }
    }

    fn engine_event(&mut self, event: Event, now: Instant) {
        self.dashboard_since = self.settling(&event, now);
        if matches!(event, Event::Connected { .. }) {
            self.expire_waiting(now);
            if self.waiting.take().is_some_and(|waiting| self.pair(waiting, now)) {
                return;
            }
        }
        match event {
            Event::Connected { page: Some(page), .. } if page.class == PageClass::Authorize => {
                if page.origin == self.dashboard_origin() {
                    self.authorize_seen(now);
                }
            }
            Event::Connected { .. } if self.pending => self.install(now),
            Event::AuthorizeSeen { origin } => {
                if Some(origin) == self.dashboard_origin() {
                    self.authorize_seen(now);
                }
            }
            Event::PageLoaded(page) if matches!(page.class, PageClass::Dashboard | PageClass::HandOver) => {
                if page.origin == self.dashboard_origin() {
                    self.pending = false;
                }
                if page.class == PageClass::Dashboard {
                    self.calm_since.get_or_insert(now);
                }
            }
            Event::DashboardReady if self.panel.page_class() == Some(PageClass::Dashboard) => self.mark_seen_sign_in(),
            _ => {}
        }
    }

    fn authorize_seen(&mut self, now: Instant) {
        self.calm_since = None;
        match &self.held {
            Some(held) if Some(&held.origin) == self.dashboard_origin().as_ref() => self.install(now),
            Some(_) => self.tokens.set_status(OTHER_ORIGIN),
            None => {
                self.tokens.set_status(MISSING);
                self.request_sign_in(now);
            }
        }
    }

    fn install(&mut self, now: Instant) {
        if self.refused {
            return self.tokens.set_status(REFUSED);
        }
        if self.installs >= MAX_INSTALLS && !self.pending {
            self.tokens.set_status(INSTALL_LIMIT);
            return;
        }
        let Some(origin) = self.held.as_ref().map(|held| held.origin.clone()) else {
            return;
        };
        let (access_token, expires_in) = match self.check(now) {
            Check::Valid(token, expires_in) => (token, expires_in),
            Check::Revoked => {
                self.forget(None);
                self.tokens.set_status(REVOKED);
                self.request_sign_in(now);
                return;
            }
            Check::Refused => {
                self.refused = true;
                return self.tokens.set_status(REFUSED);
            }
            Check::Failed(failure) => {
                self.retry_at = Some(now + RETRY);
                return self.tokens.set_status(if failure == Failure::Certificate { CERTIFICATE } else { UNREACHABLE });
            }
        };
        let tokens = json!({"access_token": access_token, "token_type": "Bearer", "refresh_token": self.held.as_ref().map(|held| held.refresh_token.clone()), "expires_in": expires_in});
        let next = self.panel.dashboard_url();
        let url = format!("{origin}/api/wallview/pair#{}", form_encode(&[("tokens", &tokens.to_string()), ("next", &next)]));
        if self.panel.navigate(&url) {
            if self.pending {
                self.retry_at = Some(now + RETRY);
            } else {
                self.installs += 1;
            }
            self.tokens.set_status(if self.path.exists() { SIGNED_IN } else { NOT_STORED });
            crate::log_notice!("sign-in: installed in the browser ({} of {MAX_INSTALLS})", self.installs);
        } else {
            self.retry_at = Some(now + RETRY);
        }
    }

    fn check(&mut self, now: Instant) -> Check {
        if let Some(access) = self.access.as_ref().filter(|access| now.duration_since(access.obtained) < CHECK_CACHE) {
            let age = now.duration_since(access.obtained).as_secs();
            return Check::Valid(access.token.clone(), access.expires_in.saturating_sub(age).max(1));
        }
        let Some(held) = self.held.clone() else {
            return Check::Revoked;
        };
        let client_id = format!("{}/", held.origin);
        let body = form_encode(&[("grant_type", "refresh_token"), ("client_id", &client_id), ("refresh_token", &held.refresh_token)]);
        let response = match self.http.post(&format!("{}/auth/token", held.origin), "application/x-www-form-urlencoded", &body, None) {
            Ok(response) => response,
            Err(failure) => return Check::Failed(failure),
        };
        let error = response.body["error"].as_str().unwrap_or("");
        match response.status {
            200 => {}
            400 if error == "invalid_grant" => return Check::Revoked,
            400 | 403 => return Check::Refused,
            _ => return Check::Failed(Failure::Unreachable),
        }
        let (Some(token), Some(expires_in)) = (response.body["access_token"].as_str(), response.body["expires_in"].as_u64()) else {
            return Check::Failed(Failure::Unreachable);
        };
        if let Some(rotated) = response.body["refresh_token"].as_str().filter(|rotated| !rotated.is_empty() && *rotated != held.refresh_token) {
            let held = Held { origin: held.origin.clone(), refresh_token: rotated.into() };
            if held.store(&self.path).is_err() {
                self.tokens.set_status(NOT_STORED);
            }
            self.held = Some(held);
        }
        self.access = Some(Access { token: token.into(), expires_in, obtained: now });
        Check::Valid(token.into(), expires_in.max(1))
    }

    fn request_sign_in(&mut self, now: Instant) {
        let due = self.requests < MAX_REQUESTS || self.last_request.is_none_or(|last| now.duration_since(last) >= REQUEST_INTERVAL);
        if due {
            self.requests = self.requests.saturating_add(1);
            self.last_request = Some(now);
            self.panel.ask_for_sign_in();
        }
    }

    fn forget(&mut self, taken: Option<Held>) {
        if let Some(held) = self.held.take().or(taken) {
            let body = form_encode(&[("token", &held.refresh_token)]);
            let _ = self.http.post(&format!("{}/auth/revoke", held.origin), "application/x-www-form-urlencoded", &body, None);
        }
        let _ = fs::remove_file(&self.path);
        self.access = None;
        self.retry_at = None;
        self.pending = false;
        self.refused = false;
        self.waiting = None;
        self.tokens.set_status(NOT_SIGNED_IN);
    }

    fn sign_in_again(&mut self, taken: Option<Held>) {
        self.forget(taken);
        self.installs = 0;
        self.requests = 0;
        self.last_request = None;
        self.panel.restart_for_sign_in();
    }
}

pub fn run(device: Device) {
    let tokens = device.tokens.clone();
    let Some(receiver) = tokens.receiver.lock().unwrap().take() else {
        return;
    };
    storage::wait_until_ready("sign-in");
    let events = device.engine.subscribe();
    let page = device.engine.page();
    let forward = tokens.sender.clone();
    thread::spawn(move || {
        for event in events {
            if forward.send(Request::Engine(event)).is_err() {
                return;
            }
        }
    });
    let mut custody = Custody::new(Curl, device, tokens, PathBuf::from(TOKENS_FILE));
    custody.resume(page.as_ref(), Instant::now());
    loop {
        match receiver.recv_timeout(TICK) {
            Ok(request) => custody.handle(request, Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        custody.tick(Instant::now());
    }
}

#[cfg(test)]
mod tests;
