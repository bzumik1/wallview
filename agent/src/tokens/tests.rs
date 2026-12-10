use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::engine::Page;

const ORIGIN: &str = "http://ha.local:8123";
const DASHBOARD: &str = "http://ha.local:8123/lovelace/0";

#[derive(Default)]
struct FakeHttp {
    answers: RefCell<VecDeque<Result<Response, Failure>>>,
    calls: RefCell<Vec<(String, String, Option<IpAddr>)>>,
}

impl FakeHttp {
    fn answer(&self, status: u16, body: Value) {
        self.answers.borrow_mut().push_back(Ok(Response { status, body }));
    }

    fn fail(&self, failure: Failure) {
        self.answers.borrow_mut().push_back(Err(failure));
    }

    fn urls(&self) -> Vec<String> {
        self.calls.borrow().iter().map(|(url, _, _)| url.clone()).collect()
    }
}

impl Http for &FakeHttp {
    fn post(&self, url: &str, _content_type: &str, body: &str, local: Option<IpAddr>) -> Result<Response, Failure> {
        self.calls.borrow_mut().push((url.into(), body.into(), local));
        self.answers.borrow_mut().pop_front().unwrap_or(Err(Failure::Unreachable))
    }
}

struct FakePanel {
    url: RefCell<String>,
    connected: Cell<bool>,
    page: Cell<Option<PageClass>>,
    navigations: RefCell<Vec<String>>,
    sign_in_requests: Cell<u32>,
    launcher: RefCell<Vec<String>>,
    webkit: Cell<bool>,
    restarts: Cell<u32>,
    keyed: Cell<bool>,
    home_assistant: Cell<bool>,
}

impl Default for FakePanel {
    fn default() -> Self {
        FakePanel {
            url: RefCell::new(DASHBOARD.into()),
            connected: Cell::new(true),
            page: Cell::new(None),
            navigations: RefCell::default(),
            sign_in_requests: Cell::new(0),
            launcher: RefCell::default(),
            webkit: Cell::new(true),
            restarts: Cell::new(0),
            keyed: Cell::new(true),
            home_assistant: Cell::new(true),
        }
    }
}

impl Panel for &FakePanel {
    fn dashboard_url(&self) -> String {
        self.url.borrow().clone()
    }

    fn engine_connected(&self) -> bool {
        self.connected.get()
    }

    fn page_class(&self) -> Option<PageClass> {
        self.page.get()
    }

    fn navigate(&self, url: &str) -> bool {
        self.navigations.borrow_mut().push(url.into());
        true
    }

    fn ask_for_sign_in(&self) {
        self.sign_in_requests.set(self.sign_in_requests.get() + 1);
    }

    fn pair_in_launcher(&self, secret: &str) {
        self.launcher.borrow_mut().push(secret.into());
    }

    fn kiosk_runs_webkit(&self) -> bool {
        self.webkit.get()
    }

    fn restart_for_sign_in(&self) {
        self.restarts.set(self.restarts.get() + 1);
    }

    fn api_key(&self) -> bool {
        self.keyed.get()
    }

    fn home_assistant_connected(&self) -> bool {
        self.home_assistant.get()
    }
}

fn temporary(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("wallview-tokens-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    directory.join("tokens")
}

fn issued() -> Value {
    json!({"access_token": "access-1", "token_type": "Bearer", "refresh_token": "refresh-1", "expires_in": 1800})
}

fn local() -> Option<IpAddr> {
    Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7)))
}

fn link() -> ApiLink {
    ApiLink { id: 1, local: local() }
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            decoded.push(u8::from_str_radix(&text[index + 1..index + 3], 16).unwrap());
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).unwrap()
}

fn fragment(url: &str) -> (Value, String) {
    let (_, fragment) = url.split_once('#').unwrap();
    let fields: Vec<(&str, String)> = fragment.split('&').map(|field| field.split_once('=').unwrap()).map(|(name, value)| (name, decode(value))).collect();
    let tokens = fields.iter().find(|(name, _)| *name == "tokens").map(|(_, value)| serde_json::from_str(value).unwrap()).unwrap();
    let next = fields.iter().find(|(name, _)| *name == "next").map(|(_, value)| value.clone()).unwrap();
    (tokens, next)
}

