use std::time::{Duration, Instant};

use serde_json::Value;

use crate::clock::ClockStyle;
use crate::screen::{Situation, Sleep, SIGNED_OUT_HELP};
use crate::strings::Language;

const MAX_SSID: usize = 32;
const MAX_SHOWN: usize = 64;
const MAX_KEYWORD: usize = 32;
const MAX_ZONE: usize = 128;
const MAX_IN_RANGE: usize = 20;
const ELLIPSIS: char = '\u{2026}';
const DASHBOARD_SETTLED: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub ssid: String,
    pub signal_dbm: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub name: String,
    pub version: String,
    pub language: Option<String>,
    pub wifi_configured: bool,
    pub wifi_connected: bool,
    pub ssid: Option<String>,
    pub signal_dbm: Option<i64>,
    pub address: Option<String>,
    pub in_range: Vec<Network>,
    pub api_key: bool,
    pub home_assistant_connected: bool,
    pub signed_in: Option<bool>,
    pub time_synchronized: bool,
    pub zone: Option<String>,
    pub display_on: bool,
    pub sleep: Sleep,
    pub dark_room: bool,
    pub clock_style: ClockStyle,
    pub update_state: String,
    pub overheating: bool,
    pub storage_problem: bool,
    pub browser_page: Option<String>,
    pub browser_failing: bool,
    pub browser_stalled: bool,
    pub browser_certificate: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Signal {
    Strong,
    Good,
    Weak,
}

impl Signal {
    pub fn from_dbm(dbm: i64) -> Signal {
        match dbm {
            -55.. => Signal::Strong,
            -67..=-56 => Signal::Good,
            _ => Signal::Weak,
        }
    }

    pub fn bars(self) -> usize {
        match self {
            Signal::Strong => 3,
            Signal::Good => 2,
            Signal::Weak => 1,
        }
    }
}

fn raw<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str).filter(|text| !text.is_empty())
}

fn shown(value: &Value, pointer: &str, max: usize) -> Option<String> {
    let text = raw(value, pointer)?;
    match text.char_indices().nth(max) {
        None => Some(text.to_string()),
        Some(_) => Some(text.chars().take(max - 1).collect::<String>().trim_end().chars().chain([ELLIPSIS]).collect()),
    }
}

fn keyword(value: &Value, pointer: &str) -> Option<String> {
    raw(value, pointer).map(|text| text.chars().take(MAX_KEYWORD).collect())
}

fn dbm(value: Option<&Value>) -> Option<i64> {
    value.and_then(Value::as_f64).map(|dbm| dbm.round() as i64)
}

fn flag(value: &Value, pointer: &str) -> bool {
    value.pointer(pointer).and_then(Value::as_bool).unwrap_or(false)
}

impl Facts {
    pub fn parse(line: &str) -> Option<Facts> {
        let value: Value = serde_json::from_str(line).ok()?;
        if value.get("type").and_then(Value::as_str) != Some("state") {
            return None;
        }
        let in_range = value
            .pointer("/wifi/in_range")
            .and_then(Value::as_array)
            .map(|networks| {
                networks
                    .iter()
                    .filter_map(|network| {
                        Some(Network { ssid: shown(network, "/ssid", MAX_SSID)?, signal_dbm: dbm(network.get("signal_dbm")) })
                    })
                    .take(MAX_IN_RANGE)
                    .collect()
            })
            .unwrap_or_default();
        Some(Facts {
            name: shown(&value, "/panel/name", MAX_SHOWN).unwrap_or_default(),
            version: shown(&value, "/panel/version", MAX_SHOWN).unwrap_or_default(),
            language: keyword(&value, "/panel/language"),
            wifi_configured: flag(&value, "/wifi/configured"),
            wifi_connected: flag(&value, "/wifi/connected"),
            ssid: shown(&value, "/wifi/ssid", MAX_SSID).or_else(|| shown(&value, "/wifi/network", MAX_SSID)),
            signal_dbm: dbm(value.pointer("/wifi/signal_dbm")),
            address: shown(&value, "/wifi/address", MAX_SHOWN),
            in_range,
            api_key: flag(&value, "/home_assistant/api_key"),
            home_assistant_connected: flag(&value, "/home_assistant/connected"),
            signed_in: value.pointer("/home_assistant/signed_in").and_then(Value::as_bool),
            time_synchronized: flag(&value, "/time/synchronized"),
            zone: raw(&value, "/time/zone")
                .filter(|zone| zone.len() <= MAX_ZONE && zone.bytes().all(|byte| byte.is_ascii_graphic()))
                .map(str::to_string),
            display_on: flag(&value, "/display/on"),
            sleep: value.pointer("/display/sleep").and_then(Value::as_str).map_or(Sleep::None, Sleep::from_name),
            dark_room: flag(&value, "/display/dark_room"),
            clock_style: value.pointer("/display/clock_style").and_then(Value::as_str).map_or(ClockStyle::Digits, ClockStyle::from_key),
            update_state: keyword(&value, "/update/state").unwrap_or_default(),
            overheating: flag(&value, "/problems/overheating"),
            storage_problem: flag(&value, "/problems/storage"),
            browser_page: keyword(&value, "/browser/page"),
            browser_failing: flag(&value, "/browser/failing"),
            browser_stalled: flag(&value, "/browser/stalled"),
            browser_certificate: flag(&value, "/browser/certificate"),
        })
    }

