use super::*;

const PEER: &str = "192.0.2.50";
const OTHER_PEER: &str = "192.0.2.51";

struct Fixture {
    directory: PathBuf,
    incidents: Incidents,
    monitor: Monitor,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let directory = temporary_directory(label);
        let paths = Paths {
            spool: directory.join("events"),
            last_boot: directory.join("last-boot"),
            state: directory.join("agent"),
            fault_restarts: directory.join("fault-restarts"),
            power_cuts: directory.join("power-cuts"),
            history: directory.join("history"),
            wlan: directory.join("wlan0"),
        };
        fs::create_dir_all(&paths.spool).unwrap();
        fs::create_dir_all(&paths.wlan).unwrap();
        fs::write(paths.wlan.join("ifindex"), "3\n").unwrap();
        fs::write(paths.wlan.join("carrier_changes"), "1\n").unwrap();
        let monitor = Monitor::new(&paths);
        let incidents = Incidents::with_paths(paths, false);
        incidents.lock().current_boot = "1a2b3c4d".into();
        Fixture { directory, incidents, monitor }
    }

    fn paths(&self) -> &Paths {
        &self.incidents.shared.paths
    }

    fn spool(&self, name: &str, kind: &str, severity: &str, up: f64, detail: &str) {
        let content = format!("kind={kind}\nseverity={severity}\nboot=1a2b3c4d\nseq=9\nup={up:.2}\nutc=-\ndetail={detail}\n");
        fs::write(self.paths().spool.join(name), content).unwrap();
    }

    fn scan(&mut self, up: f64) {
        self.incidents.scan(&mut self.monitor, up);
    }

    fn delivered(&self) -> Vec<String> {
        let mut names = spool::list(&self.paths().spool.join("delivered"));
        names.sort();
        names
    }

    fn active_poll(&self, session: &mut Session, now: Instant) -> Step {
        self.incidents.received(session, now);
        self.incidents.poll(session, now)
    }

    fn answer(&self, session: &mut Session, pings: usize) {
        for _ in 0..pings {
            self.incidents.ping_response(session);
        }
    }

    fn subscribed(&self, peer: &str, now: Instant) -> Session {
        let mut session = self.incidents.session(peer.parse().unwrap(), now);
        self.incidents.subscribe(&mut session, true, false, now);
        self.incidents.sensor_dump(&mut session);
        self.incidents.subscribe(&mut session, false, true, now);
        session
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn bus_events(messages: &[Message]) -> Vec<HashMap<&'static str, String>> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::BusEvent(data) => Some(data.iter().cloned().collect()),
            _ => None,
        })
        .collect()
}

fn pings(messages: &[Message]) -> usize {
    messages.iter().filter(|message| **message == Message::Ping).count()
}

#[test]
fn nothing_is_sent_in_the_grace_then_everything_with_a_barrier_and_a_confirming_ping() {
    let mut fixture = Fixture::new("grace");
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "wpa_supplicant restarted");
    fixture.spool("1a2b3c4d-200-1", "browser_recovery", "critical", 2.0, "cage failed");
    fixture.scan(3.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(119));
    assert!(bus_events(&step.messages).is_empty());
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(120));
    let events = bus_events(&step.messages);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["incident_id"], "1a2b3c4d-100-1");
    assert_eq!(events[0]["kind"], "network_recovery");
    assert_eq!(events[0]["severity"], "warning");
    assert_eq!(events[0]["detail"], "wpa_supplicant restarted");
    assert_eq!(events[0]["occurred_uptime"], "1.00");
    assert_eq!(events[0]["boot_seq"], "9");
    assert_eq!(events[0]["count"], "1");
    assert_eq!(events[0]["repeat"], "false");
    assert_eq!(events[1]["severity"], "critical");
    assert!(step.messages.contains(&Message::Event("network_recovery".into())));
    assert!(step.messages.contains(&Message::Reading(Sensor::IncidentDetail, Reading::Text(Some("cage failed".into())))));
    assert_eq!(step.messages.last(), Some(&Message::Ping));
    assert_eq!(pings(&step.messages), 2);
    assert!(bus_events(&fixture.active_poll(&mut session, start + Duration::from_secs(121)).messages).is_empty());
    assert!(fixture.delivered().is_empty());
    fixture.incidents.ping_response(&mut session);
    assert!(fixture.delivered().is_empty());
    fixture.incidents.ping_response(&mut session);
    assert_eq!(fixture.delivered(), vec!["1a2b3c4d-100-1".to_string(), "1a2b3c4d-200-1".to_string()]);
    assert!(fixture.incidents.lock().queue.is_empty());
}