fn authorize() -> Request {
    Request::Engine(Event::AuthorizeSeen { origin: ORIGIN.into() })
}

#[test]
fn canonical_origins_and_form_encoding() {
    assert_eq!(origin("HTTP://HA.Local:80/lovelace?x#y").as_deref(), Some("http://ha.local"));
    assert_eq!(origin("https://user@ha.example:443/").as_deref(), Some("https://ha.example"));
    assert_eq!(origin("https://[fd00::1]:8123").as_deref(), Some("https://[fd00::1]:8123"));
    assert_eq!(origin("ftp://ha.local"), None);
    assert_eq!(origin("http://"), None);
    assert_eq!(form_encode(&[("a b", "{\"x\":1}&=#")]), "a%20b=%7B%22x%22%3A1%7D%26%3D%23");
}

#[test]
fn reads_curl_output_with_the_status_last() {
    assert_eq!(parse_output("{\"a\":1}\n200"), Some(Response { status: 200, body: json!({"a": 1}) }));
    assert_eq!(parse_output("\n403"), Some(Response { status: 403, body: Value::Null }));
    assert_eq!(parse_output("garbage"), None);
}

#[test]
fn pairs_from_the_esphome_address_stores_and_installs() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("pair"));
    http.answer(200, issued());
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    assert_eq!(tokens.signed_in(), Some(false));
    custody.handle(Request::Pair { secret: "s".repeat(20), link: link() }, Instant::now());
    assert_eq!(tokens.signed_in(), Some(true));
    assert!(path.with_file_name("signed-in").exists());

    let calls = http.calls.borrow();
    assert_eq!(calls[0].0, format!("{ORIGIN}/api/wallview/pair"));
    assert_eq!(calls[0].2, local());
    let body: Value = serde_json::from_str(&calls[0].1).unwrap();
    assert_eq!(body, json!({"secret": "s".repeat(20), "client_id": format!("{ORIGIN}/")}));
    assert_eq!(Held::load(&path), Some(Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }));
    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let navigations = panel.navigations.borrow();
    assert_eq!(navigations.len(), 1);
    assert!(navigations[0].starts_with(&format!("{ORIGIN}/api/wallview/pair#")));
    assert!(navigations[0].bytes().all(|byte| byte > b' ' && byte != 0x7f));
    let (installed, next) = fragment(&navigations[0]);
    assert_eq!(installed["access_token"], "access-1");
    assert_eq!(installed["refresh_token"], "refresh-1");
    assert_eq!(installed["token_type"], "Bearer");
    assert_eq!(installed["expires_in"], 1800);
    assert_eq!(next, DASHBOARD);
    assert_eq!(tokens.status(), SIGNED_IN);
    assert!(panel.launcher.borrow().is_empty());
}

#[test]
fn hands_pairing_to_the_launcher_when_the_agent_cannot_redeem() {
    for (name, connected, answer) in [
        ("no-engine", false, None),
        ("refused", true, Some(Ok(Response { status: 403, body: Value::Null }))),
        ("unreachable", true, Some(Err(Failure::Unreachable))),
        ("not-found", true, Some(Ok(Response { status: 404, body: Value::Null }))),
        ("certificate", true, Some(Err(Failure::Certificate))),
    ] {
        let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary(name));
        panel.connected.set(connected);
        if let Some(answer) = answer {
            http.answers.borrow_mut().push_back(answer);
        }
        let mut custody = Custody::new(&http, &panel, Tokens::default(), path.clone());
        custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, Instant::now());
        assert_eq!(*panel.launcher.borrow(), vec!["secret-code-0123456789".to_string()], "{name}");
        assert!(panel.navigations.borrow().is_empty(), "{name}");
        assert!(!path.exists(), "{name}");
    }
}

