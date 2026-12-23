use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use dbus::arg::{ArgType, PropMap, RefArg, Variant};
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::blocking::Connection;
use dbus::message::MatchRule;
use sha2::{Digest, Sha256};

use super::channel::{self, Offer};
use super::outcome::Phase;

const MIB: u64 = 1 << 20;
pub const MAX_BUNDLE: u64 = 768 * MIB;
const MEMORY_RESERVE: u64 = 256 * MIB;
const MEMORY_INFO: &str = "/proc/meminfo";
const BUNDLE_DIRECTORY: &str = "/run/wallview/bundle";
const BUNDLE_NAME: &str = "update.raucb";
const REFUSAL_FILE: &str = "/run/wallview/update-refusal";
const URL_LIMIT: usize = 1024;
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(1860);
const POLL: Duration = Duration::from_millis(500);
const RAUC: &str = "de.pengutronix.rauc";
const INSTALLER: &str = "de.pengutronix.rauc.Installer";
const CALL_LIMIT: Duration = Duration::from_secs(120);
const QUERY_LIMIT: Duration = Duration::from_secs(10);
pub(super) const INSTALL_LIMIT: Duration = Duration::from_secs(14 * 60);
const BUS: &str = "org.freedesktop.DBus";
const NO_REPLY: &str = "org.freedesktop.DBus.Error.NoReply";
const DOWNLOAD_SHARE: f32 = 45.0;
const WRITE_SHARE: f32 = 45.0;

pub struct Failure {
    pub result: Phase,
    pub reason: String,
    pub written: bool,
    pub uncertain: bool,
}

impl Failure {
    fn failed(reason: impl Into<String>) -> Failure {
        Failure { result: Phase::Failed, reason: reason.into(), written: false, uncertain: false }
    }
}

pub fn bundle_url(source: &str, bundle: &str) -> Result<String, String> {
    let bundle = bundle.trim();
    if bundle.is_empty() || bundle.len() > URL_LIMIT {
        return Err(format!("the channel file's bundle is empty or longer than {URL_LIMIT} characters"));
    }
    if !bundle.bytes().all(|byte| byte.is_ascii_graphic()) || bundle.contains(['?', '#', '@', '%', '\\']) {
        return Err("the bundle URL may not contain spaces, ?, #, @, % or \\".into());
    }
    let authority = source.find("://").ok_or("the update source URL has no scheme")? + 3;
    let origin_end = source[authority..].find('/').map_or(source.len(), |slash| authority + slash);
    let (origin, base) = source.split_at(origin_end);
    let foreign = || "the bundle URL must use the scheme and host of the update source".to_string();
    let path = if bundle.starts_with("http://") || bundle.starts_with("https://") {
        let same_origin = bundle.get(..origin.len()).is_some_and(|start| start.eq_ignore_ascii_case(origin));
        let rest = if same_origin { &bundle[origin.len()..] } else { "" };
        if !rest.starts_with('/') {
            return Err(foreign());
        }
        rest.to_string()
    } else if bundle.starts_with("//") || bundle.contains("://") {
        return Err(foreign());
    } else if bundle.starts_with('/') {
        bundle.to_string()
    } else {
        format!("{base}/{bundle}")
    };
    if path.split('/').skip(1).any(|segment| segment.is_empty() || segment == "." || segment == "..") {
        return Err("the bundle URL may not contain empty, . or .. path segments".into());
    }
    let url = format!("{origin}{path}");
    if url.len() > URL_LIMIT {
        return Err(format!("the bundle URL is longer than {URL_LIMIT} characters"));
    }
    Ok(url)
}

fn available_memory(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|line| line.strip_prefix("MemAvailable:"))?;
    let kibibytes: u64 = line.split_whitespace().next()?.parse().ok()?;
    Some(kibibytes * 1024)
}

fn fits(size: u64, available: Option<u64>) -> Result<(), String> {
    if size > MAX_BUNDLE {
        return Err(format!("the bundle has {} MiB, more than the limit of {} MiB", size.div_ceil(MIB), MAX_BUNDLE / MIB));
    }
    let available = available.ok_or("cannot read the available memory")?;
    if available < size + MEMORY_RESERVE {
        return Err(format!(
            "the bundle needs {} MiB of memory and {} MiB to spare, only {} MiB are available",
            size.div_ceil(MIB),
            MEMORY_RESERVE / MIB,
            available / MIB
        ));
    }
    Ok(())
}

pub fn check_space(size: u64) -> Result<(), String> {
    fits(size, fs::read_to_string(MEMORY_INFO).ok().as_deref().and_then(available_memory))
}

