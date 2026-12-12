use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::bootloader::{upload, Upload, UploadEvent, UploadWatch, BLOCK};
use super::flasher::{install, probe, Outcome, Payload, Running};
use super::gbl::tests::image;
use super::images::{Firmware, Image};
use super::simulator::{Chip, Flash, RCP_VERSION};
use super::link::Link;
use super::{flashing, guard_upload, probe_after_hand_flash, BridgeKind, Mode, Radio, RebootHold, State, FLASHING};
use crate::update::Update;

fn payload(firmware: Firmware) -> Payload {
    let metadata = match firmware {
        Firmware::ZigbeeNcp => r#"{"fw_type":"zigbee_ncp","ezsp_version":"9.1.1.2","baudrate":115200}"#,
        Firmware::OpenThreadRcp => r#"{"fw_type":"openthread_rcp","ot_rcp_version":"SL-OPENTHREAD/3.1.1.0","baudrate":115200}"#,
        Firmware::ZigbeeRouter => r#"{"fw_type":"zigbee_router","sdk_version":"2026.6.1","baudrate":115200}"#,
    };
    Payload { firmware, name: firmware.id().into(), data: image(metadata, 1000) }
}

fn run(chip: &mut Chip, target: Firmware, fallback: Option<Firmware>) -> Outcome {
    let running = probe(chip, None).unwrap();
    let fallback = fallback.map(payload);
    install(chip, &payload(target), fallback.as_ref(), &running, &mut |_| {}).unwrap()
}

#[test]
fn probe_tells_every_application_apart() {
    assert!(matches!(probe(&mut Chip::running(Firmware::ZigbeeNcp), None).unwrap(), Running::Ezsp(info) if info.protocol == 19 && info.stack_version == "9.1.1.2"));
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
    let ncp = Running::Ezsp(super::ezsp::Info { protocol: 19, stack_version: "9.1.1.2".into() });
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
    }
}

#[test]
fn the_bridge_opens_for_a_hand_flash_only_when_the_agent_cannot_recover_the_radio() {
    let bootloader = Some(Running::Bootloader("1.12.00".into()));
    let ncp = Some(Running::Ezsp(super::ezsp::Info { protocol: 19, stack_version: "9.1.1.2".into() }));
    let state = |running: &Option<Running>, marker: Option<Mode>| State { running: running.clone(), marker, ..Default::default() };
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
fn a_flash_and_an_os_update_never_run_together() {
    let update = Update::load();
    update.set_changing(true);
    let refusal = RebootHold::take(&update).err().unwrap_or_default();
    assert!(refusal.contains("WallView OS update"), "{refusal}");
    assert!(!flashing());
    let mut bridge = radio(Mode::ZigbeeCoordinator, &[]);
    bridge.update = update.clone();
    let mut hold = None;
    assert!(!guard_upload(&bridge, &[UploadEvent::Began], &mut hold, &super::Gate::default()));
    assert!(hold.is_none());
    assert!(!flashing());
    update.set_changing(false);
    FLASHING.store(true, Ordering::SeqCst);
    update.install();
    let outcome = update.result();
    FLASHING.store(false, Ordering::SeqCst);
    assert!(outcome.as_ref().is_some_and(|outcome| outcome.reason.contains("radio is being flashed")), "{:?}", outcome.map(|outcome| outcome.reason));
    assert!(!update.changing_os());
    assert!(super::begin_restart());
    let refusal = RebootHold::take(&update).err().unwrap_or_default();
    assert!(refusal.contains("restarting"), "{refusal}");
    assert!(!flashing());
    super::restart_issued(false);
    assert!(super::begin_restart());
    super::restart_issued(true);
    let refusal = RebootHold::take(&update).err().unwrap_or_default();
    assert!(refusal.contains("restarting"), "{refusal}");
    super::RESTARTING.store(false, Ordering::SeqCst);
    FLASHING.store(true, Ordering::SeqCst);
    assert!(!super::begin_restart());
    FLASHING.store(false, Ordering::SeqCst);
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
