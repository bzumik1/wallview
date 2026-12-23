use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::bootloader::{upload, Upload, UploadEvent, UploadWatch, BLOCK};
use super::flasher::{install, probe, Outcome, Payload, Running, Step};
use super::gbl::tests::image;
use super::images::{Firmware, Image};
use super::simulator::{Chip, Flash, GUARD_LINE, RCP_VERSION, ROUTER_GUARD_LINE};
use super::ezsp::{self, EchoReport, FlowControl, Info};
use super::link::Link;
use super::{border_router_flow, flashing, flow_choice, guard_upload, resolve_flow, stored_mode, FlowGuard, CTS_LOST, probe_after_hand_flash, BridgeKind, FlowChoice, Mode, Radio, Service, State};
use crate::update::Update;

fn payload(firmware: Firmware) -> Payload {
    let metadata = match firmware {
        Firmware::ZigbeeNcp => r#"{"fw_type":"zigbee_ncp","ezsp_version":"9.1.1.2","baudrate":115200}"#,
        Firmware::OpenThreadRcp => r#"{"fw_type":"openthread_rcp","ot_rcp_version":"SL-OPENTHREAD/3.1.1.0","baudrate":115200}"#,
        Firmware::ZigbeeRouter => r#"{"fw_type":"zigbee_router","sdk_version":"2026.6.1","baudrate":115200}"#,
    };
    Payload { firmware, name: firmware.id().into(), data: image(metadata, 1000) }
}

fn ncp_info(flow_control: Option<FlowControl>) -> Info {
    Info { protocol: 19, stack_version: "9.1.1.2".into(), flow_control }
}

fn run(chip: &mut Chip, target: Firmware, fallback: Option<Firmware>) -> Outcome {
    let running = probe(chip, None).unwrap();
    let fallback = fallback.map(payload);
    install(chip, &payload(target), fallback.as_ref(), &running, &mut |_| Ok(()), &mut |_| {}).unwrap()
}

fn run_recording(chip: &mut Chip, target: Firmware, fallback: Option<Firmware>) -> (Outcome, Vec<Firmware>, Vec<String>) {
    let running = probe(chip, None).unwrap();
    let fallback = fallback.map(payload);
    let mut markers = Vec::new();
    let mut guards = Vec::new();
    let outcome = {
        let mut before = |payload: &Payload| {
            markers.push(payload.firmware);
            Ok(())
        };
        let mut progress = |step: Step| {
            if let Step::Guard(line) = step {
                guards.push(line.to_string());
            }
        };
        install(chip, &payload(target), fallback.as_ref(), &running, &mut before, &mut progress).unwrap()
    };
    (outcome, markers, guards)
}

#[test]
fn probe_tells_every_application_apart() {
    assert!(matches!(probe(&mut Chip::running(Firmware::ZigbeeNcp), None).unwrap(), Running::Ezsp(info) if info.protocol == 19 && info.stack_version == "9.1.1.2"));
    let mut no_version_info = Chip::running(Firmware::ZigbeeNcp);
    no_version_info.faults.no_version_info = true;
    assert!(matches!(probe(&mut no_version_info, None).unwrap(), Running::Ezsp(info) if info.protocol == 19 && info.stack_version == "9.1.1"));
    assert_eq!(probe(&mut Chip::running(Firmware::OpenThreadRcp), None).unwrap(), Running::Spinel(RCP_VERSION.into()));
    assert_eq!(probe(&mut Chip::running(Firmware::ZigbeeRouter), Some(Firmware::ZigbeeRouter)).unwrap(), Running::Router("9.1.1.2 GA".into()));
    assert_eq!(probe(&mut Chip::in_bootloader(Flash::Empty), None).unwrap(), Running::Bootloader("1.12.00".into()));
    let mut silent = Chip::running(Firmware::ZigbeeNcp);
    silent.faults.silent_application = true;
    assert_eq!(probe(&mut silent, None).unwrap(), Running::Silent);
}

#[test]
fn every_application_switches_to_every_other_one() {
    for (from, to) in [
        (Firmware::ZigbeeNcp, Firmware::OpenThreadRcp),
        (Firmware::OpenThreadRcp, Firmware::ZigbeeNcp),
        (Firmware::ZigbeeRouter, Firmware::ZigbeeNcp),
        (Firmware::ZigbeeNcp, Firmware::ZigbeeRouter),
    ] {
        let mut chip = Chip::running(from);
        let outcome = run(&mut chip, to, Some(from));
        assert!(matches!(outcome, Outcome::Installed(ref running) if running.firmware() == Some(to)), "{from:?} -> {to:?}: {outcome:?}");
        assert_eq!(chip.application(), Some(to));
        assert_eq!(chip.uploads, 1);
        assert!(!chip.partial_started);
    }
}

#[test]
fn a_rejected_upload_is_retried_from_the_menu() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.reject_uploads = 1;
    assert!(matches!(run(&mut chip, Firmware::OpenThreadRcp, None), Outcome::Installed(_)));
    assert_eq!(chip.uploads, 2);
}

#[test]
fn refused_xmodem_blocks_are_sent_again() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.refuse_blocks = vec![2, 5, 5];
    assert!(matches!(run(&mut chip, Firmware::OpenThreadRcp, None), Outcome::Installed(_)));
    assert_eq!(chip.uploads, 1);
}

#[test]
fn a_lost_xmodem_reply_restarts_the_upload_instead_of_sending_the_block_again() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.lose_block_replies = vec![2];
    assert!(matches!(run(&mut chip, Firmware::OpenThreadRcp, None), Outcome::Installed(_)));
    assert_eq!(chip.uploads, 2);
    assert!(!chip.partial_started);
    assert!(!chip.menu_input.contains(&0x01));
}

#[test]
fn a_lost_reply_to_the_end_of_the_upload_keeps_the_upload() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.lose_end_reply = true;
    assert!(matches!(run(&mut chip, Firmware::OpenThreadRcp, None), Outcome::Installed(_)));
    assert_eq!(chip.uploads, 1);
}

#[test]
fn an_unfinished_flash_never_counts_as_ready() {
    let ncp = Running::Ezsp(ncp_info(Some(FlowControl::Hardware)));
    let mut state = super::State { running: Some(ncp), ..Default::default() };
    assert!(super::ready_for(&state, super::Mode::ZigbeeCoordinator));
    state.marker = Some(super::Mode::ZigbeeCoordinator);
    assert!(!super::ready_for(&state, super::Mode::ZigbeeCoordinator));
    assert!(super::ready_for(&state, super::Mode::Off));
    state.running = None;
    assert!(!super::ready_for(&state, super::Mode::ZigbeeCoordinator));
}

#[test]
fn two_failed_uploads_fall_back_to_the_previous_firmware() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.cut_uploads = 2;
    let outcome = run(&mut chip, Firmware::OpenThreadRcp, Some(Firmware::ZigbeeNcp));
    assert!(matches!(outcome, Outcome::FellBack { ref running, ref error } if running.firmware() == Some(Firmware::ZigbeeNcp) && error.contains("flash write error")), "{outcome:?}");
    assert_eq!(chip.application(), Some(Firmware::ZigbeeNcp));
    assert_eq!(chip.uploads, 3);
    assert!(!chip.partial_started);
}