#[test]
fn under_chromium_a_pairing_that_fails_stays_out_of_the_launcher() {
    for (name, origin, answer, status) in [
        ("refused", true, Some(Ok(Response { status: 403, body: Value::Null })), PAIRING_REFUSED),
        ("unreachable", true, Some(Err(Failure::Unreachable)), UNREACHABLE),
        ("certificate", true, Some(Err(Failure::Certificate)), CERTIFICATE),
        ("no-origin", false, None, NO_ORIGIN),
    ] {
        let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary(&format!("chromium-{name}")));
        panel.webkit.set(false);
        if !origin {
            *panel.url.borrow_mut() = "http://ha local/".into();
        }
        if let Some(answer) = answer {
            http.answers.borrow_mut().push_back(answer);
        }
        let tokens = Tokens::default();
        let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
        custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, Instant::now());
        assert!(panel.launcher.borrow().is_empty(), "{name}");
        assert_eq!(tokens.status(), status, "{name}");
        assert!(!path.exists(), "{name}");
    }
}

#[test]
fn under_chromium_a_pairing_without_the_browser_waits_for_its_hello() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("chromium-wait"));
    panel.webkit.set(false);
    panel.connected.set(false);
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    let start = Instant::now();
    let waiting_link = ApiLink { id: 4, local: Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 9))) };
    custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: waiting_link }, start);
    assert_eq!(tokens.status(), PAIRING_WAITS);
    assert!(http.calls.borrow().is_empty());
    custody.handle(Request::ApiClosed(5), start + Duration::from_secs(1));
    custody.tick(start + Duration::from_secs(590));
    assert_eq!(tokens.status(), PAIRING_WAITS);

    panel.connected.set(true);
    http.answer(200, issued());
    custody.handle(Request::Engine(Event::Connected { engine: "chromium".into(), page: None }), start + Duration::from_secs(595));
    let calls = http.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, format!("{ORIGIN}/api/wallview/pair"));
    assert_eq!(calls[0].2, waiting_link.local);
    drop(calls);
    assert_eq!(panel.navigations.borrow().len(), 1);
    assert_eq!(tokens.status(), SIGNED_IN);
    assert!(panel.launcher.borrow().is_empty());

    custody.handle(Request::Engine(Event::Connected { engine: "chromium".into(), page: None }), start + Duration::from_secs(600));
    assert_eq!(http.calls.borrow().len(), 1, "a redeemed code is not kept");
}

#[test]
fn a_waiting_pairing_goes_with_its_connection_or_after_ten_minutes() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("chromium-drop"));
    panel.webkit.set(false);
    panel.connected.set(false);
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    let start = Instant::now();
    let hello = || Request::Engine(Event::Connected { engine: "chromium".into(), page: None });

    custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, start);
    custody.handle(Request::ApiClosed(link().id), start + Duration::from_secs(5));
    assert_eq!(tokens.status(), PAIRING_CLOSED);
    panel.connected.set(true);
    custody.handle(hello(), start + Duration::from_secs(6));
    assert!(http.calls.borrow().is_empty());

    panel.connected.set(false);
    custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, start);
    custody.tick(start + PAIRING_WAIT);
    assert_eq!(tokens.status(), PAIRING_EXPIRED);
    panel.connected.set(true);
    custody.handle(hello(), start + PAIRING_WAIT);
    assert!(http.calls.borrow().is_empty());

    panel.connected.set(false);
    custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, start);
    panel.connected.set(true);
    custody.handle(hello(), start + PAIRING_WAIT + Duration::from_secs(1));
    assert_eq!(tokens.status(), PAIRING_EXPIRED);
    assert!(http.calls.borrow().is_empty(), "an expired code is not redeemed at a late hello");
    assert!(panel.launcher.borrow().is_empty());
    assert!(!path.exists());
}

#[test]
fn a_waiting_pairing_that_fails_at_hello_follows_the_engine_that_said_hello() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("hello-webkit"));
    panel.webkit.set(false);
    panel.connected.set(false);
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    let start = Instant::now();
    custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, start);
    panel.connected.set(true);
    panel.webkit.set(true);
    http.fail(Failure::Unreachable);
    custody.handle(Request::Engine(Event::Connected { engine: "webkit".into(), page: None }), start + Duration::from_secs(3));
    assert_eq!(*panel.launcher.borrow(), vec!["secret-code-0123456789".to_string()]);
    assert_eq!(tokens.status(), UNREACHABLE);

    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("hello-authorize"));
    panel.webkit.set(false);
    panel.connected.set(false);
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, start);
    panel.connected.set(true);
    http.fail(Failure::Unreachable);
    let hello = Event::Connected { engine: "chromium".into(), page: Some(Page { class: PageClass::Authorize, origin: Some(ORIGIN.into()) }) };
    custody.handle(Request::Engine(hello), start + Duration::from_secs(3));
    assert!(panel.launcher.borrow().is_empty());
    assert_eq!(panel.sign_in_requests.get(), 1, "the login page in the hello is still handled");
    assert_eq!(tokens.status(), MISSING);
}