    pub fn language(&self, chosen: Language) -> Language {
        self.language.as_deref().and_then(Language::from_code).unwrap_or(chosen)
    }

    pub fn signal(&self) -> Option<Signal> {
        self.signal_dbm.filter(|_| self.wifi_connected).map(Signal::from_dbm)
    }

    pub fn updating(&self) -> bool {
        matches!(self.update_state.as_str(), "downloading" | "installing")
    }

    pub fn setup(&self) -> bool {
        !self.wifi_configured || !self.api_key || self.signed_in == Some(false)
    }

    pub fn signed_out(&self) -> bool {
        self.api_key && self.signed_in == Some(true) && matches!(self.browser_page.as_deref(), Some("authorize" | "hand-over"))
    }

    pub fn error_page(&self) -> bool {
        matches!(self.browser_page.as_deref(), Some("error" | "certificate-error"))
    }

    pub fn dashboard_problem(&self) -> bool {
        self.error_page() || self.browser_certificate || (self.browser_page.is_none() && (self.browser_failing || self.browser_stalled))
    }

    pub fn page_over_setup(&self) -> bool {
        match self.browser_page.as_deref() {
            Some("dashboard") => true,
            Some(_) if self.error_page() => self.api_key && self.wifi_configured,
            _ => false,
        }
    }
}

#[derive(Default)]
pub struct Tracker {
    wifi_down_since: Option<Instant>,
    signed_out_since: Option<Instant>,
    signed_in_before: Option<bool>,
    first_sign_in: bool,
    first_sign_in_on_dashboard: Option<Instant>,
}

impl Tracker {
    pub fn situation(&mut self, facts: &Facts, now: Instant) -> Situation {
        if facts.wifi_connected || !facts.wifi_configured {
            self.wifi_down_since = None;
        } else if self.wifi_down_since.is_none() {
            self.wifi_down_since = Some(now);
        }
        let first_sign_in = self.latch_first_sign_in(facts, now);
        let facts = &if first_sign_in { Facts { signed_in: Some(false), ..facts.clone() } } else { facts.clone() };
        if !facts.signed_out() {
            self.signed_out_since = None;
        } else if self.signed_out_since.is_none() {
            self.signed_out_since = Some(now);
        }
        Situation {
            updating: facts.updating(),
            setup: facts.setup(),
            sleep: facts.sleep,
            wifi_down_for: self.wifi_down_since.map(|since| now.saturating_duration_since(since)),
            signed_out: self.signed_out_since.is_some(),
            signed_out_help: self.signed_out_since.is_some_and(|since| now.saturating_duration_since(since) >= SIGNED_OUT_HELP),
            dashboard_problem: facts.dashboard_problem(),
            dashboard_loaded: facts.browser_page.is_some(),
            page_over_setup: facts.page_over_setup(),
            ..Situation::default()
        }
    }

    fn latch_first_sign_in(&mut self, facts: &Facts, now: Instant) -> bool {
        let on_dashboard = facts.browser_page.as_deref() == Some("dashboard");
        if facts.signed_in == Some(true) && self.signed_in_before == Some(false) {
            self.first_sign_in = true;
            self.first_sign_in_on_dashboard = on_dashboard.then_some(now);
        }
        let settled = self.first_sign_in_on_dashboard.is_some_and(|since| now.saturating_duration_since(since) >= DASHBOARD_SETTLED);
        if facts.signed_in == Some(false) || settled || (on_dashboard && self.first_sign_in_on_dashboard.is_none()) {
            self.first_sign_in = false;
        }
        if !self.first_sign_in || !on_dashboard {
            self.first_sign_in_on_dashboard = None;
        }
        if facts.signed_in.is_some() {
            self.signed_in_before = facts.signed_in;
        }
        self.first_sign_in
    }

