use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use super::*;

const CANARIES: [&str; 6] = ["192.0.2.77", "02:00:5e:10:20:30", "wallviewcanarysecret", "CanarySsidSecret", "canarypskvalue", "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.c2lnbmF0dXJlc2lnbmF0dXJl"];

struct Fixture {
    root: PathBuf,
    diagnostics: Diagnostics,
}

fn write(root: &Path, file: &str, content: &[u8]) {
    let target = root.join(file);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(target, content).unwrap();
}

fn gzip(content: &str) -> Vec<u8> {
    let mut child = Command::new("gzip").arg("-c").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(content.as_bytes()).unwrap();
    child.wait_with_output().unwrap().stdout
}

fn misc_image() -> Vec<u8> {
    let mut image = vec![0u8; 2047 * 512];
    for (sector, text) in [(2044usize, "WALLVIEW-PROVEN=primary"), (2045, "WALLVIEW-HEALTH=3"), (2046, "WALLVIEW-TRIES=0")] {
        image[sector * 512..sector * 512 + text.len()].copy_from_slice(text.as_bytes());
    }
    image
}

impl Fixture {
    fn new(label: &str, collect_limit: Duration) -> Self {
        Fixture::with_reader(label, collect_limit, data_group)
    }

    fn with_reader(label: &str, collect_limit: Duration, reader: fn(&Path, &SectionSender)) -> Self {
        let root = crate::incidents::temporary_directory(label);
        let canary_line = "Dec  2 03:00:01 wallview-panel daemon.notice udhcpc: lease of 192.0.2.77 from 02:00:5e:10:20:30 token=wallviewcanarysecret";
        let files: Vec<(&str, Vec<u8>)> = vec![
            ("proc/uptime", b"5000.25 100.00\n".to_vec()),
            ("proc/meminfo", b"MemTotal:         999424 kB\nMemFree:  1 kB\nMemAvailable:     524288 kB\n".to_vec()),
            ("proc/vmstat", b"nr_free_pages 1\noom_kill 2\noom_kill_x 9\n".to_vec()),
            ("proc/sys/kernel/tainted", b"512\n".to_vec()),
            ("proc/sys/kernel/osrelease", b"6.18.0\n".to_vec()),
            ("proc/loadavg", b"0.10 0.20 0.30 1/100 1234\n".to_vec()),
            ("proc/cmdline", b"root=/dev/mmcblk0p5 wallview.slot=primary wallview.pairing=canarypskvalue\n".to_vec()),
            ("usr/lib/os-release", b"NAME=WallView\nVERSION_ID=2026.12.1\n".to_vec()),
            ("run/wallview/last-boot", b"boot=1a2b3c4d\nseq=9\nprev=0f0e0d0c\nreason=watchdog reset\nby=-\nending=sudden reset\ndetail=last sign of life at 192.0.2.77\nalive_utc=2026-12-02T00:34:56Z\nalive_up=99\nsecret=wallviewcanarysecret\n".to_vec()),
            ("run/wallview/log-state/seq", b"9\n".to_vec()),
            ("run/wallview/events/1a2b3c4d-100-1", b"kind=network_recovery\nseverity=warning\nboot=1a2b3c4d\nseq=9\nup=1.00\nutc=-\ndetail=lost 192.0.2.77\n".to_vec()),
            ("run/wallview/events/.dropped", b"3\n".to_vec()),
            ("run/wallview/health/bad_since", b"4000\n".to_vec()),
            ("run/wallview/health/tick", b"4990\n".to_vec()),
            ("run/wallview/health/ssids-own", b"CanarySsidSecret\n".to_vec()),
            ("run/wallview/health/config", b"ssid=CanarySsidSecret psk=canarypskvalue\n".to_vec()),
            ("run/wallview/no-reboot", b"".to_vec()),
            ("run/wallview/storage-ready", b"".to_vec()),
            ("run/wallview/log/messages.0", b"Dec  2 02:59:59 wallview-panel user.info old: from the rotated file\n".to_vec()),
            ("run/wallview/log/messages", format!("{canary_line}\nDec  2 03:00:02 wallview-panel user.info wallview-log: probe\nDec  2 03:00:03 wallview-panel kern.warn kernel: [ 12.345678] last line\n").into_bytes()),
            ("data/wallview/log/boots", b"boot=0f0e0d0c seq=8 prev=- reason=first_start detail=-\nboot=1a2b3c4d seq=9 prev=0f0e0d0c reason=watchdog_reset detail=at 192.0.2.77\n".to_vec()),
            ("data/wallview/log/delivered", b"kind=power_loss severity=critical boot=0f0e0d0c seq=8 up=50.00 utc=- detail=power cut  delivered_boot=1a2b3c4d delivered_up=300 delivered_utc=- id=0f0e0d0c-5000-7\n".to_vec()),
            ("data/wallview/log/fault-restarts", b"4\n".to_vec()),
            ("data/wallview/log/incidents/1a2b3c4d-100-1", b"kind=x\n".to_vec()),
            ("data/wallview/health.log", b"4000 network restart (Wi-Fi bad for 300 s: no answer from 192.0.2.77)\n".to_vec()),
            ("data/wallview/network.log", b"associated with 02:00:5e:10:20:30\n".to_vec()),
            ("data/wallview/wpa_supplicant.conf", b"network={\n ssid=\"CanarySsidSecret\"\n psk=\"canarypskvalue\"\n}\n".to_vec()),
            ("data/wallview/api.key", b"wallviewcanarysecret\n".to_vec()),
            ("data/wallview/pstore/1/saved-by-boot-id", b"0f0e0d0c-1111-2222-3333-444455556666\n".to_vec()),
            (
                "data/wallview/pstore/1/dmesg-ramoops-0.gz",
                gzip("Panic#1 Part1\n<6>[  100.000000] booting\n<0>[  101.000000] Kernel panic - not syncing: Oops: Fatal exception at ffff800080123456\n<4>[  101.000001] Call trace:\n<4>[  101.000002]  dump_backtrace+0x0/0x1e0\n<4>[  101.000003]  panic+0x168/0x37c\n<4>[  101.000004] ---[ end trace ]---\n"),
            ),
            ("sys/class/block/mmcblk0p9/uevent", b"MAJOR=179\nMINOR=9\nDEVNAME=mmcblk0p9\nDEVTYPE=partition\nPARTNAME=misc\n".to_vec()),
            ("dev/mmcblk0p9", misc_image()),
            ("sys/fs/ext4/mmcblk0p8/errors_count", b"1\n".to_vec()),
            ("sys/fs/ext4/mmcblk0p8/first_error_time", b"1796171000\n".to_vec()),
            ("sys/fs/ext4/mmcblk0p8/last_error_time", b"1796171600\n".to_vec()),
            ("sys/block/mmcblk0/device/life_time", b"0x01 0x02\n".to_vec()),
            ("sys/block/mmcblk0/device/pre_eol_info", b"0x01\n".to_vec()),
            ("sys/class/thermal/thermal_zone0/temp", b"61500\n".to_vec()),
            ("sys/class/thermal/cooling_device0/type", b"thermal-cpufreq-0\n".to_vec()),
            ("sys/class/thermal/cooling_device0/cur_state", b"1\n".to_vec()),
            ("sys/class/net/wlan0/carrier_changes", b"5\n".to_vec()),
            ("sys/class/net/wlan0/operstate", b"up\n".to_vec()),
        ];
        for (file, content) in files {
            write(&root, file, &content);
        }
        fs::create_dir_all(root.join("etc")).unwrap();
        std::os::unix::fs::symlink("../usr/lib/os-release", root.join("etc/os-release")).unwrap();
        let incidents = crate::incidents::Incidents::for_tests(&root);
        let logs = LiveLogs::new();
        let diagnostics = Diagnostics::with_root(root.clone(), incidents, logs, false, Duration::from_secs(30), collect_limit, reader);
        Fixture { root, diagnostics }
    }