#[test]
fn sign_out_and_sign_in_again_drop_a_waiting_pairing() {
    for (name, request) in [("sign-out", Request::SignOut(None)), ("sign-in-again", Request::SignInAgain(None))] {
        let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary(&format!("drop-{name}")));
        panel.webkit.set(false);
        panel.connected.set(false);
        let tokens = Tokens::default();
        let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
        let start = Instant::now();
        custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, start);
        assert_eq!(tokens.status(), PAIRING_WAITS, "{name}");
        custody.handle(request, start + Duration::from_secs(1));
        assert_eq!(tokens.status(), NOT_SIGNED_IN, "{name}");

        panel.connected.set(true);
        http.answer(200, issued());
        custody.handle(Request::Engine(Event::Connected { engine: "chromium".into(), page: None }), start + Duration::from_secs(2));
        assert!(http.calls.borrow().is_empty(), "{name}: the code is not redeemed after it");
        assert!(panel.navigations.borrow().is_empty(), "{name}");
        assert_eq!(tokens.signed_in(), Some(false), "{name}");
        assert!(!path.exists(), "{name}");
    }
}

#[test]
fn installs_on_the_login_page_with_a_refreshed_token_and_caps_installs() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("install"));
    Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    assert_eq!(tokens.status(), SIGNED_IN);
    let start = Instant::now();

    http.answer(200, json!({"access_token": "access-2", "token_type": "Bearer", "expires_in": 1800}));
    custody.handle(authorize(), start);
    assert_eq!(http.urls(), vec![format!("{ORIGIN}/auth/token")]);
    assert!(http.calls.borrow()[0].1.contains("grant_type=refresh_token"));
    assert!(http.calls.borrow()[0].1.contains("client_id=http%3A%2F%2Fha.local%3A8123%2F"));
    assert_eq!(fragment(&panel.navigations.borrow()[0]).0["access_token"], "access-2");

    custody.handle(authorize(), start + Duration::from_secs(10));
    assert_eq!(http.calls.borrow().len(), 1, "a check younger than 30 s is reused");
    assert_eq!(fragment(&panel.navigations.borrow()[1]).0["expires_in"], 1790);

    custody.handle(authorize(), start + Duration::from_secs(20));
    assert_eq!(panel.navigations.borrow().len(), 2);
    assert_eq!(tokens.status(), INSTALL_LIMIT);

    custody.handle(Request::Engine(Event::PageLoaded(Page { class: PageClass::Dashboard, origin: Some(ORIGIN.into()) })), start + Duration::from_secs(30));
    custody.tick(start + Duration::from_secs(30) + CALM);
    http.answer(200, json!({"access_token": "access-3", "expires_in": 1800}));
    custody.handle(authorize(), start + Duration::from_secs(40) + CALM);
    assert_eq!(panel.navigations.borrow().len(), 3);
}

#[test]
fn ignores_the_login_page_of_another_origin() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("other"));
    let mut custody = Custody::new(&http, &panel, Tokens::default(), path);
    custody.handle(Request::Engine(Event::AuthorizeSeen { origin: "http://other.local:8123".into() }), Instant::now());
    assert_eq!(panel.sign_in_requests.get(), 0);
    assert!(http.calls.borrow().is_empty());
}