    pub fn next_change(&self, now: Instant) -> Option<Duration> {
        let left = |since: Option<Instant>, limit: Duration| limit.checked_sub(now.saturating_duration_since(since?));
        [left(self.wifi_down_since, crate::screen::WIFI_GRACE), left(self.signed_out_since, SIGNED_OUT_HELP)].into_iter().flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{choose, Screen};

    const STATE: &str = r#"{"type":"state","panel":{"name":"WallView A1B2","node":"wallview-a1b2","version":"2026.12.1"},
        "wifi":{"configured":true,"connected":true,"ssid":"HomeNet","signal_dbm":-58.0,"address":"192.0.2.41",
        "in_range":[{"ssid":"HomeNet","signal_dbm":-58},{"ssid":"Office","signal_dbm":null}]},
        "home_assistant":{"origin":null,"api_key":true,"connected":true},
        "time":{"synchronized":true,"source":"ntp","boot_epoch":null,"zone":"CET-1CEST,M3.5.0,M10.5.0/3"},
        "display":{"on":true},"update":{"state":"idle","version":null,"progress":null,"detail":null,"result_id":null},
        "problems":{"temperature_sensor":false,"overheating":false,"storage":false},
        "browser":{"connected":true,"page":"dashboard"}}"#;

    #[test]
    fn reads_the_agent_state() {
        let facts = Facts::parse(STATE).unwrap();
        assert_eq!(facts.name, "WallView A1B2");
        assert_eq!(facts.ssid.as_deref(), Some("HomeNet"));
        assert_eq!(facts.signal(), Some(Signal::Good));
        assert_eq!(facts.in_range[1], Network { ssid: "Office".into(), signal_dbm: None });
        assert_eq!(facts.zone.as_deref(), Some("CET-1CEST,M3.5.0,M10.5.0/3"));
        assert!(facts.api_key && facts.home_assistant_connected && facts.time_synchronized && facts.display_on);
        assert!(!facts.setup() && !facts.updating());
        assert_eq!(facts.browser_page.as_deref(), Some("dashboard"));
    }