    fn report(&self) -> Value {
        let bytes = self.diagnostics.answer().unwrap();
        assert!(bytes.len() <= LIMIT, "{}", bytes.len());
        serde_json::from_slice(&bytes).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn every_section_is_present_and_redacted() {
    let fixture = Fixture::new("diag-sections", Duration::from_secs(5));
    fixture.diagnostics.sample();
    let report = fixture.report();
    let text = report.to_string();
    for canary in CANARIES {
        assert!(!text.contains(canary), "{canary} in {text}");
    }
    assert_eq!(report["format"], 1);
    assert_eq!(report["versions"]["os"], "2026.12.1");
    assert_eq!(report["versions"]["slot"], "primary");
    assert_eq!(report["versions"]["kernel"], "6.18.0");
    assert_eq!(report["system"]["oom_kill"], 2);
    assert_eq!(report["system"]["kernel_taint"], 512);
    assert_eq!(report["system"]["memory"]["available_mib"], 512);
    assert_eq!(report["system"]["temperature"]["current_c"], 61.5);
    assert_eq!(report["restart"]["last_boot"]["reason"], "watchdog reset");
    assert!(report["restart"]["last_boot"].get("secret").is_none());
    assert_eq!(report["restart"]["counters"]["fault_restarts"], 4);
    assert_eq!(report["boots"].as_array().unwrap().len(), 2);
    assert!(report["boots"][1].as_str().unwrap().contains("watchdog_reset"));
    assert!(report["incidents"]["waiting"][0].as_str().unwrap().ends_with("id=1a2b3c4d-100-1"));
    assert!(report["incidents"]["delivered"][0].as_str().unwrap().contains("id=0f0e0d0c-5000-7"));
    assert_eq!(report["incidents"]["dropped"]["spool"], 3);
    assert_eq!(report["incidents"]["data_copies"]["files"], 1);
    let crash = &report["crash_records"][0];
    assert_eq!(crash["record"], "1/dmesg-ramoops-0.gz");
    assert_eq!(crash["saved_by_boot"], "0f0e0d0c");
    assert_eq!(crash["header"], "Panic#1 Part1");
    assert_eq!(crash["panic"], "Kernel panic - not syncing: Oops: Fatal exception at");
    assert_eq!(crash["backtrace"], json!(["dump_backtrace+0x0/0x1e0", "panic+0x168/0x37c"]));
    assert_eq!(report["supervisor"]["state"]["bad_since"], "4000");
    assert!(report["supervisor"]["state"].get("config").is_none());
    assert_eq!(report["supervisor"]["flags"]["no_reboot"], true);
    assert_eq!(report["supervisor"]["log"].as_array().unwrap().len(), 1);
    assert_eq!(report["network"]["log"].as_array().unwrap().len(), 1);
    assert_eq!(report["network"]["wifi"]["carrier_changes"], 5);
    assert_eq!(report["storage"]["ext4"][0]["errors_count"], 1);
    assert_eq!(report["storage"]["emmc"][0]["life_time"], "0x01 0x02");
    assert_eq!(report["storage"]["flags"]["storage_ready"], true);
    assert!(report["storage"]["data"]["size_kib"].as_u64().is_some());
    assert_eq!(report["misc"], json!({ "tries": "0", "health": "3", "proven": "primary" }));
    assert_eq!(report["time"]["source"].as_str().map(|source| ["ntp", "ha", "none"].contains(&source)), Some(true));
    let log: Vec<&str> = report["log"].as_array().unwrap().iter().map(|line| line.as_str().unwrap()).collect();
    assert_eq!(log.len(), 3);
    assert!(log[0].starts_with("Dec  2 02:59:59 user.info old:"));
    assert!(!log.iter().any(|line| line.contains("probe")));
    assert!(log[2].ends_with("kernel: [ 12.345678] last line"));
    assert_eq!(report["unavailable"], json!({}));
    assert_eq!(report["truncated"], json!([]));
}

#[test]
fn a_large_log_is_cut_to_the_limit_and_the_rest_is_kept() {
    let fixture = Fixture::new("diag-trim", Duration::from_secs(5));
    let line = format!("Dec  2 03:00:01 wallview-panel user.info tag: {}", "x".repeat(300));
    let text: String = (0..2000).map(|_| format!("{line}\n")).collect();
    write(&fixture.root, "run/wallview/log/messages", text.as_bytes());
    let health: String = (0..60).map(|number| format!("{number} {}\n", "y".repeat(800))).collect();
    write(&fixture.root, "data/wallview/health.log", health.as_bytes());
    let report = fixture.report();
    assert!(report["truncated"].as_array().unwrap().contains(&json!("log")));
    assert!(!report["log"].as_array().unwrap().is_empty());
    assert_eq!(report["boots"].as_array().unwrap().len(), 2);
    assert!(report["crash_records"][0]["panic"].is_string());
    assert!(report["supervisor"]["log"].is_array());
}

#[test]
fn trimming_drops_the_oldest_entries_of_the_least_important_sections_first() {
    let mut report = json!({
        "versions": { "agent": "x" },
        "boots": ["boot 1", "boot 2"],
        "network": { "log": ["n1", "n2", "n3"] },
        "log": (0..100).map(|number| format!("line {number:03} {}", "z".repeat(50))).collect::<Vec<_>>(),
    });
    let target = size(&report) - 3000;
    let truncated = trim(&mut report, target);
    assert_eq!(truncated, vec!["log".to_string()]);
    assert!(size(&report) <= target);
    assert!(report["log"][0].as_str().unwrap().starts_with("line 0"));
    assert_eq!(report["log"].as_array().unwrap().last().unwrap().as_str().unwrap().get(..8), Some("line 099"));
    let truncated = trim(&mut report, 60);
    assert!(truncated.contains(&"network.log".to_string()));
    assert!(size(&report) <= 60);
    assert_eq!(report["versions"]["agent"], "x");
}

#[test]
fn a_call_within_thirty_seconds_gets_the_same_answer() {
    let fixture = Fixture::new("diag-cache", Duration::from_secs(5));
    let first = fixture.diagnostics.answer().unwrap();
    write(&fixture.root, "proc/sys/kernel/tainted", b"1\n");
    let second = fixture.diagnostics.answer().unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    fixture.diagnostics.lock().cached = None;
    let third = fixture.diagnostics.answer().unwrap();
    assert!(!Arc::ptr_eq(&first, &third));
    let report: Value = serde_json::from_slice(&third).unwrap();
    assert_eq!(report["system"]["kernel_taint"], 1);
}

#[test]
fn concurrent_calls_share_one_build_and_the_pending_calls_are_bounded() {
    let fixture = Fixture::new("diag-pending", Duration::from_secs(5));
    let reservations: Vec<Pending> = (0..MAX_PENDING).map(|_| fixture.diagnostics.reserve().unwrap()).collect();
    assert!(fixture.diagnostics.reserve().is_none());
    drop(reservations);
    assert!(fixture.diagnostics.reserve().is_some());
    let threads: Vec<_> = (0..3)
        .map(|_| {
            let diagnostics = fixture.diagnostics.clone();
            thread::spawn(move || diagnostics.answer().unwrap())
        })
        .collect();
    let answers: Vec<Arc<Vec<u8>>> = threads.into_iter().map(|thread| thread.join().unwrap()).collect();
    assert!(answers.windows(2).all(|pair| Arc::ptr_eq(&pair[0], &pair[1])));
}

static RELEASE: AtomicBool = AtomicBool::new(false);

fn hanging_data_group(root: &Path, sender: &SectionSender) {
    while !RELEASE.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(10));
    }
    data_group(root, sender);
}