#[test]
fn an_unanswered_idle_ping_takes_the_first_response_and_a_cut_connection_resends() {
    let mut fixture = Fixture::new("fifo");
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    let step = fixture.incidents.poll(&mut session, start + Duration::from_secs(20));
    assert_eq!(step.messages, vec![Message::Ping]);
    fixture.spool("1a2b3c4d-100-1", "out_of_memory", "warning", 1.0, "the kernel killed cog (1) for lack of memory");
    fixture.scan(3.0);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(121));
    assert_eq!(bus_events(&step.messages).len(), 1);
    fixture.incidents.ping_response(&mut session);
    assert!(fixture.delivered().is_empty());
    fixture.incidents.end(session, false, start + Duration::from_secs(122));

    let later = start + Duration::from_secs(1000);
    let mut session = fixture.subscribed(PEER, later);
    let step = fixture.active_poll(&mut session, later + Duration::from_secs(120));
    let events = bus_events(&step.messages);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["incident_id"], "1a2b3c4d-100-1");
    fixture.answer(&mut session, 2);
    assert_eq!(fixture.delivered(), vec!["1a2b3c4d-100-1".to_string()]);
}

#[test]
fn a_ping_response_with_nothing_outstanding_is_not_kept_for_later() {
    let mut fixture = Fixture::new("unasked-response");
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    fixture.incidents.ping_response(&mut session);
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart");
    fixture.scan(2.0);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(120));
    assert_eq!(bus_events(&step.messages).len(), 1);
    fixture.answer(&mut session, 1);
    assert!(fixture.delivered().is_empty());
    fixture.answer(&mut session, 1);
    assert_eq!(fixture.delivered(), vec!["1a2b3c4d-100-1".to_string()]);
}

#[test]
fn a_single_extra_ping_response_cannot_confirm_an_incident() {
    let mut fixture = Fixture::new("extra-response");
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    assert_eq!(fixture.incidents.poll(&mut session, start + Duration::from_secs(20)).messages, vec![Message::Ping]);
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart");
    fixture.scan(2.0);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(120));
    assert_eq!(bus_events(&step.messages).len(), 1);
    assert_eq!(pings(&step.messages), 2);
    fixture.answer(&mut session, 2);
    assert!(fixture.delivered().is_empty());
    fixture.answer(&mut session, 1);
    assert_eq!(fixture.delivered(), vec!["1a2b3c4d-100-1".to_string()]);
    fixture.answer(&mut session, 1);

    fixture.spool("1a2b3c4d-300-1", "browser_recovery", "warning", 3.0, "cage failed");
    fixture.scan(4.0);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(130));
    assert_eq!(bus_events(&step.messages).len(), 1);
    fixture.answer(&mut session, 1);
    assert_eq!(fixture.delivered(), vec!["1a2b3c4d-100-1".to_string()]);
    fixture.answer(&mut session, 1);
    assert_eq!(fixture.delivered(), vec!["1a2b3c4d-100-1".to_string(), "1a2b3c4d-300-1".to_string()]);
}

#[test]
fn idle_pings_every_twenty_seconds_and_a_close_after_sixty_seconds_of_silence() {
    let fixture = Fixture::new("idle");
    let start = Instant::now();
    let mut session = fixture.incidents.session(PEER.parse().unwrap(), start);
    assert!(fixture.incidents.poll(&mut session, start + Duration::from_secs(19)).messages.is_empty());
    assert_eq!(fixture.incidents.poll(&mut session, start + Duration::from_secs(20)).messages, vec![Message::Ping]);
    assert!(fixture.incidents.poll(&mut session, start + Duration::from_secs(30)).messages.is_empty());
    assert_eq!(fixture.incidents.poll(&mut session, start + Duration::from_secs(40)).messages, vec![Message::Ping]);
    assert!(!fixture.incidents.poll(&mut session, start + Duration::from_secs(59)).close);
    assert!(fixture.incidents.poll(&mut session, start + Duration::from_secs(60)).close);
    fixture.incidents.received(&mut session, start + Duration::from_secs(45));
    let step = fixture.incidents.poll(&mut session, start + Duration::from_secs(66));
    assert!(!step.close);
    assert_eq!(step.messages, vec![Message::Ping]);
}

