use std::time::{Duration, Instant};

use serde_json::Value;

use crate::screen::Situation;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub ssid: String,
    pub signal_dbm: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub name: String,
    pub version: String,
    pub wifi_configured: bool,
    pub wifi_connected: bool,
    pub ssid: Option<String>,
    pub signal_dbm: Option<i64>,
    pub address: Option<String>,
    pub in_range: Vec<Network>,
    pub api_key: bool,
    pub home_assistant_connected: bool,
    pub time_synchronized: bool,
    pub zone: Option<String>,
    pub display_on: bool,
    pub update_state: String,
    pub overheating: bool,
    pub storage_problem: bool,
    pub browser_page: Option<String>,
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

fn text(value: &Value, pointer: &str) -> Option<String> {
    value.pointer(pointer).and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_string)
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
                    .filter_map(|network| Some(Network { ssid: text(network, "/ssid")?, signal_dbm: dbm(network.get("signal_dbm")) }))
                    .collect()
            })
            .unwrap_or_default();
        Some(Facts {
            name: text(&value, "/panel/name").unwrap_or_default(),
            version: text(&value, "/panel/version").unwrap_or_default(),
            wifi_configured: flag(&value, "/wifi/configured"),
            wifi_connected: flag(&value, "/wifi/connected"),
            ssid: text(&value, "/wifi/ssid").or_else(|| text(&value, "/wifi/network")),
            signal_dbm: dbm(value.pointer("/wifi/signal_dbm")),
            address: text(&value, "/wifi/address"),
            in_range,
            api_key: flag(&value, "/home_assistant/api_key"),
            home_assistant_connected: flag(&value, "/home_assistant/connected"),
            time_synchronized: flag(&value, "/time/synchronized"),
            zone: text(&value, "/time/zone"),
            display_on: flag(&value, "/display/on"),
            update_state: text(&value, "/update/state").unwrap_or_default(),
            overheating: flag(&value, "/problems/overheating"),
            storage_problem: flag(&value, "/problems/storage"),
            browser_page: text(&value, "/browser/page"),
        })
    }

    pub fn signal(&self) -> Option<Signal> {
        self.signal_dbm.filter(|_| self.wifi_connected).map(Signal::from_dbm)
    }

    pub fn updating(&self) -> bool {
        matches!(self.update_state.as_str(), "downloading" | "installing")
    }

    pub fn setup(&self) -> bool {
        !self.wifi_configured || !self.api_key
    }
}

#[derive(Default)]
pub struct Tracker {
    wifi_down_since: Option<Instant>,
}

impl Tracker {
    pub fn situation(&mut self, facts: &Facts, now: Instant) -> Situation {
        if facts.wifi_connected || !facts.wifi_configured {
            self.wifi_down_since = None;
        } else if self.wifi_down_since.is_none() {
            self.wifi_down_since = Some(now);
        }
        Situation {
            updating: facts.updating(),
            setup: facts.setup(),
            display_off: !facts.display_on,
            wifi_down_for: self.wifi_down_since.map(|since| now.saturating_duration_since(since)),
            dashboard_loaded: facts.browser_page.is_some(),
            ..Situation::default()
        }
    }

    pub fn next_change(&self, now: Instant) -> Option<Duration> {
        let since = self.wifi_down_since?;
        crate::screen::WIFI_GRACE.checked_sub(now.saturating_duration_since(since))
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
