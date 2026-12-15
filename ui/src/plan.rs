use crate::clock::ClockStyle;
use crate::screen::{Screen, Situation};
use crate::screens::{Kind, LocalTime};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    Nothing,
    Black,
    Frame(Kind),
}

pub const SWITCH_FILE: &str = "/data/wallview/control-centre";

pub fn enabled(contents: Option<&str>) -> bool {
    contents.is_some_and(|text| text.trim() == "on")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Plan {
    pub surface: Surface,
    pub control_centre: bool,
}

pub fn plan(screen: Screen, situation: &Situation, time: Option<LocalTime>, dark_room: bool, style: ClockStyle, offered: bool) -> Plan {
    Plan {
        surface: surface(screen, situation, time, dark_room, style),
        control_centre: offered && matches!(screen, Screen::Dashboard | Screen::Offline),
    }
}

pub fn surface(screen: Screen, situation: &Situation, time: Option<LocalTime>, dark_room: bool, style: ClockStyle) -> Surface {
    match screen {
        Screen::Screensaver if time.is_some() => Surface::Frame(Kind::Clock { night: dark_room, style }),
        Screen::Screensaver | Screen::DisplayOff => Surface::Black,
        other => kind(other, situation).map_or(Surface::Nothing, Surface::Frame),
    }
}

fn kind(screen: Screen, situation: &Situation) -> Option<Kind> {
    match screen {
        Screen::Boot => Some(Kind::Boot),
        Screen::Setup => Some(Kind::Setup),
        Screen::Offline => Some(Kind::Offline),
        Screen::Info => Some(Kind::Info),
        Screen::SignedOut => Some(Kind::SignedOut { help: situation.signed_out_help }),
        Screen::DashboardProblem => Some(Kind::DashboardProblem),
        Screen::Voice => Some(Kind::Voice),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_SCREEN: [Screen; 15] = [
        Screen::Prompt,
        Screen::Update,
        Screen::Restart,
        Screen::Voice,
        Screen::Identify,
        Screen::Info,
        Screen::Setup,
        Screen::Screensaver,
        Screen::DisplayOff,
        Screen::WifiChanged,
        Screen::Offline,
        Screen::SignedOut,
        Screen::DashboardProblem,
        Screen::Boot,
        Screen::Dashboard,
    ];

    fn time() -> Option<LocalTime> {
        Some(LocalTime { hour: 21, minute: 43, second: None, weekday: 4, day: 11, month: 11 })
    }

    #[test]
    fn every_screen_is_in_the_table() {
        for screen in EVERY_SCREEN {
            match screen {
                Screen::Prompt
                | Screen::Update
                | Screen::Restart
                | Screen::Voice
                | Screen::Identify
                | Screen::Info
                | Screen::Setup
                | Screen::Screensaver
                | Screen::DisplayOff
                | Screen::WifiChanged
                | Screen::Offline
                | Screen::SignedOut
                | Screen::DashboardProblem
                | Screen::Boot
                | Screen::Dashboard => {}
            }
        }
        for (index, screen) in EVERY_SCREEN.iter().enumerate() {
            assert!(!EVERY_SCREEN[..index].contains(screen), "{screen:?} twice");
        }
    }

    #[test]
    fn signed_out_turns_to_its_help_with_the_situation() {
        let waiting = Situation { signed_out: true, ..Situation::default() };
        assert_eq!(kind(Screen::SignedOut, &waiting), Some(Kind::SignedOut { help: false }));
        let help = Situation { signed_out_help: true, ..waiting };
        assert_eq!(kind(Screen::SignedOut, &help), Some(Kind::SignedOut { help: true }));
        assert_eq!(kind(Screen::DashboardProblem, &waiting), Some(Kind::DashboardProblem));
        assert_eq!(kind(Screen::Dashboard, &waiting), None);
    }

    #[test]
    fn sleep_screens_draw_the_clock_only_with_the_time() {
        let situation = Situation::default();
        let digits = ClockStyle::Digits;
        let analog = ClockStyle::Analog;
        assert_eq!(
            surface(Screen::Screensaver, &situation, time(), false, digits),
            Surface::Frame(Kind::Clock { night: false, style: digits })
        );
        assert_eq!(
            surface(Screen::Screensaver, &situation, time(), true, digits),
            Surface::Frame(Kind::Clock { night: true, style: digits })
        );
        assert_eq!(
            surface(Screen::Screensaver, &situation, time(), false, analog),
            Surface::Frame(Kind::Clock { night: false, style: analog })
        );
        assert_eq!(surface(Screen::Screensaver, &situation, None, true, digits), Surface::Black);
        assert_eq!(surface(Screen::DisplayOff, &situation, time(), false, analog), Surface::Black);
        assert_eq!(surface(Screen::Dashboard, &situation, time(), false, digits), Surface::Nothing);
        assert_eq!(surface(Screen::Offline, &situation, time(), false, digits), Surface::Frame(Kind::Offline));
    }

    #[test]
    fn every_screen_maps_what_it_mapped_before() {
        use Surface::{Black, Frame, Nothing};
        let table = [
            (Screen::Prompt, Nothing),
            (Screen::Update, Nothing),
            (Screen::Restart, Nothing),
            (Screen::Voice, Frame(Kind::Voice)),
            (Screen::Identify, Nothing),
            (Screen::Info, Frame(Kind::Info)),
            (Screen::Setup, Frame(Kind::Setup)),
            (Screen::Screensaver, Frame(Kind::Clock { night: false, style: ClockStyle::Digits })),
            (Screen::DisplayOff, Black),
            (Screen::WifiChanged, Nothing),
            (Screen::Offline, Frame(Kind::Offline)),
            (Screen::SignedOut, Frame(Kind::SignedOut { help: false })),
            (Screen::DashboardProblem, Frame(Kind::DashboardProblem)),
            (Screen::Boot, Frame(Kind::Boot)),
            (Screen::Dashboard, Nothing),
        ];
        assert_eq!(table.map(|(screen, _)| screen), EVERY_SCREEN);
        let situation = Situation::default();
        for (screen, expected) in table {
            assert_eq!(surface(screen, &situation, time(), false, ClockStyle::Digits), expected, "{screen:?}");
        }
    }

    #[test]
    fn only_the_word_on_enables_the_control_centre() {
        assert!(enabled(Some("on")));
        assert!(enabled(Some("on\n")));
        assert!(enabled(Some(" on \n")));
        for contents in
            [None, Some(""), Some("off"), Some("off\n"), Some("ON"), Some("On"), Some("onn"), Some("yes"), Some("1"), Some("on off")]
        {
            assert!(!enabled(contents), "{contents:?}");
        }
    }

    #[test]
    fn switched_off_every_screen_has_exactly_the_old_surface_and_no_control_centre() {
        for screen in EVERY_SCREEN {
            for situation in [Situation::default(), Situation { signed_out_help: true, ..Situation::default() }] {
                for time in [time(), None] {
                    for dark_room in [false, true] {
                        for style in ClockStyle::ALL {
                            let expected = surface(screen, &situation, time, dark_room, style);
                            assert_eq!(
                                plan(screen, &situation, time, dark_room, style, false),
                                Plan { surface: expected, control_centre: false }
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn switched_on_only_the_dashboard_and_offline_get_the_control_centre_and_no_surface_changes() {
        let situation = Situation::default();
        for screen in EVERY_SCREEN {
            for style in ClockStyle::ALL {
                for night in [false, true] {
                    let planned = plan(screen, &situation, time(), night, style, true);
                    assert_eq!(planned.surface, surface(screen, &situation, time(), night, style), "{screen:?}");
                    assert_eq!(planned.control_centre, matches!(screen, Screen::Dashboard | Screen::Offline), "{screen:?}");
                }
            }
        }
    }

    #[test]
    fn the_untimed_and_night_variants_differ_only_for_the_screensaver() {
        let situation = Situation::default();
        for screen in EVERY_SCREEN {
            let digits = ClockStyle::Digits;
            let day = surface(screen, &situation, time(), false, digits);
            assert_eq!(surface(screen, &situation, time(), true, digits) == day, screen != Screen::Screensaver, "{screen:?} night");
            assert_eq!(surface(screen, &situation, None, false, digits) == day, screen != Screen::Screensaver, "{screen:?} untimed");
        }
        let help = Situation { signed_out_help: true, ..situation };
        assert_eq!(surface(Screen::SignedOut, &help, None, false, ClockStyle::Digits), Surface::Frame(Kind::SignedOut { help: true }));
    }
}