#[test]
fn a_revoked_token_is_dropped_and_sign_in_requests_are_capped() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("revoked"));
    Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    let start = Instant::now();
    http.answer(400, json!({"error": "invalid_grant"}));
    assert_eq!(tokens.signed_in(), Some(true));
    custody.handle(authorize(), start);
    assert!(!path.exists());
    assert_eq!(tokens.status(), REVOKED);
    assert_eq!(tokens.signed_in(), Some(true));
    assert_eq!(panel.sign_in_requests.get(), 1);
    assert!(panel.navigations.borrow().is_empty());
    for minute in 1..=5 {
        custody.handle(authorize(), start + Duration::from_secs(60 * minute));
    }
    assert_eq!(panel.sign_in_requests.get(), 3);
    custody.handle(authorize(), start + REQUEST_INTERVAL + Duration::from_secs(300));
    assert_eq!(panel.sign_in_requests.get(), 4);
    custody.handle(Request::ConnectionOpened, start + REQUEST_INTERVAL + Duration::from_secs(301));
    custody.handle(authorize(), start + REQUEST_INTERVAL + Duration::from_secs(302));
    assert_eq!(panel.sign_in_requests.get(), 5);
}

#[test]
fn a_refused_token_is_kept_without_asking_for_a_new_pairing() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("refused"));
    Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    http.answer(403, json!({"error": "access_denied"}));
    custody.handle(authorize(), Instant::now());
    assert!(path.exists());
    assert_eq!(tokens.status(), REFUSED);
    assert_eq!(panel.sign_in_requests.get(), 0);
}

#[test]
fn retries_an_unreachable_check_while_the_login_page_stays() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("retry"));
    Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path);
    let start = Instant::now();
    http.fail(Failure::Unreachable);
    custody.handle(authorize(), start);
    assert_eq!(tokens.status(), UNREACHABLE);
    panel.page.set(Some(PageClass::Authorize));
    http.answer(200, json!({"access_token": "access-2", "expires_in": 1800}));
    custody.tick(start + Duration::from_secs(10));
    assert!(panel.navigations.borrow().is_empty());
    custody.tick(start + RETRY);
    assert_eq!(panel.navigations.borrow().len(), 1);
    assert_eq!(tokens.status(), SIGNED_IN);
}

#[test]
fn stores_a_rotated_refresh_token() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("rotated"));
    Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    let mut custody = Custody::new(&http, &panel, Tokens::default(), path.clone());
    http.answer(200, json!({"access_token": "access-2", "refresh_token": "refresh-2", "expires_in": 1800}));
    custody.handle(authorize(), Instant::now());
    assert_eq!(Held::load(&path).unwrap().refresh_token, "refresh-2");
    assert_eq!(fragment(&panel.navigations.borrow()[0]).0["refresh_token"], "refresh-2");
}

#[test]
fn sign_in_again_revokes_deletes_and_restarts_for_a_new_pairing() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("again"));
    Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    http.answer(200, Value::Null);
    custody.handle(Request::SignInAgain(None), Instant::now());
    assert_eq!(http.urls(), vec![format!("{ORIGIN}/auth/revoke")]);
    assert_eq!(http.calls.borrow()[0].1, "token=refresh-1");
    assert!(!path.exists());
    assert_eq!(panel.restarts.get(), 1);
    assert_eq!(tokens.status(), NOT_SIGNED_IN);
    assert_eq!(tokens.signed_in(), Some(true));
    assert_eq!(Custody::new(&http, &panel, Tokens::default(), path).tokens.signed_in(), Some(true));
}

#[test]
fn the_signed_in_marker_survives_a_lost_sign_in_and_goes_with_the_key() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("marker"));
    let marker = path.with_file_name("signed-in");
    Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    assert!(marker.exists());
    assert_eq!(tokens.signed_in(), Some(true));
    fs::remove_file(&path).unwrap();
    let restarted = Tokens::default();
    let mut again = Custody::new(&http, &panel, restarted.clone(), path.clone());
    assert_eq!(restarted.signed_in(), Some(true));
    http.answer(200, Value::Null);
    again.handle(Request::SignOut(None), Instant::now());
    assert!(!marker.exists());
    assert_eq!(restarted.signed_in(), Some(false));
    custody.handle(Request::ConnectionOpened, Instant::now());
    assert_eq!(Custody::new(&http, &panel, Tokens::default(), path).tokens.signed_in(), Some(false));
}