#[test]
fn an_image_that_starts_into_the_bootloader_goes_straight_to_the_fallback() {
    for previous in [Firmware::ZigbeeNcp, Firmware::OpenThreadRcp] {
        let mut chip = Chip::running(previous);
        chip.faults.guard_rejects = Some(Firmware::ZigbeeRouter);
        let (outcome, markers, guards) = run_recording(&mut chip, Firmware::ZigbeeRouter, Some(previous));
        match &outcome {
            Outcome::FellBack { running, error } => {
                assert_eq!(running.firmware(), Some(previous));
                assert!(error.contains("Zigbee router started into the bootloader"), "{error}");
                assert!(error.contains(GUARD_LINE), "{error}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(chip.application(), Some(previous));
        assert_eq!(chip.uploads, 2);
        assert_eq!(markers, vec![previous]);
        assert_eq!(guards, vec![GUARD_LINE.to_string()]);
    }
}

#[test]
fn a_restart_between_the_rejected_image_and_the_fallback_finishes_the_fallback() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.guard_rejects = Some(Firmware::ZigbeeRouter);
    let running = probe(&mut chip, None).unwrap();
    let mut rewritten = Vec::new();
    let outcome = install(
        &mut chip,
        &payload(Firmware::ZigbeeRouter),
        Some(&payload(Firmware::ZigbeeNcp)),
        &running,
        &mut |payload| {
            rewritten.push(payload.firmware);
            Err("the agent stopped".into())
        },
        &mut |_| {},
    )
    .unwrap();
    assert!(matches!(outcome, Outcome::Rejected { running: Running::Bootloader(_), .. }), "{outcome:?}");
    assert_eq!(rewritten, vec![Firmware::ZigbeeNcp]);
    assert_eq!(chip.uploads, 1);
    assert!(chip.in_menu());
    let after_restart = probe(&mut chip, Some(Firmware::ZigbeeNcp)).unwrap();
    assert!(matches!(after_restart, Running::Bootloader(_)));
    let outcome = install(&mut chip, &payload(Firmware::ZigbeeNcp), Some(&payload(Firmware::ZigbeeNcp)), &after_restart, &mut |_| Ok(()), &mut |_| {}).unwrap();
    assert!(matches!(outcome, Outcome::Installed(ref running) if running.firmware() == Some(Firmware::ZigbeeNcp)), "{outcome:?}");
    assert_eq!(chip.uploads, 2);
}

#[test]
fn a_rejected_image_without_a_fallback_is_not_retried_and_leaves_the_radio_in_the_bootloader() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.guard_rejects = Some(Firmware::ZigbeeRouter);
    let outcome = run(&mut chip, Firmware::ZigbeeRouter, None);
    assert!(matches!(outcome, Outcome::Rejected { running: Running::Bootloader(_), ref error } if error.contains(GUARD_LINE)), "{outcome:?}");
    assert_eq!(chip.uploads, 1);
    assert!(chip.in_menu());
}

#[test]
fn a_fallback_equal_to_the_rejected_image_is_not_installed() {
    let mut chip = Chip::running(Firmware::ZigbeeRouter);
    chip.faults.guard_rejects = Some(Firmware::ZigbeeRouter);
    let outcome = run(&mut chip, Firmware::ZigbeeRouter, Some(Firmware::ZigbeeRouter));
    assert!(matches!(outcome, Outcome::Rejected { .. }), "{outcome:?}");
    assert_eq!(chip.uploads, 1);
}

#[test]
fn a_complete_upload_without_a_menu_afterwards_is_tried_again() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.menu_lost_after_uploads = 1;
    let outcome = run(&mut chip, Firmware::OpenThreadRcp, None);
    assert!(matches!(outcome, Outcome::Installed(_)), "{outcome:?}");
    assert_eq!(chip.uploads, 2);
}

#[test]
fn a_long_guard_line_is_cut() {
    let line = format!("{GUARD_LINE} {}", "x".repeat(300));
    let output = format!("noise\r\n{line}\r\n");
    assert_eq!(super::flasher::guard_line(output.as_bytes()).unwrap().chars().count(), 120);
}

#[test]
fn a_fallback_marker_with_mode_off_is_finished_by_apply() {
    let radio = radio(Mode::Off, &[Firmware::OpenThreadRcp]);
    {
        let mut state = radio.state();
        state.marker = Some(Mode::Off);
        state.marker_firmware = Some(Firmware::OpenThreadRcp);
        state.running = Some(Running::Bootloader("1.12.00".into()));
        state.last_error = "fallback failed".into();
    }
    assert!(radio.status().contains("Thread (OpenThread RCP)"), "{}", radio.status());
    assert!(radio.can_recover(radio.state().marker_firmware));
    radio.apply();
    assert_eq!(radio.state().job, Some(super::Job::Resume(Firmware::OpenThreadRcp, Mode::Off)));
}

#[test]
fn a_rejected_fallback_is_final() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.cut_uploads = 2;
    chip.faults.guard_rejects = Some(Firmware::ZigbeeRouter);
    let (outcome, markers, _) = run_recording(&mut chip, Firmware::OpenThreadRcp, Some(Firmware::ZigbeeRouter));
    assert!(matches!(outcome, Outcome::Rejected { running: Running::Bootloader(_), .. }), "{outcome:?}");
    assert_eq!(chip.uploads, 3);
    assert_eq!(markers, vec![Firmware::ZigbeeRouter]);
    assert!(chip.in_menu());
    assert!(!chip.partial_started);
}

#[test]
fn apply_with_an_off_marker_and_a_pending_mode_switches_to_the_pending_mode() {
    let radio = radio(Mode::Off, &[Firmware::ZigbeeNcp]);
    {
        let mut state = radio.state();
        state.marker = Some(Mode::Off);
        state.marker_firmware = Some(Firmware::ZigbeeNcp);
        state.running = Some(Running::Bootloader("1.12.00".into()));
        state.pending = Some((Mode::ZigbeeCoordinator, Instant::now()));
    }
    radio.apply();
    assert_eq!(radio.state().job, Some(super::Job::Switch(Mode::ZigbeeCoordinator)));
}

#[test]
fn apply_with_an_off_marker_and_a_connected_host_queues_nothing() {
    let radio = radio(Mode::Off, &[Firmware::OpenThreadRcp]);
    {
        let mut state = radio.state();
        state.marker = Some(Mode::Off);
        state.marker_firmware = Some(Firmware::OpenThreadRcp);
        state.running = Some(Running::Bootloader("1.12.00".into()));
    }
    radio.set_client(true);
    radio.apply();
    assert_eq!(radio.state().job, None);
    assert_eq!(radio.state().last_error, super::HOST_CONNECTED);
}

#[test]
fn the_recovery_bridge_follows_the_off_markers_firmware() {
    let state = |last_error: &str| State {
        running: Some(Running::Bootloader("1.12.00".into())),
        marker: Some(Mode::Off),
        marker_firmware: Some(Firmware::ZigbeeNcp),
        last_error: last_error.into(),
        ..Default::default()
    };
    assert_eq!(radio(Mode::Off, &[Firmware::ZigbeeNcp]).bridge_kind(&state("")), None);
    assert_eq!(radio(Mode::Off, &[]).bridge_kind(&state("")), Some(BridgeKind::Recovery));
    assert_eq!(radio(Mode::Off, &[Firmware::ZigbeeNcp]).bridge_kind(&state("block 3 of 9 was not acknowledged")), Some(BridgeKind::Recovery));
}