struct Space {
    file: PathBuf,
}

fn path_string(path: &str) -> CString {
    CString::new(path).unwrap_or_default()
}

pub fn unmount() {
    let target = path_string(BUNDLE_DIRECTORY);
    unsafe {
        libc::umount2(target.as_ptr(), libc::MNT_DETACH);
    }
}

impl Space {
    fn mount(size: u64) -> Result<Space, String> {
        unmount();
        fs::create_dir_all(BUNDLE_DIRECTORY).map_err(|error| format!("cannot create {BUNDLE_DIRECTORY}: {error}"))?;
        let source = path_string("tmpfs");
        let target = path_string(BUNDLE_DIRECTORY);
        let options = path_string(&format!("size={},mode=0700", size + MIB));
        let flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
        let mounted = unsafe { libc::mount(source.as_ptr(), target.as_ptr(), source.as_ptr(), flags, options.as_ptr().cast()) };
        if mounted != 0 {
            return Err(format!("cannot mount memory for the bundle: {}", io::Error::last_os_error()));
        }
        Ok(Space { file: Path::new(BUNDLE_DIRECTORY).join(BUNDLE_NAME) })
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        unmount();
    }
}

fn curl_reason(code: Option<i32>) -> String {
    match code {
        Some(6) => "cannot resolve the host of the bundle URL".into(),
        Some(7) => "cannot connect to the bundle server".into(),
        Some(22) => "the bundle server answered with an HTTP error".into(),
        Some(23) => "cannot store the bundle in memory".into(),
        Some(28) => "the bundle download was too slow or timed out".into(),
        Some(35) | Some(60) => "the TLS connection to the bundle server failed".into(),
        Some(47) => "the bundle URL redirected too often".into(),
        Some(63) => "the bundle is larger than the channel file says".into(),
        Some(code) => format!("the bundle download failed (curl exit status {code})"),
        None => "the bundle download was stopped".into(),
    }
}

fn download(url: &str, offer: &Offer, file: &Path, progress: &dyn Fn(Phase, f32)) -> Result<(), String> {
    let protocol = format!("={}", channel::scheme(url));
    let size = offer.size.to_string();
    let arguments = [
        "-q",
        "--silent",
        "--globoff",
        "--fail",
        "--location",
        "--max-redirs",
        "5",
        "--proto",
        &protocol,
        "--proto-redir",
        &protocol,
        "--max-filesize",
        &size,
        "--connect-timeout",
        "15",
        "--speed-limit",
        "1024",
        "--speed-time",
        "120",
        "--max-time",
        "1800",
        "--output",
    ];
    let mut command = Command::new("curl");
    command
        .args(arguments)
        .arg(file)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start curl: {error}"))?;
    let deadline = Instant::now() + DOWNLOAD_LIMIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(curl_reason(status.code())),
            Ok(None) if Instant::now() < deadline => {
                let received = fs::metadata(file).map_or(0, |metadata| metadata.len());
                progress(Phase::Downloading, DOWNLOAD_SHARE * (received.min(offer.size) as f32 / offer.size as f32));
                thread::sleep(POLL);
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the bundle download did not finish in time".into());
            }
        }
    }
}