#[test]
fn a_hung_data_source_makes_its_sections_unavailable_without_blocking() {
    let fixture = Fixture::with_reader("diag-hung", Duration::from_millis(500), hanging_data_group);
    let started = Instant::now();
    let report = fixture.report();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(report["boots"], json!({ "unavailable": "no answer in time" }));
    assert_eq!(report["unavailable"]["crash_records"], "no answer in time");
    assert_eq!(report["misc"]["tries"], "0");
    fixture.diagnostics.lock().cached = None;
    let report = fixture.report();
    assert_eq!(report["unavailable"]["boots"], "an earlier read has not returned");
    RELEASE.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.diagnostics.shared.data_busy.load(Ordering::SeqCst) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    fixture.diagnostics.lock().cached = None;
    assert_eq!(fixture.report()["unavailable"], json!({}));
}

#[test]
fn fifos_and_symbolic_links_on_data_are_not_followed() {
    let fixture = Fixture::new("diag-links", Duration::from_secs(5));
    let fifo = fixture.root.join("data/wallview/log/boots");
    fs::remove_file(&fifo).unwrap();
    let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let history = fixture.root.join("data/wallview/log/delivered");
    fs::remove_file(&history).unwrap();
    std::os::unix::fs::symlink(fixture.root.join("data/wallview/wpa_supplicant.conf"), &history).unwrap();
    let started = Instant::now();
    let report = fixture.report();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(report["boots"], Value::Null);
    assert_eq!(report["incidents"]["delivered"], Value::Null);
    assert_eq!(report["unavailable"], json!({}));
    assert!(!report.to_string().contains("psk"));
}