#[test]
fn a_timed_out_connection_skips_the_next_grace() {
    let fixture = Fixture::new("timeout");
    let start = Instant::now();
    let session = fixture.subscribed(PEER, start);
    fixture.incidents.end(session, true, start + Duration::from_secs(600));
    let next = start + Duration::from_secs(700);
    assert_eq!(fixture.subscribed(PEER, next).grace_until, Some(next));
    let much_later = start + Duration::from_secs(600 + 301);
    let session = fixture.subscribed(OTHER_PEER, much_later);
    assert_eq!(session.grace_until, Some(much_later + GRACE));
}

#[test]
fn a_lost_connection_keeps_the_grace_unless_the_wifi_link_dropped() {
    let mut fixture = Fixture::new("link");
    fixture.scan(1.0);
    let start = Instant::now();
    let session = fixture.subscribed(PEER, start);
    fixture.incidents.end(session, false, start + Duration::from_secs(10));
    let next = start + Duration::from_secs(20);
    assert_eq!(fixture.subscribed(PEER, next).grace_until, Some(next + GRACE));

    let session = fixture.subscribed(PEER, next);
    fs::write(fixture.paths().wlan.join("carrier_changes"), "3\n").unwrap();
    fixture.scan(2.0);
    fixture.incidents.end(session, false, next + Duration::from_secs(5));
    let after = next + Duration::from_secs(30);
    assert_eq!(fixture.subscribed(PEER, after).grace_until, Some(after));

    let session = fixture.subscribed(PEER, after);
    let mut session = session;
    fixture.incidents.disconnect_requested(&mut session);
    fixture.incidents.end(session, false, after + Duration::from_secs(1));
    let restarted = after + Duration::from_secs(10);
    assert_eq!(fixture.subscribed(PEER, restarted).grace_until, Some(restarted + GRACE));
}

#[test]
fn a_new_wifi_interface_counts_as_a_dropped_link() {
    let mut fixture = Fixture::new("ifindex");
    fixture.scan(1.0);
    let start = Instant::now();
    let session = fixture.subscribed(PEER, start);
    fs::remove_file(fixture.paths().wlan.join("ifindex")).unwrap();
    fixture.scan(2.0);
    fs::write(fixture.paths().wlan.join("ifindex"), "7\n").unwrap();
    fixture.scan(3.0);
    assert_eq!(fixture.incidents.shared.epoch.load(Ordering::SeqCst), 2);
    fixture.incidents.end(session, false, start + Duration::from_secs(5));
    let next = start + Duration::from_secs(9);
    assert_eq!(fixture.subscribed(PEER, next).grace_until, Some(next));
}

#[test]
fn a_new_subscribed_connection_from_the_same_peer_counts_the_old_one_as_lost() {
    let mut fixture = Fixture::new("replace");
    let start = Instant::now();
    let mut old = fixture.subscribed(PEER, start);
    let mut config_flow = fixture.incidents.session(PEER.parse().unwrap(), start + Duration::from_secs(10));
    fixture.incidents.subscribe(&mut config_flow, true, false, start + Duration::from_secs(10));
    fixture.incidents.end(config_flow, false, start + Duration::from_secs(11));
    assert!(fixture.incidents.lock().lost.is_empty());

    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart");
    fixture.scan(2.0);
    let reconnect = start + Duration::from_secs(200);
    let mut new = fixture.subscribed(PEER, reconnect);
    assert_eq!(new.grace_until, Some(reconnect));
    let step = fixture.incidents.poll(&mut new, reconnect);
    assert_eq!(bus_events(&step.messages).len(), 1);
    fixture.incidents.received(&mut old, reconnect);
    let old_step = fixture.incidents.poll(&mut old, reconnect);
    assert!(!old_step.close);
    assert_eq!(bus_events(&old_step.messages).len(), 1);
    fixture.answer(&mut old, 2);
    assert_eq!(fixture.delivered(), vec!["1a2b3c4d-100-1".to_string()]);
    fixture.answer(&mut new, 2);
    fixture.incidents.end(old, true, reconnect + Duration::from_secs(60));
    assert!(fixture.incidents.lock().lost[&PEER.parse::<IpAddr>().unwrap()].at == reconnect);
}