#[test]
fn the_last_guard_line_is_kept_for_the_status() {
    let radio = radio(Mode::ZigbeeCoordinator, &[]);
    radio.report(Step::Guard(GUARD_LINE));
    radio.set_running(Some(Running::Bootloader("1.12.00".into())));
    assert!(radio.status().contains(GUARD_LINE), "{}", radio.status());
    radio.set_running(Some(Running::Silent));
    assert!(!radio.state().guard_line.is_empty());
    radio.set_running(Some(Running::Spinel(RCP_VERSION.into())));
    assert!(radio.state().guard_line.is_empty());
}

#[test]
fn a_partial_image_is_never_started() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.cut_uploads = 4;
    let outcome = run(&mut chip, Firmware::OpenThreadRcp, Some(Firmware::ZigbeeNcp));
    assert!(matches!(outcome, Outcome::Stuck { running: Running::Bootloader(_), ref error } if error.contains("waits in the bootloader")), "{outcome:?}");
    assert_eq!(chip.flash, Flash::Partial);
    assert!(chip.in_menu());
    assert!(!chip.partial_started);
    assert_eq!(chip.uploads, 4);
}

#[test]
fn a_radio_left_in_the_bootloader_is_flashed_without_running_it() {
    let mut chip = Chip::in_bootloader(Flash::Partial);
    assert!(matches!(run(&mut chip, Firmware::ZigbeeNcp, None), Outcome::Installed(_)));
    assert!(!chip.partial_started);
    assert_eq!(chip.application(), Some(Firmware::ZigbeeNcp));
}

#[test]
fn an_ncp_that_restarts_without_answering_still_reaches_the_bootloader() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.silent_launch = true;
    assert!(matches!(run(&mut chip, Firmware::OpenThreadRcp, None), Outcome::Installed(_)));
}

#[test]
fn a_refused_bootloader_start_leaves_the_radio_untouched() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.launch_refused = true;
    let outcome = run(&mut chip, Firmware::OpenThreadRcp, None);
    assert!(matches!(outcome, Outcome::NotStarted { running: Running::Ezsp(_), .. }), "{outcome:?}");
    assert_eq!(chip.uploads, 0);
    assert_eq!(chip.application(), Some(Firmware::ZigbeeNcp));
}

#[test]
fn a_silent_radio_is_not_flashed() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.silent_application = true;
    assert!(matches!(run(&mut chip, Firmware::OpenThreadRcp, None), Outcome::NotStarted { running: Running::Silent, .. }));
    assert_eq!(chip.uploads, 0);
}

#[test]
fn new_firmware_that_does_not_answer_is_reported() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.silent_new_application = true;
    let outcome = run(&mut chip, Firmware::OpenThreadRcp, None);
    assert!(matches!(outcome, Outcome::Stuck { running: Running::Silent, ref error } if error.contains("does not answer")), "{outcome:?}");
}

#[test]
fn block_bytes_never_reach_a_bootloader_that_left_xmodem() {
    let cases = [(None, Duration::ZERO), (None, Duration::from_millis(150)), (Some(0x06), Duration::ZERO), (Some(0x15), Duration::ZERO)];
    for (reply, delay) in cases {
        let mut chip = Chip::in_bootloader(Flash::Partial);
        chip.faults.leave_after_block = Some((3, reply, delay));
        let outcome = upload(&mut chip, &vec![b'2'; BLOCK * 8], &mut |_| {}).unwrap();
        assert!(matches!(outcome, Upload::Failed(ref error) if error.contains("timeout")), "{reply:?} {delay:?}: {outcome:?}");
        assert!(!chip.menu_input.contains(&0x01), "{reply:?} {delay:?}: {:?}", chip.menu_input);
        assert!(!chip.menu_input.contains(&b'2'), "{reply:?} {delay:?}: {:?}", chip.menu_input);
        assert!(!chip.partial_started);
        assert!(chip.in_menu());
    }
}

#[test]
fn a_bootloader_that_left_xmodem_gets_a_fresh_upload() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.leave_after_block = Some((2, None, Duration::from_millis(150)));
    assert!(matches!(run(&mut chip, Firmware::OpenThreadRcp, None), Outcome::Installed(_)));
    assert_eq!(chip.uploads, 2);
    assert!(!chip.partial_started);
    assert!(!chip.menu_input.contains(&0x01));
}

fn radio(mode: Mode, images: &[Firmware]) -> Radio {
    Radio { thread_open: true, router_open: true, ..gated_radio(mode, images) }
}

fn gated_radio(mode: Mode, images: &[Firmware]) -> Radio {
    let images = images
        .iter()
        .map(|firmware| Image { firmware: *firmware, version: "1".into(), path: PathBuf::from(format!("{}.gbl", firmware.id())), sha256: String::new() })
        .collect();
    Radio {
        mode: Arc::new(Mutex::new(mode)),
        store: Arc::new(Mutex::new(())),
        client: Arc::new(AtomicBool::new(false)),
        changes: Arc::new(AtomicU64::new(0)),
        state: Arc::new(Mutex::new(State::default())),
        images: Arc::new(images),
        update: Update::load(),
        thread_open: false,
        router_open: false,
    }
}

#[test]
fn a_flash_record_must_identify_the_firmware_and_a_compatible_mode() {
    assert_eq!(super::parse_marker("zigbee_ncp zigbee-coordinator\n"), Some((Firmware::ZigbeeNcp, Mode::ZigbeeCoordinator)));
    assert_eq!(super::parse_marker("openthread_rcp off\n"), Some((Firmware::OpenThreadRcp, Mode::Off)));
    for broken in ["", "zigbee_ncp", "unknown off", "zigbee_ncp thread", "zigbee_ncp off extra", "zigbee_ncp unknown"] {
        assert_eq!(super::parse_marker(broken), None);
    }
}

#[test]
fn radio_repair_requires_live_matching_firmware_and_durable_removal() {
    use crate::operation::Kind;
    let radio = radio(Mode::ZigbeeCoordinator, &[Firmware::ZigbeeNcp]);
    let gate = &radio.update.operations;
    let changes = radio.changes();
    gate.set_radio_repair(true);
    assert!(radio.changes() > changes);
    let running = probe(&mut Chip::running(Firmware::ZigbeeNcp), None).unwrap();
    radio.set_running(Some(running.clone()));
    assert!(radio.status().contains("Apply radio mode"));
    assert_eq!(radio.wanted_service(), None);
    for kind in [Kind::Restart, Kind::Install, Kind::Previous] {
        assert!(gate.reserve(kind).is_ok(), "{kind:?}");
    }
    assert!(gate.reserve(Kind::Network).is_err());
    radio.apply();
    let (job, reservation) = radio.take_job().unwrap();
    for kind in [Kind::Restart, Kind::Install, Kind::Previous] {
        assert_eq!(gate.reserve(kind).err(), Some("The radio is being flashed."), "{kind:?}");
    }
    assert_eq!(job, super::Job::Repair(Mode::ZigbeeCoordinator));
    for other in [Running::Silent, Running::Bootloader("1".into()), probe(&mut Chip::running(Firmware::OpenThreadRcp), None).unwrap()] {
        assert!(radio.repair_marker(Mode::ZigbeeCoordinator, &other, || panic!("unexpected removal")).is_err());
    }
    assert!(radio.repair_marker(Mode::ZigbeeCoordinator, &running, || Err(std::io::ErrorKind::PermissionDenied.into())).is_err());
    drop(reservation);
    assert!(gate.radio_repair());
    assert!(gate.reserve(Kind::Network).is_err());
    let reservation = gate.reserve(Kind::Radio).unwrap();
    radio.repair_marker(Mode::ZigbeeCoordinator, &running, || Ok(())).unwrap();
    assert!(gate.reserve(Kind::Restart).is_err());
    drop(reservation);
    assert!(gate.reserve(Kind::Restart).is_ok());
}