#[test]
fn a_dashboard_that_stays_thirty_seconds_or_a_ready_dashboard_marks_a_sign_in() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("launcher"));
    panel.page.set(Some(PageClass::Dashboard));
    let tokens = Tokens::default();
    assert_eq!(tokens.signed_in(), None);
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path.clone());
    assert_eq!(tokens.signed_in(), Some(false));
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    let dashboard = |origin: &str| Request::Engine(Event::PageLoaded(Page { class: PageClass::Dashboard, origin: Some(origin.into()) }));
    let settled = |custody: &mut Custody<&FakeHttp, &FakePanel>, seconds: u64| {
        custody.tick(at(seconds));
        tokens.signed_in() == Some(true)
    };
    custody.handle(dashboard(ORIGIN), at(0));
    custody.handle(Request::Engine(Event::AuthorizeSeen { origin: ORIGIN.into() }), at(10));
    assert!(!settled(&mut custody, 40));
    for interruption in [Event::NavigationStarted, Event::Crashed, Event::Frozen, Event::Held, Event::BrowserExited, Event::Disconnected] {
        custody.handle(dashboard(ORIGIN), at(50));
        custody.handle(Request::Engine(interruption), at(60));
        assert!(!settled(&mut custody, 90));
    }
    custody.handle(dashboard(ORIGIN), at(100));
    custody.handle(Request::Engine(Event::PageLoaded(Page { class: PageClass::Error, origin: Some(ORIGIN.into()) })), at(110));
    assert!(!settled(&mut custody, 140));
    custody.handle(dashboard("https://other.local:8123"), at(150));
    assert!(!settled(&mut custody, 190));
    panel.home_assistant.set(false);
    custody.handle(dashboard(ORIGIN), at(200));
    panel.home_assistant.set(true);
    assert!(!settled(&mut custody, 240));
    custody.handle(dashboard(ORIGIN), at(300));
    custody.handle(Request::Engine(Event::Pong(1)), at(310));
    custody.handle(Request::Engine(Event::StartOk), at(320));
    panel.keyed.set(false);
    assert!(!settled(&mut custody, 330));
    panel.keyed.set(true);
    panel.home_assistant.set(false);
    assert!(!settled(&mut custody, 340));
    panel.home_assistant.set(true);
    panel.page.set(Some(PageClass::Authorize));
    assert!(!settled(&mut custody, 350));
    panel.page.set(Some(PageClass::Dashboard));
    assert!(settled(&mut custody, 360));
    assert!(path.with_file_name("signed-in").exists());
    custody.handle(dashboard(ORIGIN), at(400));
    custody.handle(Request::SignOut(None), at(410));
    assert!(!settled(&mut custody, 440));
    assert!(!path.with_file_name("signed-in").exists());

    let (restarted_panel, restarted_path) = (FakePanel::default(), temporary("launcher-restarted"));
    restarted_panel.page.set(Some(PageClass::Dashboard));
    restarted_panel.home_assistant.set(false);
    let restarted_tokens = Tokens::default();
    let mut restarted = Custody::new(&http, &restarted_panel, restarted_tokens.clone(), restarted_path.clone());
    let page = Page { class: PageClass::Dashboard, origin: Some(ORIGIN.into()) };
    restarted.handle(Request::Engine(Event::Connected { engine: "webkit".into(), page: Some(page.clone()) }), at(0));
    restarted.tick(at(30));
    assert_eq!(restarted_tokens.signed_in(), Some(false));
    restarted_panel.home_assistant.set(true);
    restarted.tick(at(40));
    assert_eq!(restarted_tokens.signed_in(), Some(true));
    assert!(restarted_path.with_file_name("signed-in").exists());

    let (resumed_panel, resumed_path) = (FakePanel::default(), temporary("launcher-resumed"));
    resumed_panel.page.set(Some(PageClass::Dashboard));
    let resumed_tokens = Tokens::default();
    let mut resumed = Custody::new(&http, &resumed_panel, resumed_tokens.clone(), resumed_path.clone());
    resumed.resume(Some(&Page { class: PageClass::Error, origin: Some(ORIGIN.into()) }), at(0));
    resumed.tick(at(30));
    assert_eq!(resumed_tokens.signed_in(), Some(false));
    resumed.resume(Some(&page), at(30));
    resumed.tick(at(59));
    assert_eq!(resumed_tokens.signed_in(), Some(false));
    resumed.tick(at(60));
    assert_eq!(resumed_tokens.signed_in(), Some(true));

    let (seen_panel, seen_path) = (FakePanel::default(), temporary("launcher-seen"));
    seen_panel.page.set(Some(PageClass::Dashboard));
    let seen_tokens = Tokens::default();
    let mut seen = Custody::new(&http, &seen_panel, seen_tokens.clone(), seen_path);
    seen.tick(at(0));
    seen_panel.home_assistant.set(false);
    seen.handle(Request::Engine(Event::Connected { engine: "webkit".into(), page: Some(page.clone()) }), at(10));
    seen.resume(Some(&page), at(10));
    seen.handle(dashboard(ORIGIN), at(20));
    seen_panel.home_assistant.set(true);
    seen.tick(at(60));
    assert_eq!(seen_tokens.signed_in(), Some(false));

    let (ready_panel, ready_path) = (FakePanel::default(), temporary("launcher-ready"));
    let ready_tokens = Tokens::default();
    let mut ready = Custody::new(&http, &ready_panel, ready_tokens.clone(), ready_path.clone());
    ready.handle(Request::Engine(Event::DashboardReady), Instant::now());
    assert_eq!(ready_tokens.signed_in(), Some(false));
    ready_panel.page.set(Some(PageClass::Dashboard));
    ready.handle(Request::Engine(Event::DashboardReady), Instant::now());
    assert_eq!(ready_tokens.signed_in(), Some(true));
    assert!(ready_path.with_file_name("signed-in").exists());
}