    #[test]
    fn a_loaded_page_uncovers_the_browser() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        let loaded = Facts::parse(STATE).unwrap();
        assert_eq!(choose(&tracker.situation(&loaded, now)), Screen::Dashboard);
        let authorize = Facts { browser_page: Some("authorize".into()), ..loaded.clone() };
        assert_eq!(choose(&tracker.situation(&authorize, now)), Screen::Dashboard);
        let gone = Facts::parse(&STATE.replace(r#""page":"dashboard""#, r#""page":null"#)).unwrap();
        assert_eq!(choose(&tracker.situation(&gone, now)), Screen::Boot);
    }

    fn signed_in(state: &str) -> String {
        state.replace(r#""connected":true},"#, r#""connected":true,"signed_in":true},"#)
    }

    #[test]
    fn reads_the_sign_in_and_browser_problems() {
        let facts = Facts::parse(STATE).unwrap();
        assert_eq!(facts.signed_in, None);
        assert!(!facts.browser_failing && !facts.browser_stalled && !facts.browser_certificate);
        let problems =
            signed_in(STATE).replace(r#""page":"dashboard"}"#, r#""page":"error","failing":true,"stalled":true,"certificate":true}"#);
        let facts = Facts::parse(&problems).unwrap();
        assert_eq!(facts.signed_in, Some(true));
        assert!(facts.browser_failing && facts.browser_stalled && facts.browser_certificate);
        let never = STATE.replace(r#""connected":true},"#, r#""connected":true,"signed_in":false},"#);
        assert_eq!(Facts::parse(&never).unwrap().signed_in, Some(false));
    }

    #[test]
    fn a_panel_never_signed_in_is_in_setup() {
        let facts = Facts::parse(STATE).unwrap();
        assert!(!facts.setup());
        assert!(Facts { signed_in: Some(false), ..facts.clone() }.setup());
        assert!(!Facts { signed_in: Some(true), ..facts }.setup());
    }

    #[test]
    fn the_login_page_after_a_sign_in_is_signed_out() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        let login = Facts { browser_page: Some("authorize".into()), ..Facts::parse(&signed_in(STATE)).unwrap() };
        assert_eq!(choose(&tracker.situation(&login, now)), Screen::SignedOut);
        let unknown = Facts { signed_in: None, ..login.clone() };
        assert_eq!(choose(&Tracker::default().situation(&unknown, now)), Screen::Dashboard);
        let never = Facts { signed_in: Some(false), ..login.clone() };
        assert_eq!(choose(&Tracker::default().situation(&never, now)), Screen::Setup);
        let no_key = Facts { api_key: false, ..login };
        assert_eq!(choose(&Tracker::default().situation(&no_key, now)), Screen::Setup);
    }

    #[test]
    fn signed_out_offers_help_after_two_minutes() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let login = Facts { browser_page: Some("authorize".into()), ..Facts::parse(&signed_in(STATE)).unwrap() };
        assert!(!tracker.situation(&login, start).signed_out_help);
        assert_eq!(tracker.next_change(start + Duration::from_secs(20)), Some(Duration::from_secs(100)));
        let hand_over = Facts { browser_page: Some("hand-over".into()), ..login.clone() };
        assert!(tracker.situation(&hand_over, start + Duration::from_secs(60)).signed_out);
        assert!(!tracker.situation(&login, start + Duration::from_secs(119)).signed_out_help);
        assert!(tracker.situation(&login, start + Duration::from_secs(120)).signed_out_help);
        let back = Facts { browser_page: Some("dashboard".into()), ..login.clone() };
        assert!(!tracker.situation(&back, start + Duration::from_secs(121)).signed_out);
        assert_eq!(tracker.next_change(start + Duration::from_secs(121)), None);
        let again = tracker.situation(&login, start + Duration::from_secs(122));
        assert!(again.signed_out && !again.signed_out_help);
    }

    #[test]
    fn the_first_sign_in_stays_in_setup_until_the_dashboard() {
        let now = Instant::now();
        let step_three = Facts { signed_in: Some(false), ..Facts::parse(&signed_in(STATE)).unwrap() };
        for first in ["authorize", "local"] {
            let mut tracker = Tracker::default();
            let page = |page: &str, marker: bool| Facts { browser_page: Some(page.into()), signed_in: Some(marker), ..step_three.clone() };
            let screen = |tracker: &mut Tracker, facts: &Facts| crate::screen::service_screen(&tracker.situation(facts, now));
            assert_eq!(screen(&mut tracker, &page(first, false)), Screen::Setup);
            for (shown, expected) in
                [(first, Screen::Setup), ("hand-over", Screen::Setup), ("dashboard", Screen::Dashboard), ("authorize", Screen::SignedOut)]
            {
                let situation = tracker.situation(&page(shown, true), now);
                assert_eq!(crate::screen::service_screen(&situation), expected, "{first} then {shown}");
                assert!(!situation.signed_out_help);
            }
        }
    }

    #[test]
    fn a_first_sign_in_back_on_the_login_page_without_a_dashboard_stays_in_setup() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        let page = |page: &str, marker: bool| Facts {
            browser_page: Some(page.into()),
            signed_in: Some(marker),
            ..Facts::parse(&signed_in(STATE)).unwrap()
        };
        tracker.situation(&page("authorize", false), now);
        for shown in ["hand-over", "authorize"] {
            assert_eq!(crate::screen::service_screen(&tracker.situation(&page(shown, true), now)), Screen::Setup, "{shown}");
        }
        assert_eq!(tracker.next_change(now), None);
    }

    #[test]
    fn the_first_sign_in_survives_an_agent_restart_a_browser_restart_and_an_error_page() {
        let now = Instant::now();
        let base = Facts::parse(&signed_in(STATE)).unwrap();
        let state =
            |page: Option<&str>, marker: Option<bool>| Facts { browser_page: page.map(Into::into), signed_in: marker, ..base.clone() };
        let mut tracker = Tracker::default();
        let mut screen = |facts: Facts| crate::screen::service_screen(&tracker.situation(&facts, now));
        assert_eq!(screen(state(Some("authorize"), Some(false))), Screen::Setup);
        assert_eq!(screen(state(None, Some(true))), Screen::Setup);
        assert_eq!(screen(state(Some("error"), Some(true))), Screen::DashboardProblem);
        assert_eq!(screen(state(Some("authorize"), None)), Screen::Setup);
        assert_eq!(screen(state(Some("authorize"), Some(true))), Screen::Setup);
        assert_eq!(screen(state(Some("hand-over"), Some(true))), Screen::Setup);
        assert_eq!(screen(state(Some("dashboard"), Some(true))), Screen::Dashboard);
        assert_eq!(screen(state(Some("authorize"), Some(true))), Screen::SignedOut);
    }

    #[test]
    fn a_first_sign_in_on_a_dashboard_about_to_leave_stays_in_setup() {
        let start = Instant::now();
        let base = Facts::parse(&signed_in(STATE)).unwrap();
        let page = |page: &str, marker: bool| Facts { browser_page: Some(page.into()), signed_in: Some(marker), ..base.clone() };
        let mut tracker = Tracker::default();
        let mut screen =
            |facts: Facts, seconds: u64| crate::screen::service_screen(&tracker.situation(&facts, start + Duration::from_secs(seconds)));
        assert_eq!(screen(page("dashboard", false), 0), Screen::Dashboard);
        assert_eq!(screen(page("dashboard", true), 1), Screen::Dashboard);
        assert_eq!(screen(page("hand-over", true), 2), Screen::Setup);
        assert_eq!(screen(page("dashboard", true), 3), Screen::Dashboard);
        assert_eq!(screen(page("authorize", true), 4), Screen::SignedOut);
    }

    #[test]
    fn a_first_sign_in_on_a_dashboard_survives_an_agent_restart_and_ends_after_an_error_page() {
        let now = Instant::now();
        let base = Facts::parse(&signed_in(STATE)).unwrap();
        let page = |page: &str, marker: Option<bool>| Facts { browser_page: Some(page.into()), signed_in: marker, ..base.clone() };
        let run = |steps: &[(&str, Option<bool>)]| {
            let mut tracker = Tracker::default();
            steps.iter().map(|(shown, marker)| crate::screen::service_screen(&tracker.situation(&page(shown, *marker), now))).last()
        };
        let restarted = [("dashboard", Some(false)), ("dashboard", Some(true)), ("dashboard", None), ("hand-over", None)];
        assert_eq!(run(&restarted), Some(Screen::Setup));
        let errored = [
            ("dashboard", Some(false)),
            ("dashboard", Some(true)),
            ("error", Some(true)),
            ("dashboard", Some(true)),
            ("authorize", Some(true)),
        ];
        assert_eq!(run(&errored), Some(Screen::SignedOut));
    }

    #[test]
    fn a_marker_written_on_a_settled_dashboard_ends_the_first_sign_in() {
        let start = Instant::now();
        let base = Facts::parse(&signed_in(STATE)).unwrap();
        let page = |page: &str, marker: bool| Facts { browser_page: Some(page.into()), signed_in: Some(marker), ..base.clone() };
        for (left, expected) in [(10, Screen::SignedOut), (9, Screen::Setup)] {
            let mut tracker = Tracker::default();
            tracker.situation(&page("dashboard", false), start);
            tracker.situation(&page("dashboard", true), start);
            let situation = tracker.situation(&page("authorize", true), start + Duration::from_secs(left));
            assert_eq!(crate::screen::service_screen(&situation), expected, "{left} s");
        }
        let mut tracker = Tracker::default();
        tracker.situation(&page("dashboard", false), start);
        tracker.situation(&page("dashboard", true), start);
        tracker.situation(&page("dashboard", true), start + Duration::from_secs(10));
        let situation = tracker.situation(&page("authorize", true), start + Duration::from_secs(11));
        assert_eq!(crate::screen::service_screen(&situation), Screen::SignedOut);
    }

    #[test]
    fn an_error_page_wins_over_setup_only_with_wifi_and_a_key() {
        let error = Facts { browser_page: Some("error".into()), signed_in: Some(false), ..Facts::parse(&signed_in(STATE)).unwrap() };
        assert!(error.page_over_setup());
        assert!(!Facts { api_key: false, ..error.clone() }.page_over_setup());
        assert!(!Facts { wifi_configured: false, ..error }.page_over_setup());
    }

    #[test]
    fn the_pair_page_after_a_sign_in_starts_signed_out() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let dashboard = Facts::parse(&signed_in(STATE)).unwrap();
        tracker.situation(&dashboard, start);
        let hand_over = Facts { browser_page: Some("hand-over".into()), ..dashboard.clone() };
        let situation = tracker.situation(&hand_over, start + Duration::from_secs(1));
        assert_eq!(choose(&situation), Screen::SignedOut);
        assert!(!situation.signed_out_help);
        assert_eq!(tracker.next_change(start + Duration::from_secs(1)), Some(SIGNED_OUT_HELP));
        assert_eq!(choose(&tracker.situation(&dashboard, start + Duration::from_secs(2))), Screen::Dashboard);
        let restarted = Tracker::default().situation(&hand_over, start);
        assert_eq!(crate::screen::service_screen(&restarted), Screen::SignedOut);
    }