#[test]
fn the_update_is_never_offered_for_the_image_that_runs() {
    let mut coordinator = radio(Mode::ZigbeeCoordinator, &[]);
    coordinator.images = Arc::new(vec![Image { firmware: Firmware::ZigbeeNcp, version: "9.1.1.2".into(), path: PathBuf::from("ncp.gbl"), sha256: String::new() }]);
    let report = |chip: &mut Chip| {
        coordinator.state.lock().unwrap().running = Some(probe(chip, None).unwrap());
        let report = coordinator.update_report();
        (report.current, report.latest)
    };
    assert_eq!(report(&mut Chip::running(Firmware::ZigbeeNcp)), ("9.1.1.2".into(), "9.1.1.2".into()));
    let mut no_version_info = Chip::running(Firmware::ZigbeeNcp);
    no_version_info.faults.no_version_info = true;
    assert_eq!(report(&mut no_version_info), ("9.1.1".into(), "9.1.1".into()));
    let mut disagreeing = Chip::running(Firmware::ZigbeeNcp);
    disagreeing.faults.ncp_versions = Some((19, 0x9110, [9, 2, 0, 0]));
    assert_eq!(report(&mut disagreeing), ("9".into(), "9".into()));
    disagreeing.faults.ncp_versions = Some((19, 0x9100, [9, 1, 1, 2]));
    assert_eq!(report(&mut disagreeing), ("9.1".into(), "9.1".into()));
    let mut factory = Chip::running(Firmware::ZigbeeNcp);
    factory.faults.ncp_versions = Some((8, 0x6A10, [6, 10, 1, 0]));
    assert_eq!(report(&mut factory), ("6.10.1.0".into(), "9.1.1.2".into()));
    let mut older = Chip::running(Firmware::ZigbeeNcp);
    older.faults.ncp_versions = Some((14, 0x8020, [8, 0, 2, 0]));
    assert_eq!(report(&mut older), ("8.0.2.0".into(), "9.1.1.2".into()));
    older.faults.no_version_info = true;
    assert_eq!(report(&mut older), ("8.0.2".into(), "9.1.1.2".into()));
    coordinator.install_update();
    assert!(matches!(coordinator.state.lock().unwrap().job, Some(super::Job::Update)));
    coordinator.state.lock().unwrap().job = None;
    coordinator.state.lock().unwrap().running = Some(probe(&mut Chip::running(Firmware::ZigbeeNcp), None).unwrap());
    coordinator.install_update();
    assert!(coordinator.state.lock().unwrap().job.is_none());
}

#[test]
fn the_bridge_opens_for_a_hand_flash_only_when_the_agent_cannot_recover_the_radio() {
    let bootloader = Some(Running::Bootloader("1.12.00".into()));
    let ncp = Some(Running::Ezsp(ncp_info(Some(FlowControl::Hardware))));
    let state = |running: &Option<Running>, marker: Option<Mode>| State { running: running.clone(), marker, marker_firmware: marker.and_then(Mode::needs), ..Default::default() };
    for mode in Mode::ALL {
        let bare = radio(mode, &[]);
        assert_eq!(bare.bridge_kind(&state(&bootloader, None)), Some(BridgeKind::Recovery), "{mode:?}");
        assert_eq!(bare.bridge_kind(&state(&bootloader, Some(Mode::ZigbeeCoordinator))), Some(BridgeKind::Recovery), "{mode:?}");
        let carrying = radio(mode, &[Firmware::ZigbeeNcp]);
        assert_eq!(carrying.bridge_kind(&state(&bootloader, None)), Some(BridgeKind::Recovery), "{mode:?}");
        assert_eq!(carrying.bridge_kind(&state(&bootloader, Some(Mode::ZigbeeCoordinator))), None, "{mode:?}");
        let busy = State { busy: true, ..state(&bootloader, None) };
        assert_eq!(bare.bridge_kind(&busy), None, "{mode:?}");
        let queued = State { job: Some(super::Job::Update), ..state(&bootloader, None) };
        assert_eq!(bare.bridge_kind(&queued), None, "{mode:?}");
        let failed = State { last_error: "block 3 of 9 was not acknowledged".into(), ..state(&bootloader, Some(Mode::ZigbeeCoordinator)) };
        assert_eq!(carrying.bridge_kind(&failed), Some(BridgeKind::Recovery), "{mode:?}");
    }
    let coordinator = radio(Mode::ZigbeeCoordinator, &[]);
    assert_eq!(coordinator.bridge_kind(&state(&ncp, None)), Some(BridgeKind::Coordinator));
    assert_eq!(coordinator.bridge_kind(&state(&ncp, Some(Mode::ZigbeeCoordinator))), None);
    assert_eq!(radio(Mode::Off, &[]).bridge_kind(&state(&ncp, None)), None);
}

#[test]
fn otbr_agent_gets_hardware_flow_control_only_when_the_file_says_hardware() {
    assert!(border_router_flow(Some("hardware\n")));
    for setting in [None, Some("none\n"), Some(""), Some("auto")] {
        assert!(!border_router_flow(setting), "{setting:?}");
    }
}

#[test]
fn the_border_router_runs_only_in_thread_mode_on_a_running_rcp_and_never_beside_a_job() {
    let rcp = Some(Running::Spinel(RCP_VERSION.into()));
    let ncp = Some(Running::Ezsp(ncp_info(Some(FlowControl::Hardware))));
    let bootloader = Some(Running::Bootloader("1.12.00".into()));
    let state = |running: &Option<Running>| State { running: running.clone(), ..Default::default() };
    let thread = radio(Mode::Thread, &[Firmware::OpenThreadRcp, Firmware::ZigbeeNcp]);
    assert_eq!(thread.service(&state(&rcp)), Some(Service::BorderRouter));
    for running in [&ncp, &Some(Running::Silent), &None] {
        assert_eq!(thread.service(&state(running)), None, "{running:?}");
    }
    assert_eq!(thread.service(&state(&bootloader)), Some(Service::Bridge(BridgeKind::Recovery)));
    let marked = State { marker: Some(Mode::Thread), marker_firmware: Some(Firmware::OpenThreadRcp), ..state(&bootloader) };
    assert_eq!(thread.service(&marked), None);
    for blocked in [
        State { busy: true, ..state(&rcp) },
        State { job: Some(super::Job::Switch(Mode::ZigbeeCoordinator)), ..state(&rcp) },
        State { job: Some(super::Job::Update), ..state(&rcp) },
        State { reprobe: true, ..state(&rcp) },
        State { marker: Some(Mode::Thread), marker_firmware: Some(Firmware::OpenThreadRcp), ..state(&rcp) },
    ] {
        assert_eq!(thread.service(&blocked), None);
    }
    for mode in [Mode::Off, Mode::ZigbeeCoordinator, Mode::ZigbeeRouter] {
        assert_ne!(radio(mode, &[Firmware::OpenThreadRcp]).service(&state(&rcp)), Some(Service::BorderRouter), "{mode:?}");
    }
}

