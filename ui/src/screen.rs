use std::time::Duration;

pub const WIFI_GRACE: Duration = Duration::from_secs(20);
pub const HOME_ASSISTANT_GRACE: Duration = Duration::from_secs(45);
pub const SIGNED_OUT_HELP: Duration = Duration::from_secs(120);
const UPDATE_DRAWS: bool = false;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Prompt,
    Update,
    Restart,
    Voice,
    Identify,
    Info,
    Setup,
    Screensaver,
    DisplayOff,
    WifiChanged,
    Offline,
    SignedOut,
    DashboardProblem,
    Boot,
    Dashboard,
}

impl Screen {
    pub fn name(self) -> &'static str {
        match self {
            Screen::Prompt => "prompt",
            Screen::Update => "update",
            Screen::Restart => "restart",
            Screen::Voice => "voice",
            Screen::Identify => "identify",
            Screen::Info => "info",
            Screen::Setup => "setup",
            Screen::Screensaver => "screensaver",
            Screen::DisplayOff => "display-off",
            Screen::WifiChanged => "wifi-changed",
            Screen::Offline => "offline",
            Screen::SignedOut => "signed-out",
            Screen::DashboardProblem => "dashboard-problem",
            Screen::Boot => "boot",
            Screen::Dashboard => "dashboard",
        }
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn asleep(self) -> bool {
        matches!(self, Screen::Screensaver | Screen::DisplayOff)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Sleep {
    #[default]
    None,
    Clock,
    Black,
    Off,
}

impl Sleep {
    pub fn from_name(name: &str) -> Sleep {
        match name {
            "clock" => Sleep::Clock,
            "black" => Sleep::Black,
            "off" => Sleep::Off,
            _ => Sleep::None,
        }
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Situation {
    pub prompt_due: bool,
    pub updating: bool,
    pub restarting: bool,
    pub voice: bool,
    pub identify: bool,
    pub info_open: bool,
    pub setup: bool,
    pub sleep: Sleep,
    pub wifi_changed: bool,
    pub wifi_down_for: Option<Duration>,
    pub home_assistant_unreachable_for: Option<Duration>,
    pub signed_out: bool,
    pub signed_out_help: bool,
    pub dashboard_problem: bool,
    pub dashboard_loaded: bool,
    pub page_over_setup: bool,
}

impl Situation {
    pub fn asleep(&self) -> bool {
        self.sleep != Sleep::None
    }

    pub fn offline(&self) -> bool {
        self.wifi_down_for.is_some_and(|down| down >= WIFI_GRACE)
            || self.home_assistant_unreachable_for.is_some_and(|down| down >= HOME_ASSISTANT_GRACE)
    }
}

pub fn service_screen(situation: &Situation) -> Screen {
    match choose(situation) {
        Screen::Setup if situation.page_over_setup => choose(&Situation { setup: false, ..*situation }),
        other => other,
    }
}

pub fn choose(situation: &Situation) -> Screen {
    let voice = situation.voice && !situation.asleep();
    let ordered = [
        (situation.prompt_due, Screen::Prompt),
        (situation.updating && !situation.asleep() && (UPDATE_DRAWS || !voice), Screen::Update),
        (situation.restarting, Screen::Restart),
        (voice, Screen::Voice),
        (situation.identify, Screen::Identify),
        (situation.info_open, Screen::Info),
        (situation.setup, Screen::Setup),
        (situation.sleep == Sleep::Clock, Screen::Screensaver),
        (matches!(situation.sleep, Sleep::Black | Sleep::Off), Screen::DisplayOff),
        (situation.wifi_changed, Screen::WifiChanged),
        (situation.offline(), Screen::Offline),
        (situation.signed_out, Screen::SignedOut),
        (situation.dashboard_problem, Screen::DashboardProblem),
        (!situation.dashboard_loaded, Screen::Boot),
    ];
    ordered.into_iter().find(|(applies, _)| *applies).map_or(Screen::Dashboard, |(_, screen)| screen)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Step = (fn(&mut Situation), Screen);
    type Change = fn(&mut Situation);

    fn seconds(value: u64) -> Option<Duration> {
        Some(Duration::from_secs(value))
    }

    fn loaded() -> Situation {
        Situation { dashboard_loaded: true, ..Situation::default() }
    }

    #[test]
    fn picks_the_screen_by_priority() {
        let everything = Situation {
            prompt_due: true,
            updating: true,
            restarting: true,
            voice: true,
            identify: true,
            info_open: true,
            setup: true,
            sleep: Sleep::None,
            wifi_changed: true,
            wifi_down_for: seconds(60),
            home_assistant_unreachable_for: seconds(60),
            signed_out: true,
            signed_out_help: false,
            dashboard_problem: true,
            dashboard_loaded: false,
            page_over_setup: true,
        };
        let steps: [Step; 15] = [
            (|s| s.prompt_due = false, Screen::Restart),
            (|s| s.restarting = false, Screen::Voice),
            (|s| s.voice = false, Screen::Update),
            (|s| s.updating = false, Screen::Identify),
            (|s| s.identify = false, Screen::Info),
            (|s| s.info_open = false, Screen::Setup),
            (|s| (s.setup, s.sleep) = (false, Sleep::Clock), Screen::Screensaver),
            (|s| s.sleep = Sleep::Black, Screen::DisplayOff),
            (|s| s.sleep = Sleep::None, Screen::WifiChanged),
            (|s| s.wifi_changed = false, Screen::Offline),
            (|s| s.wifi_down_for = None, Screen::Offline),
            (|s| s.home_assistant_unreachable_for = None, Screen::SignedOut),
            (|s| s.signed_out = false, Screen::DashboardProblem),
            (|s| s.dashboard_problem = false, Screen::Boot),
            (|s| s.dashboard_loaded = true, Screen::Dashboard),
        ];
        let mut situation = everything;
        assert_eq!(choose(&situation), Screen::Prompt);
        for (change, expected) in steps {
            change(&mut situation);
            assert_eq!(choose(&situation), expected, "{situation:?}");
        }
    }

    #[test]
    fn table() {
        let rows: Vec<(&str, Situation, Screen)> = vec![
            ("nothing loaded yet", Situation::default(), Screen::Boot),
            ("dashboard", loaded(), Screen::Dashboard),
            ("prompt over a dark display", Situation { prompt_due: true, sleep: Sleep::Off, ..loaded() }, Screen::Prompt),
            ("update", Situation { updating: true, ..loaded() }, Screen::Update),
            ("update keeps the display off", Situation { updating: true, sleep: Sleep::Off, ..loaded() }, Screen::DisplayOff),
            ("update keeps the screensaver", Situation { updating: true, sleep: Sleep::Clock, ..loaded() }, Screen::Screensaver),
            ("setup never sleeps", Situation { setup: true, sleep: Sleep::Off, ..loaded() }, Screen::Setup),
            ("setup over offline", Situation { setup: true, wifi_down_for: seconds(600), ..loaded() }, Screen::Setup),
            ("info over setup", Situation { info_open: true, setup: true, ..loaded() }, Screen::Info),
            ("display off over offline", Situation { sleep: Sleep::Off, wifi_down_for: seconds(60), ..loaded() }, Screen::DisplayOff),
            ("Wi-Fi down 19 s", Situation { wifi_down_for: seconds(19), ..loaded() }, Screen::Dashboard),
            ("Wi-Fi down 20 s", Situation { wifi_down_for: seconds(20), ..loaded() }, Screen::Offline),
            ("Home Assistant gone 44 s", Situation { home_assistant_unreachable_for: seconds(44), ..loaded() }, Screen::Dashboard),
            ("Home Assistant gone 45 s", Situation { home_assistant_unreachable_for: seconds(45), ..loaded() }, Screen::Offline),
            ("offline before boot ends", Situation { wifi_down_for: seconds(30), ..Situation::default() }, Screen::Offline),
            ("short drop during boot", Situation { wifi_down_for: seconds(5), ..Situation::default() }, Screen::Boot),
            ("Wi-Fi changed over offline", Situation { wifi_changed: true, wifi_down_for: seconds(60), ..loaded() }, Screen::WifiChanged),
            (
                "offline over signed out",
                Situation { signed_out: true, home_assistant_unreachable_for: seconds(50), ..loaded() },
                Screen::Offline,
            ),
            ("signed out", Situation { signed_out: true, ..loaded() }, Screen::SignedOut),
            ("dashboard problem", Situation { dashboard_problem: true, ..Situation::default() }, Screen::DashboardProblem),
            ("setup over dashboard problem", Situation { setup: true, dashboard_problem: true, ..Situation::default() }, Screen::Setup),
            ("browser restarting", Situation::default(), Screen::Boot),
            ("voice", Situation { voice: true, ..loaded() }, Screen::Voice),
            ("voice over boot", Situation { voice: true, ..Situation::default() }, Screen::Voice),
            ("voice over setup", Situation { voice: true, setup: true, ..loaded() }, Screen::Voice),
            ("voice over info", Situation { voice: true, info_open: true, ..loaded() }, Screen::Voice),
            ("voice over identify", Situation { voice: true, identify: true, ..loaded() }, Screen::Voice),
            ("voice over Wi-Fi changed", Situation { voice: true, wifi_changed: true, ..loaded() }, Screen::Voice),
            ("voice over offline", Situation { voice: true, wifi_down_for: seconds(60), ..loaded() }, Screen::Voice),
            ("voice over signed out", Situation { voice: true, signed_out: true, ..loaded() }, Screen::Voice),
            ("voice over dashboard problem", Situation { voice: true, dashboard_problem: true, ..loaded() }, Screen::Voice),
            ("voice over update (no native update screen)", Situation { voice: true, updating: true, ..loaded() }, Screen::Voice),
            ("update without voice", Situation { updating: true, ..loaded() }, Screen::Update),
            (
                "the screensaver keeps voice and update waiting",
                Situation { voice: true, updating: true, sleep: Sleep::Clock, ..loaded() },
                Screen::Screensaver,
            ),
            ("restart over voice", Situation { voice: true, restarting: true, ..loaded() }, Screen::Restart),
            ("prompt over voice", Situation { voice: true, prompt_due: true, ..loaded() }, Screen::Prompt),
        ];
        for (name, situation, expected) in rows {
            assert_eq!(choose(&situation), expected, "{name}");
        }
    }

    #[test]
    fn sleep_is_priority_seven() {
        let above: [(&str, Change, Screen); 5] = [
            ("prompt", |s| s.prompt_due = true, Screen::Prompt),
            ("restart", |s| s.restarting = true, Screen::Restart),
            ("identify", |s| s.identify = true, Screen::Identify),
            ("info", |s| s.info_open = true, Screen::Info),
            ("setup", |s| s.setup = true, Screen::Setup),
        ];
        let below: [(&str, Change); 6] = [
            ("Wi-Fi changed", |s| s.wifi_changed = true),
            ("offline", |s| s.wifi_down_for = seconds(60)),
            ("signed out", |s| s.signed_out = true),
            ("dashboard problem", |s| s.dashboard_problem = true),
            ("boot", |s| s.dashboard_loaded = false),
            ("dashboard", |_| {}),
        ];
        for (sleep, asleep) in [(Sleep::Clock, Screen::Screensaver), (Sleep::Black, Screen::DisplayOff), (Sleep::Off, Screen::DisplayOff)] {
            for (name, change, expected) in above {
                let mut situation = Situation { sleep, ..loaded() };
                change(&mut situation);
                assert_eq!(choose(&situation), expected, "{name} over {sleep:?}");
            }
            for (name, change) in below {
                let mut situation = Situation { sleep, ..loaded() };
                change(&mut situation);
                assert_eq!(choose(&situation), asleep, "{sleep:?} over {name}");
                assert_eq!(service_screen(&Situation { setup: true, page_over_setup: true, ..situation }), asleep, "{sleep:?} over {name}");
            }
            assert_eq!(choose(&Situation { updating: true, sleep, ..loaded() }), asleep, "{sleep:?} keeps an update dark");
        }
        assert_eq!(choose(&Situation { updating: true, ..loaded() }), Screen::Update);
    }

    #[test]
    fn voice_waits_for_an_awake_display() {
        for sleep in [Sleep::Clock, Sleep::Black, Sleep::Off] {
            let asleep = choose(&Situation { sleep, ..loaded() });
            assert_eq!(choose(&Situation { voice: true, sleep, ..loaded() }), asleep, "{sleep:?}");
        }
        assert_eq!(choose(&Situation { voice: true, sleep: Sleep::None, ..loaded() }), Screen::Voice);
        assert_eq!(Screen::Voice.name(), "voice");
        assert!(!Screen::Voice.asleep());
    }

    #[test]
    fn reads_the_sleep_names() {
        assert_eq!(Sleep::from_name("none"), Sleep::None);
        assert_eq!(Sleep::from_name("clock"), Sleep::Clock);
        assert_eq!(Sleep::from_name("black"), Sleep::Black);
        assert_eq!(Sleep::from_name("off"), Sleep::Off);
        assert_eq!(Sleep::from_name("Clock"), Sleep::None);
        assert_eq!(Sleep::from_name(""), Sleep::None);
        assert!(Screen::Screensaver.asleep() && Screen::DisplayOff.asleep() && !Screen::Dashboard.asleep());
        assert_eq!(Screen::Screensaver.name(), "screensaver");
        assert_eq!(Screen::DisplayOff.name(), "display-off");
    }
}