    #[test]
    fn only_a_dashboard_or_an_error_page_wins_over_setup() {
        let loaded = Facts::parse(&signed_in(STATE)).unwrap();
        for signed_in in [None, Some(true), Some(false)] {
            for (api_key, wifi_configured) in [(false, true), (true, false), (false, false), (true, true)] {
                let facts = Facts { api_key, wifi_configured, signed_in, ..loaded.clone() };
                for page in ["authorize", "hand-over", "local"] {
                    assert!(!Facts { browser_page: Some(page.into()), ..facts.clone() }.page_over_setup(), "{page} {facts:?}");
                }
                assert!(!Facts { browser_page: None, ..facts.clone() }.page_over_setup());
                assert!(Facts { browser_page: Some("dashboard".into()), ..facts.clone() }.page_over_setup());
            }
        }
        let key_cleared = Facts { api_key: false, browser_page: Some("authorize".into()), ..loaded };
        for signed_in in [None, Some(true)] {
            let situation = Tracker::default().situation(&Facts { signed_in, ..key_cleared.clone() }, Instant::now());
            assert_eq!(crate::screen::service_screen(&situation), Screen::Setup, "{signed_in:?}");
        }
    }

    #[test]
    fn the_earlier_deadline_comes_first() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let login = Facts { browser_page: Some("authorize".into()), ..Facts::parse(&signed_in(STATE)).unwrap() };
        tracker.situation(&login, start);
        let lost = Facts { wifi_connected: false, ..login };
        tracker.situation(&lost, start + Duration::from_secs(110));
        assert_eq!(tracker.next_change(start + Duration::from_secs(110)), Some(Duration::from_secs(10)));
        assert_eq!(tracker.next_change(start + Duration::from_secs(121)), Some(Duration::from_secs(9)));
    }

    #[test]
    fn error_pages_and_browser_problems_are_a_dashboard_problem() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        let loaded = Facts::parse(&signed_in(STATE)).unwrap();
        assert_eq!(choose(&tracker.situation(&loaded, now)), Screen::Dashboard);
        let cases = [
            Facts { browser_page: Some("error".into()), ..loaded.clone() },
            Facts { browser_page: Some("certificate-error".into()), ..loaded.clone() },
            Facts { browser_page: None, browser_failing: true, ..loaded.clone() },
            Facts { browser_page: None, browser_stalled: true, ..loaded.clone() },
            Facts { browser_page: Some("error".into()), browser_certificate: true, ..loaded.clone() },
        ];
        for facts in cases {
            assert_eq!(choose(&tracker.situation(&facts, now)), Screen::DashboardProblem, "{facts:?}");
        }
        for showing in ["dashboard", "authorize", "local"] {
            let late = Facts { browser_page: Some(showing.into()), browser_stalled: true, browser_failing: true, ..loaded.clone() };
            assert!(!late.dashboard_problem(), "{late:?}");
        }
        let waiting = Facts { browser_page: None, browser_stalled: true, signed_in: Some(false), ..loaded };
        assert_eq!(choose(&tracker.situation(&waiting, now)), Screen::Setup);
    }

    #[test]
    fn names_the_configured_network_while_disconnected() {
        let lost = STATE.replace(r#""connected":true,"ssid":"HomeNet""#, r#""connected":false,"network":"HomeNet","ssid":null"#);
        let facts = Facts::parse(&lost).unwrap();
        assert_eq!(facts.ssid.as_deref(), Some("HomeNet"));
        assert_eq!(facts.signal(), None);
    }

    #[test]
    fn empty_texts_are_missing() {
        let facts = Facts::parse(&STATE.replace(r#""address":"192.0.2.41""#, r#""address":"""#)).unwrap();
        assert_eq!(facts.address, None);
    }

    #[test]
    fn long_texts_are_capped() {
        let long = |length: usize| "ř".repeat(length);
        let in_range: Vec<String> = (0..30).map(|index| format!(r#"{{"ssid":"N{index}{}","signal_dbm":-60}}"#, "n".repeat(40))).collect();
        let state = STATE
            .replace("WallView A1B2", &long(70))
            .replace("2026.12.1", &"9".repeat(80))
            .replace(r#""ssid":"HomeNet","signal_dbm":-58.0"#, &format!(r#""ssid":"{}","signal_dbm":-58.0"#, long(33)))
            .replace("192.0.2.41", &"f".repeat(64))
            .replace(r#"[{"ssid":"HomeNet","signal_dbm":-58},{"ssid":"Office","signal_dbm":null}]"#, &format!("[{}]", in_range.join(",")))
            .replace(r#""state":"idle""#, &format!(r#""state":"{}""#, "x".repeat(40)))
            .replace(r#""page":"dashboard""#, &format!(r#""page":"{}""#, "p".repeat(40)));
        let facts = Facts::parse(&state).unwrap();
        assert_eq!(facts.name, format!("{}\u{2026}", long(63)));
        assert_eq!(facts.version, format!("{}\u{2026}", "9".repeat(63)));
        assert_eq!(facts.ssid, Some(format!("{}\u{2026}", long(31))));
        assert_eq!(facts.address, Some("f".repeat(64)));
        assert_eq!(facts.in_range.len(), 20);
        assert_eq!(facts.in_range[19].ssid, format!("N19{}\u{2026}", "n".repeat(28)));
        assert_eq!(facts.update_state, "x".repeat(32));
        assert_eq!(facts.browser_page, Some("p".repeat(32)));
    }

    #[test]
    fn a_full_length_ssid_is_kept_whole() {
        let ssid = "\u{fffd}".repeat(32);
        let facts =
            Facts::parse(&STATE.replace(r#""ssid":"HomeNet","signal_dbm":-58.0"#, &format!(r#""ssid":"{ssid}","signal_dbm":-58.0"#)))
                .unwrap();
        assert_eq!(facts.ssid, Some(ssid));
    }

    #[test]
    fn the_configured_network_is_capped_too() {
        let lost = STATE
            .replace(r#""connected":true,"ssid":"HomeNet""#, &format!(r#""connected":false,"network":"{}","ssid":null"#, "a".repeat(40)));
        assert_eq!(Facts::parse(&lost).unwrap().ssid, Some(format!("{}\u{2026}", "a".repeat(31))));
    }

    #[test]
    fn a_cut_drops_the_space_before_its_ellipsis() {
        let name = format!("{} {}", "a".repeat(62), "b".repeat(10));
        assert_eq!(Facts::parse(&STATE.replace("WallView A1B2", &name)).unwrap().name, format!("{}\u{2026}", "a".repeat(62)));
    }

    #[test]
    fn the_language_of_the_agent_wins_over_the_chosen_one() {
        let czech = Language::from_code("cs").unwrap();
        let parsed = |language: &str| {
            Facts::parse(&STATE.replace(r#""version":"2026.12.1""#, &format!(r#""version":"2026.12.1","language":{language}"#))).unwrap()
        };
        assert_eq!(parsed(r#""cs""#).language(Language::ENGLISH), czech);
        assert_eq!(parsed(r#""en""#).language(czech), Language::ENGLISH);
        assert_eq!(parsed(r#""xx""#).language(czech), czech);
        assert_eq!(parsed("null").language(czech), czech);
        assert_eq!(Facts::parse(STATE).unwrap().language(czech), czech);
    }

    #[test]
    fn a_zone_is_kept_up_to_its_limit() {
        let zone = |length: usize| format!("CET-1CEST,M3.5.0,M10.5.0/3{}", "0".repeat(length - 26));
        let parsed = |zone: &str| Facts::parse(&STATE.replace("CET-1CEST,M3.5.0,M10.5.0/3", zone)).unwrap().zone;
        assert_eq!(parsed(&zone(128)), Some(zone(128)));
        assert_eq!(parsed(&zone(129)), None);
    }

    #[test]
    fn a_zone_with_a_space_or_control_character_is_missing() {
        assert_eq!(Facts::parse(&STATE.replace("CET-1CEST,M3.5.0", "CET-1CEST\\u0000,M3.5.0")).unwrap().zone, None);
        assert_eq!(Facts::parse(&STATE.replace("CET-1CEST,M3.5.0", "CET-1CEST M3.5.0")).unwrap().zone, None);
    }

    #[test]
    fn reads_the_clock_style_and_falls_back_to_the_digits() {
        let with = |display: &str| Facts::parse(&STATE.replace(r#""display":{"on":true}"#, display)).unwrap();
        assert_eq!(Facts::parse(STATE).unwrap().clock_style, ClockStyle::Digits);
        for style in ClockStyle::ALL {
            let display = format!(r#""display":{{"on":true,"clock_style":"{}"}}"#, style.key());
            assert_eq!(with(&display).clock_style, style);
        }
        assert_eq!(with(r#""display":{"on":true,"clock_style":"analog"}"#).clock_style, ClockStyle::Analog);
        assert_eq!(with(r#""display":{"on":true,"clock_style":"digits"}"#).clock_style, ClockStyle::Digits);
        assert_eq!(with(r#""display":{"on":true,"clock_style":"roman"}"#).clock_style, ClockStyle::Digits);
        assert_eq!(with(r#""display":{"on":true,"clock_style":3}"#).clock_style, ClockStyle::Digits);
    }

    #[test]
    fn reads_sleep_and_the_dark_room() {
        let facts = Facts::parse(STATE).unwrap();
        assert_eq!((facts.sleep, facts.dark_room), (Sleep::None, false));
        let with = |display: &str| Facts::parse(&STATE.replace(r#""display":{"on":true}"#, display)).unwrap();
        for (name, sleep) in
            [("none", Sleep::None), ("clock", Sleep::Clock), ("black", Sleep::Black), ("off", Sleep::Off), ("nap", Sleep::None)]
        {
            assert_eq!(with(&format!(r#""display":{{"on":true,"sleep":"{name}"}}"#)).sleep, sleep, "{name}");
        }
        assert_eq!(with(r#""display":{"on":true,"sleep":7}"#).sleep, Sleep::None);
        assert!(with(r#""display":{"on":true,"dark_room":true}"#).dark_room);
        assert!(!with(r#""display":{"on":true,"dark_room":false}"#).dark_room);
        assert!(!with(r#""display":{"on":true,"dark_room":null}"#).dark_room);
        let asleep = with(r#""display":{"on":false,"sleep":"black"}"#);
        assert_eq!(choose(&Tracker::default().situation(&asleep, Instant::now())), Screen::DisplayOff);
        let dark = with(r#""display":{"on":false,"sleep":"none"}"#);
        assert_eq!(choose(&Tracker::default().situation(&dark, Instant::now())), Screen::Dashboard);
    }

    #[test]
    fn ignores_other_messages() {
        assert_eq!(Facts::parse(r#"{"type":"prompt"}"#), None);
        assert_eq!(Facts::parse("not json"), None);
    }

    #[test]
    fn setup_shows_without_wifi_or_key() {
        let facts = Facts::parse(STATE).unwrap();
        assert!(Facts { wifi_configured: false, ..facts.clone() }.setup());
        assert!(Facts { api_key: false, ..facts }.setup());
    }

    #[test]
    fn signal_words_follow_the_strength() {
        assert_eq!(Signal::from_dbm(-40), Signal::Strong);
        assert_eq!(Signal::from_dbm(-55), Signal::Strong);
        assert_eq!(Signal::from_dbm(-56), Signal::Good);
        assert_eq!(Signal::from_dbm(-67), Signal::Good);
        assert_eq!(Signal::from_dbm(-68), Signal::Weak);
    }

    #[test]
    fn wifi_loss_shows_offline_after_its_grace() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let connected = Facts { display_on: true, browser_page: None, ..Facts::parse(STATE).unwrap() };
        let lost = Facts { wifi_connected: false, ..connected.clone() };
        tracker.situation(&connected, start);
        assert_eq!(choose(&tracker.situation(&lost, start)), Screen::Boot);
        assert_eq!(tracker.next_change(start + Duration::from_secs(5)), Some(Duration::from_secs(15)));
        assert_eq!(choose(&tracker.situation(&lost, start + Duration::from_secs(19))), Screen::Boot);
        assert_eq!(choose(&tracker.situation(&lost, start + Duration::from_secs(20))), Screen::Offline);
        assert_eq!(choose(&tracker.situation(&connected, start + Duration::from_secs(21))), Screen::Boot);
    }
}