#[test]
fn thread_is_offered_only_through_the_preview_file_until_it_is_proven_on_the_panel() {
    let images = [Firmware::OpenThreadRcp, Firmware::ZigbeeNcp];
    assert!(!gated_radio(Mode::Off, &images).offered().contains(&Mode::Thread));
    assert_eq!(radio(Mode::Off, &images).offered().contains(&Mode::Thread), Path::new(&super::border_router::program()).exists());
    assert_eq!(stored_mode(Some("thread\n"), false, false), Mode::Off);
    assert_eq!(stored_mode(Some("thread\n"), true, false), Mode::Thread);
    assert_eq!(stored_mode(Some("zigbee-coordinator\n"), false, false), Mode::ZigbeeCoordinator);
    assert_eq!(stored_mode(None, true, true), Mode::Off);
}

#[test]
fn a_closed_thread_gate_turns_an_unfinished_rcp_flash_into_no_job_and_never_stores_thread() {
    let images = [Firmware::OpenThreadRcp, Firmware::ZigbeeNcp];
    let gated = gated_radio(Mode::Off, &images);
    *gated.state.lock().unwrap() = State { marker: Some(Mode::Thread), marker_firmware: Some(Firmware::OpenThreadRcp), running: Some(Running::Bootloader("1.12.00".into())), ..Default::default() };
    gated.apply();
    assert!(gated.state.lock().unwrap().job.is_none());
    assert_eq!(gated.status(), "A radio flash did not finish: choose Zigbee coordinator and press Apply radio mode.");
    gated.store_mode(Mode::Thread);
    assert_eq!(gated.mode(), Mode::Off);
    let open = radio(Mode::Off, &images);
    *open.state.lock().unwrap() = State { marker: Some(Mode::Thread), marker_firmware: Some(Firmware::OpenThreadRcp), running: Some(Running::Bootloader("1.12.00".into())), ..Default::default() };
    open.apply();
    assert_eq!(open.state.lock().unwrap().job, Some(super::Job::Switch(Mode::Thread)));
}

#[test]
fn a_flash_and_an_os_update_never_run_together() {
    use crate::operation::Kind;
    let bridge = radio(Mode::ZigbeeCoordinator, &[]);
    let update = &bridge.update;
    let owner = update.operations.reserve(Kind::Install).unwrap();
    let mut hold = None;
    assert!(!guard_upload(&bridge, &[UploadEvent::Began], &mut hold, &super::Gate::default()));
    assert!(hold.is_none());
    assert!(!flashing());
    drop(owner);
    let mut state = bridge.state();
    bridge.admit(&mut state, super::Job::Update);
    drop(state);
    update.install();
    assert!(update.operations.refusal().unwrap().contains("radio"));
    assert!(update.operations.reserve(Kind::Restart).is_err());
    let job = bridge.take_job().unwrap();
    assert!(update.operations.reserve(Kind::Previous).is_err());
    drop(job);
    update.operations.reserve(Kind::Restart).unwrap().restarting();
    assert!(update.operations.reserve(Kind::Radio).is_err());
}

#[test]
fn the_recovery_bridge_sees_when_a_host_upload_runs() {
    let mut watch = UploadWatch::default();
    assert!(watch.feed(b"\r\nGecko Bootloader v1.12.00\r\n1. upload gbl\r\n2. run\r\n3. ebl info\r\nBL > ").is_empty());
    assert!(watch.feed(b"\r\nbegin up").is_empty());
    assert_eq!(watch.feed(b"load\r\nC"), vec![UploadEvent::Began]);
    assert!(watch.feed(&[0x06, 0x15, 0x06, b'C', b'B', b'L']).is_empty());
    assert_eq!(watch.feed(b"\r\nSerial upload complete\r\nBL > "), vec![UploadEvent::Completed, UploadEvent::Ended]);
    assert_eq!(watch.feed(b"\r\nbegin upload\r\nC\x18\x18\r\nSerial upload abort"), vec![UploadEvent::Began]);
    assert_eq!(watch.feed(b"ed"), vec![UploadEvent::Aborted]);
    assert_eq!(watch.feed(b"\r\ntimeout\r\nBL > "), vec![UploadEvent::Ended]);
}

#[test]
fn a_run_key_reaches_the_bootloader_only_during_or_after_a_complete_upload() {
    let bridge = radio(Mode::ZigbeeCoordinator, &[]);
    let gate = super::Gate::default();
    assert!(gate.drops_run(true));
    assert!(!gate.drops_run(false));
    gate.uploaded.store(true, Ordering::SeqCst);
    gate.uploading.store(true, Ordering::SeqCst);
    assert!(!gate.drops_run(true));
    assert!(!gate.drops_run(false));
    let mut hold = None;
    assert!(guard_upload(&bridge, &[UploadEvent::Aborted], &mut hold, &gate));
    assert!(gate.drops_run(true));
    assert!(gate.drops_run(false));
    assert!(guard_upload(&bridge, &[UploadEvent::Ended], &mut hold, &gate));
    assert!(gate.drops_run(true));
    assert!(gate.drops_run(false));
    gate.uploading.store(true, Ordering::SeqCst);
    assert!(guard_upload(&bridge, &[UploadEvent::Completed, UploadEvent::Ended], &mut hold, &gate));
    assert!(!gate.drops_run(true));
    assert!(!gate.drops_run(false));
}

#[test]
fn a_hold_file_caught_while_it_is_written_is_read_again() {
    use std::cell::RefCell;
    let reads = RefCell::new(vec![Some("700\n".to_string()), Some(String::new())]);
    assert!(super::held_until(|| reads.borrow_mut().pop().flatten(), Some(500), Duration::ZERO));
    let reads = RefCell::new(vec![Some(String::new()), Some(String::new())]);
    assert!(!super::held_until(|| reads.borrow_mut().pop().flatten(), Some(500), Duration::ZERO));
    assert!(!super::held_until(|| None, Some(500), Duration::ZERO));
    assert!(!super::held_until(|| Some("400\n".into()), Some(500), Duration::ZERO));
    assert!(!super::held_until(|| Some("soon\n".into()), Some(500), Duration::ZERO));
    assert!(super::held_until(|| Some("400\n".into()), None, Duration::ZERO));
}

#[test]
fn a_probe_after_a_host_upload_knows_the_bootloader_may_still_be_in_xmodem() {
    let bridge = radio(Mode::ZigbeeCoordinator, &[]);
    assert_eq!(bridge.take_reprobe(), None);
    bridge.request_probe(true);
    bridge.request_probe(false);
    assert_eq!(bridge.take_reprobe(), Some(true));
    assert_eq!(bridge.take_reprobe(), None);
    bridge.request_probe(false);
    assert_eq!(bridge.take_reprobe(), Some(false));
}