#[test]
fn a_marker_without_an_api_key_is_removed_at_start() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("unkeyed"));
    let marker = path.with_file_name("signed-in");
    Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    panel.keyed.set(false);
    let tokens = Tokens::default();
    Custody::new(&http, &panel, tokens.clone(), path.clone());
    assert!(!marker.exists());
    assert_eq!(tokens.signed_in(), Some(false));
    fs::write(&marker, "1\n").unwrap();
    let restarted = Tokens::default();
    Custody::new(&http, &panel, restarted.clone(), path);
    assert!(!marker.exists());
    assert_eq!(restarted.signed_in(), Some(false));
}

#[test]
fn a_held_sign_in_for_another_origin_is_not_installed() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("moved"));
    Held { origin: "http://old.local:8123".into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path);
    custody.handle(authorize(), Instant::now());
    assert!(http.calls.borrow().is_empty());
    assert_eq!(tokens.status(), OTHER_ORIGIN);
}

#[test]
fn a_broken_tokens_file_counts_as_no_sign_in() {
    let path = temporary("broken");
    fs::write(&path, "{\"origin\":\"ftp://x\",\"refresh_token\":\"r\"}").unwrap();
    assert_eq!(Held::load(&path), None);
    fs::write(&path, "not json").unwrap();
    assert_eq!(Held::load(&path), None);
}

#[test]
fn a_lost_pairing_answer_asks_for_a_new_pairing_instead_of_the_launcher() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("lost"));
    http.fail(Failure::Lost);
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path);
    custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, Instant::now());
    assert!(panel.launcher.borrow().is_empty());
    assert_eq!(panel.sign_in_requests.get(), 1);
    assert_eq!(tokens.status(), ANSWER_LOST);
}

#[test]
fn a_refused_token_is_not_checked_again_until_a_new_pairing() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("refused-once"));
    Held { origin: ORIGIN.into(), refresh_token: "refresh-1".into() }.store(&path).unwrap();
    let mut custody = Custody::new(&http, &panel, Tokens::default(), path);
    let start = Instant::now();
    http.answer(403, json!({"error": "access_denied"}));
    custody.handle(authorize(), start);
    custody.handle(authorize(), start + Duration::from_secs(600));
    custody.tick(start + Duration::from_secs(700));
    assert_eq!(http.calls.borrow().len(), 1);
    http.answer(200, issued());
    custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, start + Duration::from_secs(800));
    assert_eq!(panel.navigations.borrow().len(), 1);
}