#[test]
fn crash_records_are_oldest_first_so_trimming_keeps_the_newest() {
    let fixture = Fixture::new("diag-crash-order", Duration::from_secs(5));
    for number in 2..=7 {
        let content = fs::read(fixture.root.join("data/wallview/pstore/1/dmesg-ramoops-0.gz")).unwrap();
        write(&fixture.root, &format!("data/wallview/pstore/{number}/dmesg-ramoops-0.gz"), &content);
    }
    let report = fixture.report();
    let records: Vec<&str> = report["crash_records"].as_array().unwrap().iter().map(|record| record["record"].as_str().unwrap()).collect();
    assert_eq!(records, vec!["3/dmesg-ramoops-0.gz", "4/dmesg-ramoops-0.gz", "5/dmesg-ramoops-0.gz", "6/dmesg-ramoops-0.gz", "7/dmesg-ramoops-0.gz"]);
}

const KEYS: [&str; 89] = [
    "agent", "agent_queue", "available_kib", "available_mib", "backtrace", "bad_since", "boot", "boot_seq", "boots", "by", "carrier_changes", "carrier_down_count",
    "carrier_up_count", "counters", "cpu_frequency_limit_mhz", "cpu_frequency_maximum_mhz", "cpu_frequency_mhz", "crash_records", "current_c", "data", "data_copies",
    "data_log", "delivered", "detail", "device", "dropped", "emmc", "ending", "errors_count", "ext4", "fault_restarts", "files", "first_error_time", "flags", "format",
    "free_kib", "generated", "header", "health", "health_off", "health_off_persistent", "incidents", "kernel", "kernel_taint", "last_boot", "last_error_time",
    "last_incident", "last_incident_detail", "life_time", "live_log", "load", "log", "log_off", "maximum_at_uptime", "maximum_c", "memory", "misc", "name", "network",
    "no_reboot", "operstate", "os", "panic", "power_cuts", "pre_eol_info", "present", "prev", "proven", "queued_in_agent", "read_only", "reason", "record", "restart",
    "saved_by_boot", "sensors", "seq", "size_kib", "slot", "spool", "state", "storage", "storage_failed", "storage_ready", "storage_reset", "supervisor", "system",
    "temperature", "throttled_s", "tick",
];
const MORE_KEYS: [&str; 18] = [
    "oom_kill", "sampled_since_uptime", "signal_dbm", "steps", "source", "time", "total_mib", "tries", "truncated", "unavailable", "uptime", "utc", "versions", "waiting",
    "wifi", "alive_utc", "alive_up", "bytes",
];