#[test]
fn a_reprobe_after_an_interrupted_hand_upload_finds_the_bootloader() {
    let interrupted = || {
        let mut chip = Chip::in_bootloader(Flash::Partial);
        chip.send(b"1").unwrap();
        chip.send(&[0x01, 0x01, 0xFE, 0x00]).unwrap();
        chip.discard_input();
        chip
    };
    let mut chip = interrupted();
    assert_eq!(probe_after_hand_flash(&mut chip, Some(Firmware::ZigbeeNcp), false).unwrap(), Running::Silent);
    let mut chip = interrupted();
    let running = probe_after_hand_flash(&mut chip, Some(Firmware::ZigbeeNcp), true).unwrap();
    assert!(matches!(running, Running::Bootloader(_)), "{running:?}");
    assert!(!chip.partial_started);
}

#[test]
fn the_probe_reads_the_flow_control_the_ncp_reports() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    assert_eq!(probe(&mut chip, None).unwrap(), Running::Ezsp(ncp_info(Some(FlowControl::Hardware))));
    chip.faults.ncp_flow_control = Some(0x00);
    assert_eq!(probe(&mut chip, None).unwrap(), Running::Ezsp(ncp_info(Some(FlowControl::Software))));
    chip.faults.ncp_flow_control = None;
    assert_eq!(probe(&mut chip, None).unwrap(), Running::Ezsp(ncp_info(None)));
    chip.faults.ncp_flow_control = Some(0x01);
    chip.faults.silent_version_info = true;
    let unanswered = Info { stack_version: "9.1.1".into(), ..ncp_info(Some(FlowControl::Hardware)) };
    assert_eq!(probe(&mut chip, None).unwrap(), Running::Ezsp(unanswered));
}

#[test]
fn the_coordinator_bridge_uses_hardware_flow_control_when_the_ncp_reports_it_or_the_file_asks() {
    let hardware = Some(Running::Ezsp(ncp_info(Some(FlowControl::Hardware))));
    let software = Some(Running::Ezsp(ncp_info(Some(FlowControl::Software))));
    let unknown = Some(Running::Ezsp(ncp_info(None)));
    let coordinator = BridgeKind::Coordinator;
    assert_eq!(flow_choice(coordinator, None, hardware.as_ref()), FlowChoice::Automatic);
    assert_eq!(flow_choice(coordinator, Some("\n"), hardware.as_ref()), FlowChoice::Automatic);
    assert_eq!(flow_choice(coordinator, Some("none\n"), hardware.as_ref()), FlowChoice::None);
    assert_eq!(flow_choice(coordinator, None, software.as_ref()), FlowChoice::None);
    assert_eq!(flow_choice(coordinator, None, unknown.as_ref()), FlowChoice::None);
    assert_eq!(flow_choice(coordinator, None, None), FlowChoice::None);
    assert_eq!(flow_choice(coordinator, Some("hardware\n"), unknown.as_ref()), FlowChoice::Hardware);
    assert_eq!(flow_choice(coordinator, Some("hardware"), None), FlowChoice::Hardware);
    let bootloader = Some(Running::Bootloader("1.12.00".into()));
    for setting in [None, Some("hardware"), Some("none")] {
        assert_eq!(flow_choice(BridgeKind::Recovery, setting, hardware.as_ref()), FlowChoice::None);
        assert_eq!(flow_choice(BridgeKind::Recovery, setting, bootloader.as_ref()), FlowChoice::None);
    }
}

#[test]
fn echo_rounds_survive_a_lost_answer_with_a_new_ash_reset() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    assert_eq!(ezsp::echo(&mut chip, 5, ezsp::MAX_ECHO).unwrap(), Some(EchoReport { answered: 5, wrong: 0, lost: 0, resets: 1 }));
    let mut lossy = Chip::running(Firmware::ZigbeeNcp);
    lossy.faults.drop_echo = Some(2);
    assert_eq!(ezsp::echo(&mut lossy, 5, ezsp::MAX_ECHO).unwrap(), Some(EchoReport { answered: 4, wrong: 0, lost: 1, resets: 2 }));
    let mut mute = Chip::running(Firmware::ZigbeeNcp);
    mute.faults.drop_all_echoes = true;
    assert_eq!(ezsp::echo(&mut mute, 200, ezsp::MAX_ECHO).unwrap(), Some(EchoReport { answered: 0, wrong: 0, lost: 3, resets: 3 }));
    let mut silent = Chip::running(Firmware::ZigbeeNcp);
    silent.faults.silent_application = true;
    assert_eq!(ezsp::echo(&mut silent, 5, ezsp::MAX_ECHO).unwrap(), None);
}

#[test]
fn hardware_flow_control_is_released_when_cts_stays_low_or_the_bootloader_uploads() {
    let start = Instant::now();
    let mut guard = FlowGuard::new(true);
    assert_eq!(guard.release(false, false, start), None);
    assert_eq!(guard.release(true, false, start + CTS_LOST), None);
    assert_eq!(guard.release(false, false, start + CTS_LOST * 2), None);
    assert!(guard.release(false, false, start + CTS_LOST * 3).is_some());
    assert_eq!(guard.release(false, true, start + CTS_LOST * 4), None);

    let mut next_session = FlowGuard::new(true);
    assert_eq!(next_session.release(false, false, start), None);
    next_session.session_started();
    assert_eq!(next_session.release(false, false, start + CTS_LOST * 10), None);
    assert!(next_session.release(false, false, start + CTS_LOST * 11).is_some());

    let mut uploading = FlowGuard::new(true);
    assert!(uploading.release(true, true, start).is_some());
    assert_eq!(uploading.release(false, false, start + CTS_LOST * 2), None);

    let mut off = FlowGuard::new(false);
    assert_eq!(off.release(false, true, start), None);
    assert_eq!(off.release(false, false, start + CTS_LOST * 2), None);
}

#[test]
fn automatic_flow_control_needs_cts_asserted_when_the_port_opens() {
    assert_eq!(resolve_flow(FlowChoice::Automatic, || Ok(true)), (true, None));
    assert!(matches!(resolve_flow(FlowChoice::Automatic, || Ok(false)), (false, Some(_))));
    assert!(matches!(resolve_flow(FlowChoice::Automatic, || Err(std::io::Error::other("no modem lines"))), (false, Some(_))));
    assert_eq!(resolve_flow(FlowChoice::Hardware, || panic!("CTS is not read for a forced setting")), (true, None));
    assert_eq!(resolve_flow(FlowChoice::None, || panic!("CTS is not read without flow control")), (false, None));
}

fn router_radio() -> Radio {
    let radio = radio(Mode::ZigbeeRouter, &[Firmware::ZigbeeRouter, Firmware::ZigbeeNcp]);
    radio.state().running = Some(Running::Router("9.1.1.2 GA".into()));
    radio
}

fn until(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    condition()
}

fn serve_router(radio: &Radio, mut chip: Chip) -> std::thread::JoinHandle<Chip> {
    let radio = radio.clone();
    std::thread::spawn(move || {
        radio.set_router_up(true);
        super::router::serve(&radio, &mut chip).unwrap();
        radio.set_router_up(false);
        chip
    })
}

fn stop_router(radio: &Radio, handle: std::thread::JoinHandle<Chip>) -> Chip {
    radio.state().job = Some(super::Job::Update);
    let chip = handle.join().unwrap();
    radio.state().job = None;
    chip
}

fn router_chip() -> Chip {
    Chip::running(Firmware::ZigbeeRouter)
}