fn verify(file: &Path, offer: &Offer) -> Result<(), String> {
    let length = fs::metadata(file).map_err(|error| format!("cannot read the downloaded bundle: {error}"))?.len();
    if length != offer.size {
        return Err(format!("the bundle has {length} bytes, the channel file says {}", offer.size));
    }
    let mut hasher = Sha256::new();
    let mut reader = File::open(file).map_err(|error| format!("cannot read the downloaded bundle: {error}"))?;
    let mut buffer = vec![0u8; MIB as usize];
    loop {
        let read = reader.read(&mut buffer).map_err(|error| format!("cannot read the downloaded bundle: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if digest != offer.sha256 {
        return Err("the bundle's SHA-256 differs from the channel file".into());
    }
    Ok(())
}

fn bus_error(action: &str, error: &dbus::Error) -> String {
    format!("{action}: {}", error.message().unwrap_or("no reason given"))
}

fn without_variants(mut value: &dyn RefArg) -> Option<&dyn RefArg> {
    while value.arg_type() == ArgType::Variant {
        value = value.as_iter()?.next()?;
    }
    Some(value)
}

fn nested_text(dictionary: &dyn RefArg, name: &str) -> Option<String> {
    let mut items = without_variants(dictionary)?.as_iter()?;
    while let (Some(key), Some(value)) = (items.next(), items.next()) {
        if key.as_str() == Some(name) {
            return without_variants(value)?.as_str().map(String::from);
        }
    }
    None
}

fn bundle_info(info: &PropMap) -> Result<Inspected, String> {
    let manifest_hash = info.get("manifest-hash").and_then(|value| without_variants(&value.0)?.as_str()).unwrap_or_default().to_string();
    let version = info.get("update").and_then(|update| nested_text(&*update.0, "version")).unwrap_or_default();
    if manifest_hash.is_empty() || version.is_empty() {
        return Err("RAUC gave no manifest hash or version for the bundle".into());
    }
    Ok(Inspected { version, manifest_hash })
}

struct Rauc {
    connection: Connection,
}

struct Inspected {
    version: String,
    manifest_hash: String,
}

fn budget(deadline: Instant, now: Instant, limit: Duration) -> Option<Duration> {
    let remaining = deadline.checked_duration_since(now)?.min(limit);
    (remaining >= Duration::from_millis(1)).then_some(remaining)
}

fn install_timeout() -> Failure {
    Failure { result: Phase::Failed, reason: "RAUC did not finish the install within 14 min".into(), written: true, uncertain: true }
}

fn wait_for_completion(
    deadline: Instant,
    now: impl Fn() -> Instant,
    mut process: impl FnMut(Duration) -> Result<Option<i32>, String>,
    mut progress: impl FnMut(Duration),
) -> Result<i32, Failure> {
    loop {
        let poll = budget(deadline, now(), POLL).ok_or_else(install_timeout)?;
        let result = process(poll).map_err(|reason| Failure { result: Phase::Failed, reason, written: true, uncertain: true })?;
        if let Some(code) = result {
            return Ok(code);
        }
        progress(budget(deadline, now(), CALL_LIMIT).ok_or_else(install_timeout)?);
    }
}

impl Rauc {
    fn connect() -> Result<Rauc, String> {
        let connection = Connection::new_system().map_err(|error| bus_error("cannot reach the system bus", &error))?;
        Ok(Rauc { connection })
    }

    fn owner(&self) -> Result<String, String> {
        let proxy = self.connection.with_proxy(BUS, "/org/freedesktop/DBus", CALL_LIMIT);
        let (owner,): (String,) = proxy.method_call(BUS, "GetNameOwner", (RAUC,)).map_err(|error| bus_error("RAUC is not running", &error))?;
        Ok(owner)
    }

    fn inspect(&self, file: &str) -> Result<Inspected, String> {
        let proxy = self.connection.with_proxy(RAUC, "/", CALL_LIMIT);
        let (info,): (PropMap,) =
            proxy.method_call(INSTALLER, "InspectBundle", (file, PropMap::new())).map_err(|error| bus_error("RAUC refused the bundle", &error))?;
        bundle_info(&info)
    }

    fn install(&self, file: &str, manifest_hash: &str, progress: &dyn Fn(Phase, f32)) -> Result<(), Failure> {
        let completed = Arc::new(Mutex::new(None));
        let sink = completed.clone();
        let owner = self.owner().map_err(Failure::failed)?;
        let mut rule = MatchRule::new_signal(INSTALLER, "Completed");
        rule.path = Some("/".into());
        rule.sender = Some(owner.into());
        self.connection
            .add_match(rule, move |(code,): (i32,), _, _| {
                *sink.lock().unwrap() = Some(code);
                true
            })
            .map_err(|error| Failure::failed(bus_error("cannot follow the RAUC install", &error)))?;
        let mut options = PropMap::new();
        options.insert("require-manifest-hash".into(), Variant(Box::new(manifest_hash.to_string()) as Box<dyn RefArg>));
        let deadline = Instant::now() + INSTALL_LIMIT;
        let limit = budget(deadline, Instant::now(), CALL_LIMIT).ok_or_else(install_timeout)?;
        self.connection
            .with_proxy(RAUC, "/", limit)
            .method_call::<(), _, _, _>(INSTALLER, "InstallBundle", (file, options))
            .map_err(|error| {
                let reason = bus_error("RAUC did not start the install", &error);
                if error.name() == Some(NO_REPLY) {
                    Failure { uncertain: true, ..Failure::failed(reason) }
                } else {
                    Failure::failed(reason)
                }
            })?;
        let code = wait_for_completion(
            deadline,
            Instant::now,
            |limit| {
                self.connection.process(limit).map_err(|error| bus_error("lost the connection to RAUC", &error))?;
                Ok(*completed.lock().unwrap())
            },
            |limit| {
                let proxy = self.connection.with_proxy(RAUC, "/", limit);
                if let Ok((percentage, _, _)) = proxy.get::<(i32, String, i32)>(INSTALLER, "Progress") {
                    progress(Phase::Installing, DOWNLOAD_SHARE + WRITE_SHARE * (percentage.clamp(0, 100) as f32 / 100.0));
                }
            },
        )?;
        if code == 0 {
            return Ok(());
        }
        let last_error: String = budget(deadline, Instant::now(), CALL_LIMIT)
            .and_then(|limit| self.connection.with_proxy(RAUC, "/", limit).get(INSTALLER, "LastError").ok())
            .unwrap_or_default();
        let reason = if last_error.is_empty() { format!("RAUC could not install the bundle (code {code})") } else { last_error };
        Err(Failure { result: Phase::Failed, reason, written: true, uncertain: false })
    }
}

pub fn rauc_busy() -> Option<bool> {
    let connection = Connection::new_system().ok()?;
    let bus = connection.with_proxy(BUS, "/org/freedesktop/DBus", QUERY_LIMIT);
    let (running,): (bool,) = bus.method_call(BUS, "NameHasOwner", (RAUC,)).ok()?;
    if !running {
        return Some(false);
    }
    let proxy = connection.with_proxy(RAUC, "/", QUERY_LIMIT);
    let operation: String = proxy.get(INSTALLER, "Operation").ok()?;
    Some(operation != "idle")
}

pub fn refusal() -> Option<String> {
    fs::read_to_string(REFUSAL_FILE).ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
}

pub fn run(url: &str, offer: &Offer, progress: &dyn Fn(Phase, f32), before_write: impl FnOnce() -> Result<(), String>) -> Result<(), Failure> {
    let space = Space::mount(offer.size).map_err(Failure::failed)?;
    progress(Phase::Downloading, 0.0);
    download(url, offer, &space.file, progress).map_err(Failure::failed)?;
    verify(&space.file, offer).map_err(Failure::failed)?;
    let file = space.file.to_string_lossy().into_owned();
    let rauc = Rauc::connect().map_err(Failure::failed)?;
    let inspected = rauc.inspect(&file).map_err(Failure::failed)?;
    if inspected.version != offer.version {
        return Err(Failure::failed(format!("the signed version {} differs from the channel file's {}", inspected.version, offer.version)));
    }
    if let Err(error) = fs::remove_file(REFUSAL_FILE) {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(Failure::failed(format!("cannot remove {REFUSAL_FILE}: {error}")));
        }
    }
    before_write().map_err(Failure::failed)?;
    progress(Phase::Installing, DOWNLOAD_SHARE);
    rauc.install(&file, &inspected.manifest_hash, progress).map_err(|failure| match refusal() {
        Some(reason) => Failure { result: Phase::Refused, reason, ..failure },
        None => failure,
    })?;
    progress(Phase::Installing, DOWNLOAD_SHARE + WRITE_SHARE);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_reply_and_progress_share_the_dispatch_deadline() {
        let start = Instant::now();
        let deadline = start + Duration::from_millis(14);
        let reply = start + Duration::from_millis(8);
        let late = reply + Duration::from_millis(5);
        assert_eq!(budget(deadline, reply, POLL), Some(Duration::from_millis(6)));
        assert_eq!(budget(deadline, late, CALL_LIMIT), Some(Duration::from_millis(1)));
        assert_eq!(budget(deadline, late + Duration::from_millis(1), CALL_LIMIT), None);
        assert_eq!(budget(deadline, late + Duration::from_secs(1), POLL), None);
        let now = std::cell::Cell::new(reply);
        let result = wait_for_completion(
            deadline,
            || now.get(),
            |limit| {
                assert_eq!(limit, Duration::from_millis(6));
                now.set(late);
                Ok(None)
            },
            |limit| {
                assert_eq!(limit, Duration::from_millis(1));
                now.set(now.get() + limit);
            },
        );
        assert_eq!(now.get(), deadline);
        assert!(result.is_err_and(|failure| failure.uncertain && failure.written));
    }

    const GITHUB: &str = "https://github.com/bzumik1/wallview/releases/download/channels";

    fn text(value: &str) -> Variant<Box<dyn RefArg>> {
        Variant(Box::new(value.to_string()))
    }

    fn over_the_bus(info: PropMap) -> PropMap {
        dbus::Message::new_method_call("de.pengutronix.rauc", "/", INSTALLER, "InspectBundle").unwrap().append1(info).read1().unwrap()
    }

    fn update() -> PropMap {
        PropMap::from([("compatible".to_string(), text("wallview-nspanel-pro")), ("version".to_string(), text("2026.12.2"))])
    }

    #[test]
    fn reads_the_inspected_bundle_as_rauc_sends_it() {
        let doubled = PropMap::from([
            ("manifest-hash".to_string(), text("ab12")),
            ("update".to_string(), Variant(Box::new(Variant(Box::new(update()) as Box<dyn RefArg>)) as Box<dyn RefArg>)),
        ]);
        let info = bundle_info(&over_the_bus(doubled)).unwrap();
        assert_eq!((info.version.as_str(), info.manifest_hash.as_str()), ("2026.12.2", "ab12"));
        let single = PropMap::from([("manifest-hash".to_string(), text("ab12")), ("update".to_string(), Variant(Box::new(update()) as Box<dyn RefArg>))]);
        assert_eq!(bundle_info(&over_the_bus(single)).unwrap().version, "2026.12.2");
        let without_version = PropMap::from([("manifest-hash".to_string(), text("ab12")), ("update".to_string(), Variant(Box::new(PropMap::new()) as Box<dyn RefArg>))]);
        assert!(bundle_info(&over_the_bus(without_version)).is_err());
    }

    #[test]
    fn resolves_the_bundle_against_the_source() {
        assert_eq!(
            bundle_url(GITHUB, "https://github.com/bzumik1/wallview/releases/download/v2026.12.1/wallview-2026.12.1.raucb").unwrap(),
            "https://github.com/bzumik1/wallview/releases/download/v2026.12.1/wallview-2026.12.1.raucb"
        );
        assert_eq!(bundle_url("http://192.0.2.10:8080/wallview", "wallview.raucb").unwrap(), "http://192.0.2.10:8080/wallview/wallview.raucb");
        assert_eq!(bundle_url("http://192.0.2.10:8080/wallview", "/other/b.raucb").unwrap(), "http://192.0.2.10:8080/other/b.raucb");
        assert_eq!(bundle_url("http://[2001:db8::1]", "b.raucb").unwrap(), "http://[2001:db8::1]/b.raucb");
        assert_eq!(bundle_url("http://192.0.2.10", "v1/b.raucb").unwrap(), "http://192.0.2.10/v1/b.raucb");
    }

    #[test]
    fn refuses_foreign_hosts_and_path_tricks() {
        for bundle in [
            "https://example.com/b.raucb",
            "http://github.com/bzumik1/wallview/b.raucb",
            "https://github.com.example.com/b.raucb",
            "https://github.com:8443/b.raucb",
            "https://github.com",
            "//example.com/b.raucb",
            "ftp://github.com/b.raucb",
            "../b.raucb",
            "v1/../../b.raucb",
            "./b.raucb",
            "a//b.raucb",
            "%2e%2e/b.raucb",
            "b.raucb?x=1",
            "b raucb",
            "",
        ] {
            assert!(bundle_url(GITHUB, bundle).is_err(), "{bundle}");
        }
        assert!(bundle_url("http://192.0.2.10/a/../b", "b.raucb").is_err());
        assert!(bundle_url(GITHUB, &"a".repeat(1100)).is_err());
    }

    #[test]
    fn the_bundle_must_fit_in_memory_with_room_to_spare() {
        assert_eq!(available_memory("MemTotal: 2000000 kB\nMemAvailable:    1200000 kB\n"), Some(1_228_800_000));
        assert_eq!(available_memory("MemTotal: 2000000 kB\n"), None);
        assert!(fits(300 * MIB, Some(1200 * MIB)).is_ok());
        assert!(fits(300 * MIB, Some(500 * MIB)).unwrap_err().contains("only 500 MiB"));
        assert!(fits(MAX_BUNDLE + 1, Some(u64::MAX / 2)).unwrap_err().contains("limit"));
        assert!(fits(MIB, None).is_err());
    }

    #[test]
    fn checks_size_and_sha256_of_the_download() {
        let directory = std::env::temp_dir().join(format!("wallview-verify-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let file = directory.join("bundle");
        fs::write(&file, b"abc").unwrap();
        let mut offer = Offer {
            version: "2026.12.1".into(),
            min_version: None,
            bundle: "b.raucb".into(),
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            title: String::new(),
            release_url: String::new(),
            notes: String::new(),
        };
        assert!(verify(&file, &offer).is_ok());
        offer.size = 4;
        assert!(verify(&file, &offer).unwrap_err().contains("3 bytes"));
        offer.size = 3;
        offer.sha256 = "0".repeat(64);
        assert!(verify(&file, &offer).unwrap_err().contains("SHA-256"));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn names_the_common_curl_failures() {
        assert!(curl_reason(Some(7)).contains("connect"));
        assert!(curl_reason(Some(63)).contains("larger"));
        assert!(curl_reason(Some(99)).contains("99"));
    }
}