#[test]
fn only_connections_subscribed_to_states_and_actions_get_incidents() {
    let mut fixture = Fixture::new("subscribed");
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart");
    fixture.scan(2.0);
    let start = Instant::now();
    let mut states_only = fixture.incidents.session(PEER.parse().unwrap(), start);
    fixture.incidents.subscribe(&mut states_only, true, false, start);
    let step = fixture.active_poll(&mut states_only, start + Duration::from_secs(500));
    assert!(bus_events(&step.messages).is_empty());
}

#[test]
fn info_events_are_only_logged_and_moved() {
    let mut fixture = Fixture::new("info");
    fixture.spool("1a2b3c4d-100-1", "time_step", "info", 1.0, "stepped by 3600 s");
    fixture.scan(2.0);
    assert_eq!(fixture.delivered(), vec!["1a2b3c4d-100-1".to_string()]);
    assert!(fixture.incidents.lock().queue.is_empty());
    assert_eq!(fixture.incidents.statistics().time_steps, vec!["boot 1a2b3c4d uptime 1.00: stepped by 3600 s".to_string()]);
    for index in 0..12 {
        fixture.spool(&format!("1a2b3c4d-{}-1", 200 + index), "time_step", "info", 2.0, &format!("step {index}"));
    }
    fixture.scan(3.0);
    let steps = fixture.incidents.statistics().time_steps;
    assert_eq!(steps.len(), TIME_STEPS);
    assert!(steps.last().unwrap().ends_with("step 11"));
}

#[test]
fn equal_incidents_merge_into_one_summary_at_the_window_end() {
    let mut fixture = Fixture::new("merge");
    for (index, up) in [10.0, 20.0, 30.0].iter().enumerate() {
        fixture.spool(&format!("1a2b3c4d-{}-1", (up * 100.0) as u64), "browser_recovery", "warning", *up, &format!("crash reload {index}"));
    }
    fixture.spool("1a2b3c4d-4000-1", "network_recovery", "warning", 40.0, "restart");
    fixture.scan(41.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(120));
    let events = bus_events(&step.messages);
    assert_eq!(events.iter().map(|event| event["incident_id"].as_str()).collect::<Vec<_>>(), vec!["1a2b3c4d-1000-1", "1a2b3c4d-4000-1"]);
    fixture.answer(&mut session, 2);
    fixture.scan(609.0);
    assert!(bus_events(&fixture.active_poll(&mut session, start + Duration::from_secs(121)).messages).is_empty());
    fixture.scan(610.0);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(122));
    let events = bus_events(&step.messages);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["incident_id"], "1a2b3c4d-3000-1");
    assert_eq!(events[0]["count"], "3");
    assert_eq!(events[0]["first_uptime"], "10.00");
    assert_eq!(events[0]["occurred_uptime"], "30.00");
    fixture.answer(&mut session, 2);
    assert_eq!(fixture.delivered().len(), 4);
}

#[test]
fn an_unknown_kind_reaches_the_bus_but_never_the_event_entity() {
    let mut fixture = Fixture::new("unknown-kind");
    fixture.spool("1a2b3c4d-100-1", "new_kind", "warning", 1.0, "something");
    fixture.scan(2.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(120));
    assert_eq!(bus_events(&step.messages)[0]["kind"], "new_kind");
    assert!(!step.messages.iter().any(|message| matches!(message, Message::Event(_))));
}

#[test]
fn the_details_are_redacted_before_they_leave() {
    let mut fixture = Fixture::new("redacted");
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "lost 0e:00:00:00:12:34 at 203.0.113.9");
    fixture.scan(2.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(120));
    assert_eq!(bus_events(&step.messages)[0]["detail"], "lost <mac> at <ipv4>");
}

