use std::time::Instant;

use serde_json::Value;

use super::facts::Microphone;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Levels(bool),
    Shown { run: Option<u64>, microphone: Microphone, badge: Option<u64> },
    Stop(u64),
    Screen(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Command(u64, Command),
    Closed(u64),
}

impl Command {
    pub fn parse(message: &Value) -> Option<Command> {
        match message.get("type")?.as_str()? {
            "voice_levels" => Some(Command::Levels(message.get("on")?.as_bool()?)),
            "voice_shown" => {
                let microphone = Microphone::from_key(message.get("microphone")?.as_str()?)?;
                let run = message.get("run").and_then(Value::as_u64);
                let badge = message.get("badge").and_then(Value::as_u64);
                let fits = match microphone {
                    Microphone::Speech => run.is_some() && badge.is_none(),
                    Microphone::Wake => run.is_none() && badge.is_some(),
                };
                fits.then_some(Command::Shown { run, microphone, badge })
            }
            "voice_stop" => Some(Command::Stop(message.get("run")?.as_u64()?)),
            _ => None,
        }
    }

    pub fn screen(message: &Value) -> Option<Command> {
        (message.get("type")?.as_str()? == "screen").then(|| Command::Screen(message.get("name").and_then(Value::as_str) == Some("voice")))
    }
}

#[derive(Default)]
pub struct Ui {
    pub(super) connection: Option<u64>,
    pub(super) levels: bool,
    pub(super) screen: bool,
    pub(super) screens: u64,
    pub(super) left: u64,
    shown: Option<(Option<u64>, Microphone, Option<u64>)>,
    speech: Option<(u64, Instant)>,
    wake: Option<(Instant, u64)>,
    connected: Option<Instant>,
    stops: Vec<(u64, Option<u64>)>,
}

const STOPS_KEPT: usize = 8;

impl Ui {
    pub fn take_stops(&mut self) -> Vec<(u64, Option<u64>)> {
        std::mem::take(&mut self.stops)
    }

    pub fn confirmed(&self, run: u64) -> Option<Instant> {
        let held_by_stop = self.stops.iter().any(|(_, confirmed)| *confirmed != Some(run));
        self.speech.filter(|(shown, _)| *shown == run && !held_by_stop).map(|(_, at)| at)
    }

    pub fn wake_confirmed(&self) -> Option<(Instant, u64)> {
        self.wake
    }

    pub fn connected_at(&self) -> Option<Instant> {
        self.connected
    }

    fn reset_connection(&mut self, connection: Option<u64>) {
        *self = Self {
            connection,
            connected: connection.map(|_| Instant::now()),
            left: self.left + u64::from(connection.is_none()),
            stops: self.take_stops(),
            ..Self::default()
        };
    }