#[test]
fn the_router_service_runs_only_in_router_mode_on_a_running_router_and_never_beside_a_job() {
    let router = Some(Running::Router("9.1.1.2 GA".into()));
    let ncp = Some(Running::Ezsp(ncp_info(Some(FlowControl::Hardware))));
    let state = |running: &Option<Running>| State { running: running.clone(), ..Default::default() };
    let radio = radio(Mode::ZigbeeRouter, &[Firmware::ZigbeeRouter, Firmware::ZigbeeNcp]);
    assert_eq!(radio.service(&state(&router)), Some(Service::Router));
    for running in [&ncp, &Some(Running::Silent), &None, &Some(Running::Spinel(RCP_VERSION.into()))] {
        assert_ne!(radio.service(&state(running)), Some(Service::Router), "{running:?}");
    }
    assert_eq!(radio.service(&state(&Some(Running::Bootloader("1.12.00".into())))), Some(Service::Bridge(BridgeKind::Recovery)));
    for blocked in [
        State { busy: true, ..state(&router) },
        State { job: Some(super::Job::Switch(Mode::ZigbeeCoordinator)), ..state(&router) },
        State { job: Some(super::Job::Update), ..state(&router) },
        State { reprobe: true, ..state(&router) },
        State { marker: Some(Mode::ZigbeeRouter), marker_firmware: Some(Firmware::ZigbeeRouter), ..state(&router) },
    ] {
        assert_eq!(radio.service(&blocked), None);
    }
    for mode in [Mode::Off, Mode::ZigbeeCoordinator, Mode::Thread] {
        assert_ne!(self::radio(mode, &[Firmware::ZigbeeRouter]).service(&state(&router)), Some(Service::Router), "{mode:?}");
    }
}

#[test]
fn the_router_mode_is_offered_only_through_the_preview_file_until_it_is_proven_on_the_panel() {
    let images = [Firmware::ZigbeeRouter, Firmware::ZigbeeNcp];
    assert!(!gated_radio(Mode::Off, &images).offered().contains(&Mode::ZigbeeRouter));
    assert!(radio(Mode::Off, &images).offered().contains(&Mode::ZigbeeRouter));
    assert!(!radio(Mode::Off, &[Firmware::ZigbeeNcp]).offered().contains(&Mode::ZigbeeRouter));
    assert_eq!(stored_mode(Some("zigbee-router\n"), true, false), Mode::Off);
    assert_eq!(stored_mode(Some("zigbee-router\n"), false, true), Mode::ZigbeeRouter);
    let gated = gated_radio(Mode::Off, &images);
    gated.store_mode(Mode::ZigbeeRouter);
    assert_eq!(gated.mode(), Mode::Off);
    gated.select(Mode::ZigbeeRouter);
    assert_eq!(gated.state().pending, None);
}

#[test]
fn the_router_has_no_update_offer() {
    let mut radio = router_radio();
    radio.images = Arc::new(vec![Image { firmware: Firmware::ZigbeeRouter, version: "9.2.0.0".into(), path: PathBuf::from("router.gbl"), sha256: String::new() }]);
    radio.state().running = Some(Running::Router("9.1.1.2 GA".into()));
    let report = radio.update_report();
    assert_eq!(report.latest, report.current);
    radio.install_update();
    assert_eq!(radio.state().job, None);
}

#[test]
fn radio_status_follows_the_router_network() {
    let radio = router_radio();
    assert!(until(|| radio.status() == "Reading the Zigbee network state"));
    let handle = serve_router(&radio, router_chip());
    assert!(until(|| radio.status().starts_with("Not joined: open Permit join in ZHA, then press Join Zigbee network")), "{}", radio.status());
    assert_eq!(radio.zigbee_network(), "Not joined");
    stop_router(&radio, handle);
    assert_eq!(radio.state().router.text(), "");
    let mut joined = router_chip();
    joined.join_network();
    let handle = serve_router(&radio, joined);
    assert!(until(|| radio.status() == "Ready"), "{}", radio.status());
    assert_eq!(radio.zigbee_network(), "Joined: channel 25, PAN 0x1A2B, node 0x3C4D");
    stop_router(&radio, handle);
    let off = self::radio(Mode::Off, &[]);
    assert_eq!(off.zigbee_network(), "");
}

#[test]
fn join_runs_network_steering_and_reports_the_network() {
    let radio = router_radio();
    let mut chip = router_chip();
    chip.faults.steering_delay = Duration::from_millis(400);
    let handle = serve_router(&radio, chip);
    assert!(until(|| radio.state().router_up && radio.zigbee_network() == "Not joined"));
    radio.join_network();
    assert_eq!(radio.state().last_error, "");
    assert!(until(|| radio.zigbee_network() == "Joining…"));
    assert!(until(|| radio.zigbee_network() == "Joined: channel 25, PAN 0x1A2B, node 0x3C4D"), "{}", radio.zigbee_network());
    assert!(until(|| radio.status() == "Ready"));
    radio.join_network();
    assert!(radio.state().last_error.contains("already on a Zigbee network"), "{}", radio.state().last_error);
    assert_eq!(radio.state().router_request, None);
    let chip = stop_router(&radio, handle);
    assert!(chip.commands.contains(&"plugin network-steering start 0".to_string()));
    assert!(!chip.commands.iter().any(|command| command.contains("reset")), "{:?}", chip.commands);
}

#[test]
fn a_failed_join_is_reported_with_its_status() {
    let radio = router_radio();
    let mut chip = router_chip();
    chip.faults.steering_fails = true;
    let handle = serve_router(&radio, chip);
    assert!(until(|| radio.state().router_up && radio.zigbee_network() == "Not joined"));
    radio.join_network();
    assert!(until(|| radio.zigbee_network() == "Join failed: 0x61"), "{}", radio.zigbee_network());
    assert!(until(|| radio.status().starts_with("Not joined: open Permit join")));
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(radio.zigbee_network(), "Join failed: 0x61");
    radio.join_network();
    assert!(until(|| radio.zigbee_network() == "Join failed: 0x61" && radio.state().router_request.is_none()));
    stop_router(&radio, handle);
}

#[test]
fn a_join_without_a_steering_result_times_out() {
    let radio = router_radio();
    let mut chip = router_chip();
    chip.faults.steering_silent = true;
    let handle = serve_router(&radio, chip);
    assert!(until(|| radio.state().router_up && radio.zigbee_network() == "Not joined"));
    radio.join_network();
    assert!(until(|| radio.zigbee_network() == "Joining…"));
    radio.join_network();
    assert!(radio.state().last_error.contains("already running"), "{}", radio.state().last_error);
    assert!(until(|| radio.zigbee_network() == "Join failed: timeout"), "{}", radio.zigbee_network());
    stop_router(&radio, handle);
}

#[test]
fn join_and_leave_are_refused_outside_router_mode_without_the_service_and_during_a_flash() {
    let other = radio(Mode::ZigbeeCoordinator, &[Firmware::ZigbeeNcp]);
    other.join_network();
    assert!(other.state().last_error.contains("only in Zigbee router mode"), "{}", other.state().last_error);
    other.leave_network();
    assert_eq!(other.state().router_request, None);
    let radio = router_radio();
    radio.join_network();
    assert!(radio.state().last_error.contains("not running"), "{}", radio.state().last_error);
    radio.state().router_up = true;
    radio.state().busy = true;
    radio.leave_network();
    assert!(radio.state().last_error.contains("flash is running"), "{}", radio.state().last_error);
    radio.state().busy = false;
    radio.state().job = Some(super::Job::Update);
    radio.join_network();
    assert!(radio.state().last_error.contains("flash is running"), "{}", radio.state().last_error);
    assert_eq!(radio.state().router_request, None);
}