#[test]
fn the_restart_sensors_follow_the_boot_record_and_the_counters() {
    let mut fixture = Fixture::new("restart");
    fixture.scan(1.0);
    let sensors = fixture.incidents.lock().sensors.clone();
    assert_eq!((sensors.restart_reason, sensors.restart_detail), (None, None));
    fs::write(&fixture.paths().last_boot, "boot=1a2b3c4d\nseq=9\nprev=0f0e0d0c\nreason=watchdog reset\nby=-\nending=sudden reset\ndetail=last sign of life at 203.0.113.9\nalive_utc=2026-12-02T00:34:56Z\nalive_up=99\n").unwrap();
    fs::write(&fixture.paths().fault_restarts, "4\n").unwrap();
    fixture.incidents.read_counters();
    fixture.scan(2.0);
    let sensors = fixture.incidents.lock().sensors.clone();
    assert_eq!(sensors.restart_reason.as_deref(), Some("watchdog reset"));
    assert_eq!(sensors.restart_detail.as_deref(), Some("last sign of life at <ipv4>"));
    assert_eq!(sensors.fault_restarts, Some(4));
    assert_eq!(sensors.power_cuts, None);

    fixture.spool("1a2b3c4d-100-1", "watchdog_reset", "warning", 1.0, "watchdog reset");
    fixture.scan(3.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    fixture.active_poll(&mut session, start + Duration::from_secs(120));
    assert_eq!(fixture.incidents.lock().sensors.incident_time.as_deref(), Some("2026-12-02T00:34:56+00:00"));
    let reloaded = Incidents::with_paths(Paths {
        spool: fixture.paths().spool.clone(),
        last_boot: fixture.paths().last_boot.clone(),
        state: fixture.paths().state.clone(),
        fault_restarts: fixture.paths().fault_restarts.clone(),
        power_cuts: fixture.paths().power_cuts.clone(),
        history: fixture.paths().history.clone(),
        wlan: fixture.paths().wlan.clone(),
    }, false);
    let sensors = reloaded.lock().sensors.clone();
    assert_eq!(sensors.incident_detail.as_deref(), Some("watchdog reset"));
    assert_eq!(sensors.incident_time.as_deref(), Some("2026-12-02T00:34:56+00:00"));
}

#[test]
fn sensor_changes_are_published_once_and_the_dump_never_contains_the_event() {
    let fixture = Fixture::new("publish");
    let start = Instant::now();
    let mut session = fixture.incidents.session(PEER.parse().unwrap(), start);
    let dump = fixture.incidents.sensor_dump(&mut session);
    assert_eq!(dump.len(), 7);
    assert!(dump.iter().all(|message| matches!(message, Message::Reading(..))));
    fixture.incidents.subscribe(&mut session, true, false, start);
    fixture.incidents.lock().sensors.power_cuts = Some(2);
    let step = fixture.incidents.poll(&mut session, start + Duration::from_secs(1));
    assert_eq!(step.messages, vec![Message::Reading(Sensor::PowerCuts, Reading::Count(Some(2)))]);
    assert!(fixture.incidents.poll(&mut session, start + Duration::from_secs(2)).messages.is_empty());
}

#[test]
fn delivery_waits_for_the_time_answer_for_at_most_the_hold() {
    let mut fixture = Fixture::new("held");
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart");
    fixture.scan(2.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    fixture.incidents.hold(&mut session, Some(start + Duration::from_secs(122)));
    assert!(bus_events(&fixture.active_poll(&mut session, start + Duration::from_secs(120)).messages).is_empty());
    assert_eq!(bus_events(&fixture.active_poll(&mut session, start + Duration::from_secs(122)).messages).len(), 1);

    let mut answered = fixture.subscribed(OTHER_PEER, start);
    fixture.incidents.hold(&mut answered, Some(start + Duration::from_secs(200)));
    assert!(bus_events(&fixture.active_poll(&mut answered, start + Duration::from_secs(120)).messages).is_empty());
    fixture.incidents.hold(&mut answered, None);
    assert_eq!(bus_events(&fixture.active_poll(&mut answered, start + Duration::from_secs(121)).messages).len(), 1);
}

#[test]
fn ending_the_grace_sends_the_backlog_at_once() {
    let mut fixture = Fixture::new("end-grace");
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart");
    fixture.scan(2.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    assert!(bus_events(&fixture.active_poll(&mut session, start + Duration::from_secs(5)).messages).is_empty());
    fixture.incidents.end_grace(&mut session, start + Duration::from_secs(6));
    assert_eq!(bus_events(&fixture.active_poll(&mut session, start + Duration::from_secs(6)).messages).len(), 1);
}

#[test]
fn the_sensor_readings_go_out_before_the_event_frames() {
    let mut fixture = Fixture::new("order");
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart");
    fixture.scan(2.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(120));
    let reading = step.messages.iter().position(|message| matches!(message, Message::Reading(Sensor::IncidentDetail, _))).unwrap();
    let event = step.messages.iter().position(|message| matches!(message, Message::Event(_))).unwrap();
    let bus = step.messages.iter().position(|message| matches!(message, Message::BusEvent(_))).unwrap();
    assert!(reading < event && event < bus);
}

#[test]
fn confirmed_incidents_are_not_sent_again_after_a_clean_stop() {
    let mut fixture = Fixture::new("no-requeue");
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart");
    fixture.scan(2.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    fixture.active_poll(&mut session, start + Duration::from_secs(120));
    fixture.answer(&mut session, 2);
    fixture.incidents.disconnect_requested(&mut session);
    fixture.incidents.end(session, false, start + Duration::from_secs(130));
    assert!(fixture.incidents.lock().queue.is_empty());
}

fn delivered_file(fixture: &Fixture, name: &str) -> String {
    fs::read_to_string(fixture.paths().spool.join("delivered").join(name)).unwrap()
}

#[test]
fn a_confirmed_delivery_notes_what_was_sent_in_every_moved_file() {
    let mut fixture = Fixture::new("sent-notes");
    for (index, up) in [10.0, 20.0, 30.0].iter().enumerate() {
        fixture.spool(&format!("1a2b3c4d-{}-1", (up * 100.0) as u64), "browser_recovery", if index == 1 { "critical" } else { "warning" }, *up, &format!("crash reload {index}"));
    }
    fixture.scan(41.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    fixture.active_poll(&mut session, start + Duration::from_secs(120));
    fixture.answer(&mut session, 2);
    let first = delivered_file(&fixture, "1a2b3c4d-1000-1");
    assert!(first.contains("sent_id=1a2b3c4d-1000-1\nsent_count=1\nsent_severity=warning\n"), "{first}");
    assert!(first.contains("\nsent_first_up=10.00\nsent_first_utc="), "{first}");
    assert!(first.ends_with("\ndetail=crash reload 0\n"), "{first}");
    fixture.scan(610.0);
    fixture.active_poll(&mut session, start + Duration::from_secs(121));
    fixture.answer(&mut session, 2);
    let middle = delivered_file(&fixture, "1a2b3c4d-2000-1");
    assert!(middle.contains("sent_id=1a2b3c4d-3000-1\ndetail=crash reload 1\n"), "{middle}");
    assert!(!middle.contains("sent_count"));
    let last = delivered_file(&fixture, "1a2b3c4d-3000-1");
    for expected in ["sent_id=1a2b3c4d-3000-1\n", "sent_count=3\n", "sent_severity=critical\n", "sent_first_boot=1a2b3c4d\n", "sent_first_up=10.00\n"] {
        assert!(last.contains(expected), "{expected} in {last}");
    }
}

#[test]
fn a_replay_ends_the_grace_and_resends_the_history_once_per_connection_and_ten_minutes() {
    let mut fixture = Fixture::new("replay");
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart");
    fixture.scan(2.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    assert!(bus_events(&fixture.active_poll(&mut session, start + Duration::from_secs(5)).messages).is_empty());
    assert!(fixture.incidents.replay(&mut session, start + Duration::from_secs(6)).is_some());
    let step = fixture.active_poll(&mut session, start + Duration::from_secs(6));
    assert_eq!(bus_events(&step.messages)[0]["repeat"], "false");
    assert!(step.messages.contains(&Message::Event("network_recovery".into())));
    assert!(fixture.incidents.replay(&mut session, start + Duration::from_secs(7)).is_none());
    let mut other = fixture.subscribed(OTHER_PEER, start + Duration::from_secs(8));
    assert!(fixture.incidents.replay(&mut other, start + Duration::from_secs(9)).is_none());
    assert_eq!(other.grace_until, Some(start + Duration::from_secs(9)));
    let claimed = fixture.incidents.replay(&mut other, start + Duration::from_secs(607)).unwrap();
    assert!(fixture.incidents.replay(&mut session, start + Duration::from_secs(700)).is_none());
    fixture.incidents.release_replay(&claimed);
    assert!(fixture.incidents.replay(&mut other, start + Duration::from_secs(701)).is_some());
    let mut third = fixture.subscribed(PEER, start + Duration::from_secs(702));
    assert!(fixture.incidents.replay(&mut third, start + Duration::from_secs(703)).is_none());
}

#[test]
fn a_clean_stop_of_home_assistant_lifts_the_ten_minutes() {
    let fixture = Fixture::new("replay-clean-stop");
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    assert!(fixture.incidents.replay(&mut session, start).is_some());
    let mut tool = fixture.incidents.session(OTHER_PEER.parse().unwrap(), start);
    fixture.incidents.subscribe(&mut tool, true, false, start);
    fixture.incidents.disconnect_requested(&mut tool);
    fixture.incidents.end(tool, false, start + Duration::from_secs(1));
    let mut early = fixture.subscribed(OTHER_PEER, start + Duration::from_secs(2));
    assert!(fixture.incidents.replay(&mut early, start + Duration::from_secs(2)).is_none());
    fixture.incidents.disconnect_requested(&mut session);
    fixture.incidents.end(session, false, start + Duration::from_secs(30));
    let mut quick = fixture.subscribed(PEER, start + Duration::from_secs(40));
    assert!(fixture.incidents.replay(&mut quick, start + Duration::from_secs(40)).is_none());
    let mut restarted = fixture.subscribed(PEER, start + Duration::from_secs(120));
    assert!(fixture.incidents.replay(&mut restarted, start + Duration::from_secs(120)).is_some());
    let mut after = fixture.subscribed(PEER, start + Duration::from_secs(200));
    assert!(fixture.incidents.replay(&mut after, start + Duration::from_secs(200)).is_none());
}

#[test]
fn a_replay_before_the_subscription_still_ends_the_grace() {
    let fixture = Fixture::new("replay-early");
    let start = Instant::now();
    let mut session = fixture.incidents.session(PEER.parse().unwrap(), start);
    fixture.incidents.replay(&mut session, start + Duration::from_secs(1));
    fixture.incidents.subscribe(&mut session, true, false, start + Duration::from_secs(2));
    fixture.incidents.subscribe(&mut session, false, true, start + Duration::from_secs(3));
    assert_eq!(session.grace_until, Some(start + Duration::from_secs(3)));
}

#[test]
fn the_replay_sends_only_bus_events_and_leaves_the_sensors_alone() {
    let mut fixture = Fixture::new("replay-messages");
    fixture.spool("1a2b3c4d-100-1", "network_recovery", "warning", 1.0, "restart at 203.0.113.9");
    fixture.spool("1a2b3c4d-200-1", "time_step", "info", 2.0, "stepped");
    fixture.scan(3.0);
    let start = Instant::now();
    let mut session = fixture.subscribed(PEER, start);
    fixture.active_poll(&mut session, start + Duration::from_secs(120));
    fixture.answer(&mut session, 2);
    let history = format!(
        "kind=power_loss severity=critical boot=0a0b0c0d seq=8 up=50.00 utc=- sent_id=0a0b0c0d-5000-7 detail=power cut  delivered_boot=1a2b3c4d delivered_up={:.0} delivered_utc=- id=0a0b0c0d-5000-7\n",
        clock::uptime()
    );
    fs::write(&fixture.paths().history, history).unwrap();
    let sensors = fixture.incidents.sensors();
    let messages = fixture.incidents.replay_messages().unwrap();
    assert!(messages.iter().all(|message| matches!(message, Message::BusEvent(_))));
    let events = bus_events(&messages);
    assert_eq!(events.iter().map(|event| event["incident_id"].as_str()).collect::<Vec<_>>(), vec!["0a0b0c0d-5000-7", "1a2b3c4d-100-1"]);
    assert!(events.iter().all(|event| event["repeat"] == "true"));
    assert_eq!(events[1]["detail"], "restart at <ipv4>");
    assert_eq!(fixture.incidents.sensors(), sensors);
    fs::remove_file(&fixture.paths().history).unwrap();
    assert_eq!(bus_events(&fixture.incidents.replay_messages().unwrap()).len(), 1);
}