    pub fn apply(&mut self, input: Input) {
        match input {
            Input::Command(connection, command) => {
                if self.connection != Some(connection) {
                    self.reset_connection(Some(connection));
                    crate::log_info!("voice: the panel UI is connection {connection}");
                }
                let before = (self.levels, self.screen, self.shown);
                match command {
                    Command::Levels(on) => self.levels = on,
                    Command::Shown { run, microphone, badge } => {
                        self.shown = Some((run, microphone, badge));
                        match (run, microphone, badge) {
                            (Some(run), Microphone::Speech, _) => self.speech = Some((run, Instant::now())),
                            (_, Microphone::Wake, Some(badge)) => self.wake = Some((Instant::now(), badge)),
                            _ => {}
                        }
                    }
                    Command::Screen(voice) => {
                        self.screen = voice;
                        self.screens += 1;
                    }
                    Command::Stop(run) => {
                        crate::log_info!("voice: the panel UI asked to stop run {run}");
                        if self.stops.iter().all(|(stopped, _)| *stopped != run) && self.stops.len() < STOPS_KEPT {
                            let confirmed = self.speech.map(|(shown, _)| shown);
                            self.stops.push((run, confirmed));
                        }
                    }
                }
                if (self.levels, self.screen, self.shown) != before {
                    crate::log_info!("voice: panel UI levels {}, voice screen {}, shown {:?}", self.levels, self.screen, self.shown);
                }
            }
            Input::Closed(connection) if self.connection == Some(connection) => {
                self.reset_connection(None);
                crate::log_info!("voice: the panel UI left");
            }
            Input::Closed(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_screen_report_of_the_ui_counts_also_one_that_leads_back() {
        let mut ui = Ui::default();
        for voice in [true, false, true] {
            ui.apply(Input::Command(3, Command::Screen(voice)));
        }
        assert_eq!(ui.screens, 3);
        ui.apply(Input::Command(3, Command::Levels(true)));
        assert_eq!(ui.screens, 3);
    }

    #[test]
    fn the_ui_state_follows_commands_and_the_close_of_its_connection() {
        let mut ui = Ui::default();
        ui.apply(Input::Command(3, Command::Levels(true)));
        assert!(ui.levels);
        ui.apply(Input::Closed(4));
        assert!(ui.levels);
        ui.apply(Input::Command(5, Command::Levels(false)));
        assert_eq!(ui.connection, Some(5));
        assert!(!ui.levels);
        ui.apply(Input::Closed(5));
        assert_eq!(ui.connection, None);
    }

    #[test]
    fn stops_wait_once_per_run_until_the_voice_thread_takes_them() {
        let mut ui = Ui::default();
        ui.apply(Input::Command(3, Command::Stop(7)));
        ui.apply(Input::Command(3, Command::Stop(7)));
        ui.apply(Input::Command(3, Command::Stop(8)));
        assert_eq!(ui.take_stops(), vec![(7, None), (8, None)]);
        assert!(ui.take_stops().is_empty());
        for run in 0..20 {
            ui.apply(Input::Command(3, Command::Stop(run)));
        }
        assert_eq!(ui.take_stops().len(), STOPS_KEPT);
    }

    #[test]
    fn a_stop_remembers_which_run_the_ui_had_confirmed_when_it_arrived() {
        let mut ui = Ui::default();
        ui.apply(Input::Command(3, Command::Shown { run: Some(6), microphone: Microphone::Speech, badge: None }));
        ui.apply(Input::Command(3, Command::Stop(6)));
        assert!(ui.confirmed(6).is_some());
        ui.apply(Input::Command(3, Command::Shown { run: Some(7), microphone: Microphone::Speech, badge: None }));
        assert!(ui.confirmed(7).is_none());
        assert_eq!(ui.take_stops(), vec![(6, Some(6))]);
        assert!(ui.confirmed(7).is_some());
    }

    #[test]
    fn a_stop_and_its_confirmation_survive_a_close_or_a_replacement_only_until_taken() {
        for close_first in [false, true] {
            let mut ui = Ui::default();
            ui.apply(Input::Command(3, Command::Shown { run: Some(7), microphone: Microphone::Speech, badge: None }));
            ui.apply(Input::Command(3, Command::Stop(7)));
            if close_first {
                ui.apply(Input::Closed(3));
                assert!(ui.confirmed(7).is_none());
            }
            ui.apply(Input::Command(4, Command::Levels(true)));
            ui.apply(Input::Closed(3));
            assert!(ui.confirmed(7).is_none());
            ui.apply(Input::Command(4, Command::Shown { run: Some(8), microphone: Microphone::Speech, badge: None }));
            ui.apply(Input::Command(4, Command::Stop(7)));
            assert!(ui.confirmed(8).is_none());
            assert_eq!(ui.take_stops(), vec![(7, Some(7))]);
            assert!(ui.confirmed(8).is_some());
            assert!(ui.take_stops().is_empty());
        }
    }

    #[test]
    fn closing_the_ui_before_the_worker_turn_keeps_an_unconfirmed_stop() {
        let mut ui = Ui::default();
        ui.apply(Input::Command(3, Command::Stop(7)));
        ui.apply(Input::Closed(3));
        assert_eq!(ui.take_stops(), vec![(7, None)]);
        assert!(ui.take_stops().is_empty());
    }

    #[test]
    fn reads_the_three_messages_of_the_ui() {
        assert_eq!(Command::parse(&json!({"type": "voice_levels", "on": true})), Some(Command::Levels(true)));
        assert_eq!(
            Command::parse(&json!({"type": "voice_shown", "run": 12, "microphone": "speech"})),
            Some(Command::Shown { run: Some(12), microphone: Microphone::Speech, badge: None })
        );
        assert_eq!(
            Command::parse(&json!({"type": "voice_shown", "run": null, "microphone": "wake", "badge": 7})),
            Some(Command::Shown { run: None, microphone: Microphone::Wake, badge: Some(7) })
        );
        assert_eq!(Command::parse(&json!({"type": "voice_stop", "run": 12})), Some(Command::Stop(12)));
    }

    #[test]
    fn the_screen_message_tells_whether_the_voice_screen_shows() {
        assert_eq!(Command::screen(&json!({"type": "screen", "name": "voice"})), Some(Command::Screen(true)));
        assert_eq!(Command::screen(&json!({"type": "screen", "name": "dashboard"})), Some(Command::Screen(false)));
        assert_eq!(Command::screen(&json!({"type": "screen"})), Some(Command::Screen(false)));
        assert_eq!(Command::screen(&json!({"type": "voice_levels", "on": true})), None);
        let mut ui = Ui::default();
        ui.apply(Input::Command(1, Command::Screen(true)));
        assert!(ui.screen);
        ui.apply(Input::Command(1, Command::Screen(false)));
        assert!(!ui.screen);
        ui.apply(Input::Command(1, Command::Screen(true)));
        ui.apply(Input::Command(2, Command::Levels(true)));
        assert!(!ui.screen);
    }

    #[test]
    fn refuses_messages_that_do_not_fit() {
        for message in [
            json!({"type": "voice_levels"}),
            json!({"type": "voice_levels", "on": "yes"}),
            json!({"type": "voice_shown", "microphone": "speech"}),
            json!({"type": "voice_shown", "run": 1, "microphone": "wake"}),
            json!({"type": "voice_shown", "run": null, "microphone": "wake"}),
            json!({"type": "voice_shown", "run": 1, "microphone": "wake", "badge": 3}),
            json!({"type": "voice_shown", "run": null, "microphone": "wake", "badge": -3}),
            json!({"type": "voice_shown", "run": 1, "microphone": "speech", "badge": 3}),
            json!({"type": "voice_shown", "run": 1, "microphone": "loud"}),
            json!({"type": "voice_stop"}),
            json!({"type": "voice_stop", "run": -1}),
            json!({"type": "voice_level"}),
            json!({"type": "screen", "name": "voice"}),
        ] {
            assert_eq!(Command::parse(&message), None, "{message}");
        }
    }

    #[test]
    fn follows_the_connection_that_spoke_last_and_forgets_it_when_it_closes() {
        let mut ui = Ui::default();
        ui.apply(Input::Command(4, Command::Levels(true)));
        ui.apply(Input::Command(4, Command::Shown { run: Some(2), microphone: Microphone::Speech, badge: None }));
        assert_eq!((ui.connection, ui.levels, ui.shown), (Some(4), true, Some((Some(2), Microphone::Speech, None))));
        ui.apply(Input::Closed(3));
        assert_eq!(ui.connection, Some(4));
        ui.apply(Input::Command(5, Command::Levels(false)));
        assert_eq!((ui.connection, ui.levels, ui.shown), (Some(5), false, None));
        ui.apply(Input::Closed(4));
        assert_eq!(ui.connection, Some(5));
        ui.apply(Input::Closed(5));
        assert_eq!((ui.connection, ui.levels, ui.shown), (None, false, None));
    }

    #[test]
    fn a_confirmation_counts_for_its_own_run_and_speech_only_and_goes_with_its_connection() {
        let mut ui = Ui::default();
        assert!(ui.confirmed(7).is_none());
        let before = Instant::now();
        ui.apply(Input::Command(4, Command::Shown { run: Some(7), microphone: Microphone::Speech, badge: None }));
        let at = ui.confirmed(7).unwrap();
        assert!(at >= before && ui.confirmed(8).is_none());
        assert_eq!(ui.left, 0);
        assert!(ui.wake_confirmed().is_none());
        ui.apply(Input::Command(4, Command::Shown { run: None, microphone: Microphone::Wake, badge: Some(7) }));
        assert_eq!(ui.wake_confirmed().map(|(_, badge)| badge), Some(7));
        assert_eq!(ui.confirmed(7), Some(at));
        ui.apply(Input::Closed(9));
        assert_eq!(ui.confirmed(7), Some(at));
        ui.apply(Input::Closed(4));
        assert!(ui.confirmed(7).is_none());
        assert_eq!(ui.left, 1);
        ui.apply(Input::Command(6, Command::Levels(true)));
        ui.apply(Input::Closed(6));
        assert_eq!(ui.left, 2);
    }

    #[test]
    fn the_wake_confirmation_and_the_connection_time_go_with_their_connection() {
        let mut ui = Ui::default();
        assert!(ui.connected_at().is_none() && ui.wake_confirmed().is_none());
        ui.apply(Input::Command(4, Command::Screen(false)));
        let connected = ui.connected_at().unwrap();
        ui.apply(Input::Command(4, Command::Shown { run: None, microphone: Microphone::Wake, badge: Some(7) }));
        assert_eq!(ui.connected_at(), Some(connected));
        assert!(ui.wake_confirmed().unwrap().0 >= connected);
        ui.apply(Input::Command(5, Command::Levels(true)));
        assert!(ui.connected_at().unwrap() >= connected && ui.wake_confirmed().is_none());
        ui.apply(Input::Command(5, Command::Shown { run: None, microphone: Microphone::Wake, badge: Some(7) }));
        ui.apply(Input::Closed(5));
        assert!(ui.connected_at().is_none() && ui.wake_confirmed().is_none());
    }
}