#[test]
fn leave_sends_network_leave_and_waits_for_no_network() {
    let radio = router_radio();
    let mut chip = router_chip();
    chip.join_network();
    let handle = serve_router(&radio, chip);
    assert!(until(|| radio.zigbee_network().starts_with("Joined")));
    radio.leave_network();
    assert!(until(|| radio.zigbee_network() == "Not joined"), "{}", radio.zigbee_network());
    assert_eq!(radio.state().last_error, "");
    let chip = stop_router(&radio, handle);
    assert!(chip.commands.contains(&"network leave".to_string()));
    assert!(!chip.network_joined());
}

#[test]
fn a_leave_that_does_not_complete_is_reported() {
    let radio = router_radio();
    let mut chip = router_chip();
    chip.join_network();
    chip.faults.leave_stuck = true;
    let handle = serve_router(&radio, chip);
    assert!(until(|| radio.zigbee_network().starts_with("Joined")));
    radio.leave_network();
    assert!(until(|| radio.state().last_error.contains("still on its network")), "{}", radio.state().last_error);
    assert_eq!(radio.state().leave_failure, "");
    assert!(!radio.state().last_error.contains("mode was not changed"), "{}", radio.state().last_error);
    assert!(until(|| radio.zigbee_network().starts_with("Joined")));
    stop_router(&radio, handle);

    let radio = router_radio();
    let mut chip = router_chip();
    chip.join_network();
    chip.faults.leave_refused = true;
    let handle = serve_router(&radio, chip);
    assert!(until(|| radio.zigbee_network().starts_with("Joined")));
    radio.leave_network();
    assert!(until(|| radio.state().last_error.contains("refused to leave (0x70)")), "{}", radio.state().last_error);
    stop_router(&radio, handle);
}

#[test]
fn off_leaves_the_network_first_and_is_refused_when_the_leave_fails() {
    let radio = router_radio();
    let mut chip = router_chip();
    chip.join_network();
    let handle = serve_router(&radio, chip);
    assert!(until(|| radio.zigbee_network().starts_with("Joined")));
    radio.select(Mode::Off);
    assert!(until(|| radio.mode() == Mode::Off || (radio.state().router_request.is_none() && !radio.state().router.joined() && radio.state().router.known())));
    assert_eq!(radio.state().last_error, "");
    assert_eq!(radio.state().leave_failure, "");
    let chip = stop_router(&radio, handle);
    assert!(!chip.network_joined());
    assert!(chip.commands.contains(&"network leave".to_string()));

    let radio = router_radio();
    let mut chip = router_chip();
    chip.join_network();
    chip.faults.leave_stuck = true;
    let handle = serve_router(&radio, chip);
    assert!(until(|| radio.zigbee_network().starts_with("Joined")));
    radio.select(Mode::Off);
    assert!(until(|| !radio.state().leave_failure.is_empty()), "{}", radio.state().last_error);
    assert_eq!(radio.mode(), Mode::ZigbeeRouter);
    assert!(radio.state().last_error.contains("did not leave its network"), "{}", radio.state().last_error);
    assert!(until(|| radio.status().contains("so the radio mode was not changed")), "{}", radio.status());
    let chip = stop_router(&radio, handle);
    assert!(chip.network_joined());

    let stopped = router_radio();
    stopped.select(Mode::Off);
    assert_eq!(stopped.mode(), Mode::ZigbeeRouter);
    assert!(stopped.state().last_error.contains("not running"), "{}", stopped.state().last_error);
    assert!(until(|| stopped.status().contains("not running")), "{}", stopped.status());
}

#[test]
fn off_without_a_running_router_firmware_needs_no_leave() {
    let radio = radio(Mode::ZigbeeRouter, &[Firmware::ZigbeeNcp]);
    radio.state().running = Some(Running::Silent);
    radio.select(Mode::Off);
    assert_eq!(radio.state().router_request, None);
    assert_eq!(radio.state().last_error, "");
}

#[test]
fn a_flash_from_a_router_leaves_its_network_first() {
    let radio = router_radio();
    let router = Running::Router("9.1.1.2 GA".into());
    let mut chip = router_chip();
    chip.join_network();
    assert_eq!(radio.leave_before_flash(&mut chip, &router), Ok(()));
    assert!(!chip.network_joined());
    assert!(!chip.commands.iter().any(|command| command.contains("reset")), "{:?}", chip.commands);
    let mut chip = router_chip();
    chip.join_network();
    assert_eq!(radio.leave_before_flash(&mut chip, &Running::Ezsp(ncp_info(None))), Ok(()));
    assert!(chip.network_joined());
    let mut unjoined = router_chip();
    assert_eq!(radio.leave_before_flash(&mut unjoined, &router), Ok(()));
    assert!(!unjoined.commands.contains(&"network leave".to_string()));
}

#[test]
fn a_flash_from_a_router_is_refused_when_the_leave_does_not_complete() {
    let radio = router_radio();
    let router = Running::Router("9.1.1.2 GA".into());
    for fault in 0..3 {
        let mut chip = router_chip();
        chip.join_network();
        match fault {
            0 => chip.faults.leave_stuck = true,
            1 => chip.faults.leave_refused = true,
            _ => chip.faults.info_silent = true,
        }
        let error = radio.leave_before_flash(&mut chip, &router).unwrap_err();
        assert!(error.contains("did not leave its network") && error.contains("firmware was not changed"), "{fault}: {error}");
        assert!(until(|| radio.status().contains("firmware was not changed")), "{}", radio.status());
        assert!(chip.network_joined() || fault == 2);
        radio.state().leave_failure.clear();
    }
}

#[test]
fn a_router_image_without_rfmcuen_falls_back_to_the_ncp() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    chip.faults.router_without_rfmcuen = true;
    let (outcome, markers, guards) = run_recording(&mut chip, Firmware::ZigbeeRouter, Some(Firmware::ZigbeeNcp));
    match &outcome {
        Outcome::FellBack { running, error } => {
            assert_eq!(running.firmware(), Some(Firmware::ZigbeeNcp));
            assert!(error.contains("Zigbee router started into the bootloader") && error.contains(GUARD_LINE), "{error}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(chip.application(), Some(Firmware::ZigbeeNcp));
    assert_eq!(chip.uploads, 2);
    assert_eq!(markers, vec![Firmware::ZigbeeNcp]);
    assert_eq!(guards, vec![GUARD_LINE.to_string()]);
}

#[test]
fn a_router_that_starts_prints_its_guard_line_once() {
    let mut chip = Chip::running(Firmware::ZigbeeNcp);
    let (outcome, _, guards) = run_recording(&mut chip, Firmware::ZigbeeRouter, Some(Firmware::ZigbeeNcp));
    assert!(matches!(outcome, Outcome::Installed(ref running) if running.firmware() == Some(Firmware::ZigbeeRouter)), "{outcome:?}");
    assert_eq!(guards, vec![ROUTER_GUARD_LINE.to_string()]);
}