#[test]
fn repeats_a_fresh_install_while_the_launcher_shows_until_the_pair_page_loads() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("pending"));
    http.answer(200, issued());
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path);
    let start = Instant::now();
    custody.handle(Request::Pair { secret: "secret-code-0123456789".into(), link: link() }, start);
    assert_eq!(panel.navigations.borrow().len(), 1);
    assert_eq!(tokens.status(), SIGNED_IN);
    custody.handle(Request::Engine(Event::Connected { engine: "webkit".into(), page: Some(Page { class: PageClass::Local, origin: None }) }), start + Duration::from_secs(2));
    assert_eq!(panel.navigations.borrow().len(), 2);
    panel.page.set(Some(PageClass::Local));
    http.answer(200, json!({"access_token": "access-2", "expires_in": 1800}));
    http.answer(200, json!({"access_token": "access-3", "expires_in": 1800}));
    for step in 1..=3 {
        custody.tick(start + RETRY * step);
    }
    assert_eq!(panel.navigations.borrow().len(), 4);
    custody.handle(Request::Engine(Event::PageLoaded(Page { class: PageClass::HandOver, origin: Some(ORIGIN.into()) })), start + RETRY * 5);
    panel.page.set(Some(PageClass::Dashboard));
    custody.tick(start + RETRY * 7);
    custody.tick(start + RETRY * 9);
    assert_eq!(panel.navigations.borrow().len(), 4);
}

#[test]
fn sign_out_revokes_a_sign_in_taken_before_the_thread_loaded_it() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("taken"));
    let mut custody = Custody::new(&http, &panel, Tokens::default(), path);
    http.answer(200, Value::Null);
    custody.handle(Request::SignOut(Some(Held { origin: ORIGIN.into(), refresh_token: "refresh-9".into() })), Instant::now());
    assert_eq!(http.urls(), vec![format!("{ORIGIN}/auth/revoke")]);
    assert_eq!(http.calls.borrow()[0].1, "token=refresh-9");
}

#[test]
fn a_refused_dashboard_url_is_reported() {
    let (http, panel, path) = (FakeHttp::default(), FakePanel::default(), temporary("url"));
    let tokens = Tokens::default();
    let mut custody = Custody::new(&http, &panel, tokens.clone(), path);
    custody.handle(Request::UrlRefused, Instant::now());
    assert_eq!(tokens.status(), OTHER_ORIGIN);
}

#[test]
fn curl_exit_codes_give_the_reach_of_home_assistant() {
    assert_eq!(reach_from(Some(0), b"1"), Reach::Answered);
    for code in [6, 7] {
        assert_eq!(reach_from(Some(code), b"0"), Reach::Unreachable, "{code}");
    }
    for code in [51, 60, 83, 90, 91] {
        assert_eq!(reach_from(Some(code), b"1"), Reach::Certificate, "{code}");
    }
    for code in [35, 52, 56, 58, 63, 77] {
        assert_eq!(reach_from(Some(code), b"1"), Reach::Unknown, "{code}");
    }
    assert_eq!(reach_from(None, b""), Reach::Unknown);
}

#[test]
fn a_timeout_is_unreachable_only_without_a_connection() {
    assert_eq!(reach_from(Some(28), b"0"), Reach::Unreachable);
    assert_eq!(reach_from(Some(28), b"1"), Reach::Unknown);
    assert_eq!(reach_from(Some(28), b""), Reach::Unknown);
}

#[test]
fn a_refused_certificate_counts_only_with_trusted_time() {
    assert_eq!(trusted_reach(Reach::Certificate, true), Reach::Certificate);
    assert_eq!(trusted_reach(Reach::Certificate, false), Reach::Unknown);
    assert_eq!(trusted_reach(Reach::Unreachable, false), Reach::Unreachable);
    assert_eq!(trusted_reach(Reach::Answered, false), Reach::Answered);
}

#[test]
fn only_the_dashboard_origin_is_probed() {
    assert_eq!(probe(DASHBOARD, "http://other.local:8123"), None);
    assert_eq!(probe("not a url", ORIGIN), None);
}