fn keys(value: &Value, found: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| keys(item, found)),
        Value::Object(map) => {
            for (key, item) in map {
                found.insert(key.clone());
                keys(item, found);
            }
        }
        _ => {}
    }
}

#[test]
fn every_key_is_fixed_so_no_file_content_becomes_a_key() {
    let fixture = Fixture::new("diag-keys", Duration::from_secs(5));
    let mut found = std::collections::BTreeSet::new();
    keys(&fixture.report(), &mut found);
    let unknown: Vec<&String> = found.iter().filter(|key| !KEYS.contains(&key.as_str()) && !MORE_KEYS.contains(&key.as_str())).collect();
    assert!(unknown.is_empty(), "{unknown:?}");
}

#[test]
fn the_thermal_sampler_keeps_the_maximum_and_the_throttled_time() {
    let mut thermal = Thermal::default();
    thermal.sample(10.0, Some(50.0), false);
    thermal.sample(20.0, Some(80.0), true);
    thermal.sample(30.0, Some(70.0), true);
    thermal.sample(40.0, None, false);
    assert_eq!((thermal.maximum, thermal.maximum_at, thermal.current), (Some(80.0), Some(20.0), None));
    assert_eq!(thermal.throttled, 20.0);
    assert_eq!(thermal.since, Some(10.0));
}

#[test]
fn source_parsers() {
    assert_eq!(sources::slot("console=ttyS2 wallview.slot=golden quiet"), Some("golden".into()));
    assert_eq!(sources::os_version("VERSION_ID=\"1.2;rm\"\n"), Some("1.2rm".into()));
    assert_eq!(sources::vmstat_value("oom_kill_x 9\noom_kill 3\n", "oom_kill"), Some(3));
    assert_eq!(sources::sector_value(b"WALLVIEW-TRIES=12\n\0\0", "WALLVIEW-TRIES="), Some("12".into()));
    assert_eq!(sources::sector_value(b"\0\0\0", "WALLVIEW-TRIES="), None);
    assert_eq!(sources::without_addresses("pc : panic+0x1/0x2 [<ffff800080123456>]  lr 0xffff8000801234"), "pc : panic+0x1/0x2 [<>] lr");
}
