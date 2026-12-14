use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub const PROGRAM: &str = "/usr/sbin/otbr-agent";
const PROGRAM_ENV: &str = "WALLVIEW_OTBR_AGENT";
const DATA_DIRECTORY: &str = "/data/wallview/thread";
const RUN_DIRECTORY: &str = "/run/wallview";
const PIDFILE: &str = "/run/wallview/otbr-agent.pid";
const NAME: &str = "otbr-agent";
const THREAD_INTERFACE: &str = "wpan0";
const BACKBONE_INTERFACE: &str = "wlan0";
const LOG_LEVEL: &str = "5";
const IPV6_CONF: &str = "/proc/sys/net/ipv6/conf";
const BACKBONE_INDEX: &str = "/sys/class/net/wlan0/ifindex";
pub const STRANGER: &str = "An otbr-agent that WallView did not start is running; stop it first";
const STOP_LIMIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);

pub fn program() -> String {
    std::env::var(PROGRAM_ENV).unwrap_or_else(|_| PROGRAM.to_string())
}

pub fn arguments(serial: &str, hardware_flow: bool) -> Vec<String> {
    let mut radio = format!("spinel+hdlc+uart://{serial}?uart-baudrate=115200&uart-exclusive");
    if hardware_flow {
        radio.push_str("&uart-flow-control");
    }
    [
        "-I",
        THREAD_INTERFACE,
        "-B",
        BACKBONE_INTERFACE,
        "--data-path",
        DATA_DIRECTORY,
        "--rest-listen-address",
        super::rest_proxy::SOCKET,
        "-d",
        LOG_LEVEL,
        &radio,
        &format!("trel://{BACKBONE_INTERFACE}"),
    ]
    .iter()
    .map(|argument| argument.to_string())
    .collect()
}

fn write_ipv6(setting: &str, value: &str) -> io::Result<()> {
    let path = format!("{IPV6_CONF}/{setting}");
    fs::write(&path, value).map_err(|error| io::Error::new(error.kind(), format!("{path}: {error}")))
}

fn enable_ipv6() -> io::Result<()> {
    write_ipv6("default/disable_ipv6", "0")?;
    write_ipv6("all/disable_ipv6", "0")?;
    write_ipv6("all/forwarding", "1")?;
    write_ipv6(&format!("{BACKBONE_INTERFACE}/accept_ra"), "2")?;
    write_ipv6(&format!("{BACKBONE_INTERFACE}/accept_ra_rt_info_max_plen"), "64")
}

fn disable_ipv6() {
    if !Path::new(IPV6_CONF).exists() {
        return;
    }
    for (setting, value) in [("all/forwarding", "0"), ("default/disable_ipv6", "1"), ("all/disable_ipv6", "1")] {
        if let Err(error) = write_ipv6(setting, value) {
            crate::log_warning!("radio: cannot restore IPv6 after the Thread border router: {error}");
        }
    }
}

fn leftover_in(pidfile: &Path, proc: &Path) -> Option<u32> {
    let pid: u32 = fs::read_to_string(pidfile).ok()?.trim().parse().ok().filter(|pid| *pid > 1)?;
    let comm = fs::read_to_string(proc.join(pid.to_string()).join("comm")).ok()?;
    (comm.trim_end() == NAME).then_some(pid)
}

fn alive(pid: u32, proc: &Path) -> bool {
    fs::read_to_string(proc.join(pid.to_string()).join("comm")).is_ok_and(|comm| comm.trim_end() == NAME)
}

fn wait_for_exit(pid: u32, deadline: Instant) -> bool {
    while alive(pid, Path::new("/proc")) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(POLL);
    }
    true
}

fn terminate(pid: u32) -> bool {
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    if wait_for_exit(pid, Instant::now() + STOP_LIMIT) {
        return true;
    }
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
    wait_for_exit(pid, Instant::now() + STOP_LIMIT)
}

pub fn stop_leftover() {
    if let Some(pid) = leftover_in(Path::new(PIDFILE), Path::new("/proc")) {
        crate::log_warning!("radio: stopping otbr-agent {pid} left over from an earlier agent");
        if !terminate(pid) {
            crate::log_warning!("radio: otbr-agent {pid} does not exit");
            return;
        }
    }
    let _ = fs::remove_file(PIDFILE);
    disable_ipv6();
}

pub fn backbone_index() -> Option<u32> {
    index_in(Path::new(BACKBONE_INDEX))
}

fn index_in(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

struct Stranger {
    pid: u32,
    parent: u32,
    command: Vec<String>,
}

fn parent_of(status: &str) -> Option<u32> {
    status.lines().find_map(|line| line.strip_prefix("PPid:"))?.trim().parse().ok()
}

fn strangers_in(proc: &Path, own: u32) -> Vec<Stranger> {
    let Ok(entries) = fs::read_dir(proc) else {
        return Vec::new();
    };
    let mut strangers: Vec<Stranger> = entries
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let directory = entry.path();
            if fs::read_to_string(directory.join("comm")).ok()?.trim_end() != NAME {
                return None;
            }
            let status = fs::read_to_string(directory.join("status")).ok()?;
            if status.lines().any(|line| line.strip_prefix("State:").is_some_and(|state| state.trim_start().starts_with('Z'))) {
                return None;
            }
            let parent = parent_of(&status)?;
            let command = fs::read(directory.join("cmdline"))
                .map(|bytes| {
                    let parts = bytes.split(|byte| *byte == 0).filter(|part| !part.is_empty());
                    parts.map(|part| String::from_utf8_lossy(part).into_owned()).collect()
                })
                .unwrap_or_default();
            (parent != own).then_some(Stranger { pid, parent, command })
        })
        .collect();
    strangers.sort_by_key(|stranger| stranger.pid);
    strangers
}

fn is_leftover(stranger: &Stranger, serial: &str) -> bool {
    stranger.parent == 1
        && [false, true].into_iter().any(|hardware_flow| {
            let mut command = vec![program()];
            command.extend(arguments(serial, hardware_flow));
            stranger.command == command
        })
}

fn guard_in(proc: &Path, own: u32, serial: &str, stop: &mut dyn FnMut(u32)) -> Result<(), String> {
    for stranger in strangers_in(proc, own) {
        if is_leftover(&stranger, serial) {
            crate::log_warning!("radio: stopping otbr-agent {} that an earlier agent started", stranger.pid);
            stop(stranger.pid);
        }
    }
    if strangers_in(proc, own).is_empty() {
        Ok(())
    } else {
        Err(STRANGER.into())
    }
}

pub fn guard(serial: &str) -> Result<(), String> {
    guard_in(Path::new("/proc"), std::process::id(), serial, &mut |pid| {
        if !terminate(pid) {
            crate::log_warning!("radio: otbr-agent {pid} does not exit");
        }
    })
}

fn prepare_data() -> io::Result<()> {
    fs::create_dir_all(DATA_DIRECTORY)?;
    fs::set_permissions(DATA_DIRECTORY, fs::Permissions::from_mode(0o700))
}

pub struct BorderRouter {
    child: Child,
    status: Option<ExitStatus>,
}

impl BorderRouter {
    pub fn start(serial: &str, hardware_flow: bool) -> io::Result<BorderRouter> {
        prepare_data()?;
        if let Err(error) = enable_ipv6() {
            disable_ipv6();
            return Err(error);
        }
        let parent = std::process::id();
        let mut command = Command::new(program());
        command.args(arguments(serial, hardware_flow)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::inherit());
        unsafe {
            command.pre_exec(move || {
                libc::umask(0o077);
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() as u32 != parent {
                    return Err(io::Error::other("the agent has exited"));
                }
                Ok(())
            });
        }
        match command.spawn() {
            Ok(child) => {
                if let Err(error) = fs::create_dir_all(RUN_DIRECTORY).and_then(|()| fs::write(PIDFILE, format!("{}\n", child.id()))) {
                    crate::log_warning!("radio: {PIDFILE}: {error}");
                }
                Ok(BorderRouter { child, status: None })
            }
            Err(error) => {
                disable_ipv6();
                Err(io::Error::new(error.kind(), format!("cannot start {}: {error}", program())))
            }
        }
    }

    pub fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.status.is_none() {
            self.status = self.child.try_wait()?;
        }
        Ok(self.status)
    }

    fn signal(&self, signal: libc::c_int) {
        unsafe {
            libc::kill(self.child.id() as libc::pid_t, signal);
        }
    }

    fn wait_until(&mut self, deadline: Instant) -> bool {
        loop {
            match self.exited() {
                Ok(Some(_)) => return true,
                Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
                Ok(None) => return false,
                Err(error) => {
                    crate::log_warning!("radio: waiting for otbr-agent: {error}");
                    return false;
                }
            }
        }
    }
}

impl Drop for BorderRouter {
    fn drop(&mut self) {
        if !matches!(self.exited(), Ok(Some(_))) {
            self.signal(libc::SIGTERM);
            if !self.wait_until(Instant::now() + STOP_LIMIT) {
                crate::log_warning!("radio: otbr-agent did not stop within {} s, killing it", STOP_LIMIT.as_secs());
                let _ = self.child.kill();
                match self.child.wait() {
                    Ok(status) => self.status = Some(status),
                    Err(error) => crate::log_warning!("radio: waiting for otbr-agent: {error}"),
                }
            }
        }
        let _ = fs::remove_file(PIDFILE);
        disable_ipv6();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_radio_url_names_the_uart_its_rate_and_the_exclusive_lock() {
        let plain = arguments("/dev/ttyS5", false);
        assert!(plain.contains(&"spinel+hdlc+uart:///dev/ttyS5?uart-baudrate=115200&uart-exclusive".to_string()));
        let flow = arguments("/dev/ttyS5", true);
        assert!(flow.contains(&"spinel+hdlc+uart:///dev/ttyS5?uart-baudrate=115200&uart-exclusive&uart-flow-control".to_string()));
        assert_eq!(plain.last().map(String::as_str), Some("trel://wlan0"));
        let pair = |name: &str| plain.iter().position(|argument| argument == name).map(|index| plain[index + 1].as_str());
        assert_eq!(pair("-I"), Some("wpan0"));
        assert_eq!(pair("-B"), Some("wlan0"));
        assert_eq!(pair("--data-path"), Some("/data/wallview/thread"));
        assert_eq!(pair("--rest-listen-address"), Some("/run/wallview/otbr-rest/rest.sock"));
        assert_eq!(pair("--rest-listen-port"), None);
    }

    #[test]
    fn a_leftover_counts_only_when_its_pid_is_a_live_otbr_agent() {
        let root = std::env::temp_dir().join(format!("wallview-otbr-pid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (pidfile, proc) = (root.join("otbr-agent.pid"), root.join("proc"));
        fs::create_dir_all(proc.join("812")).unwrap();
        assert_eq!(leftover_in(&pidfile, &proc), None);
        fs::write(&pidfile, "812\n").unwrap();
        assert_eq!(leftover_in(&pidfile, &proc), None);
        fs::write(proc.join("812/comm"), "sh\n").unwrap();
        assert_eq!(leftover_in(&pidfile, &proc), None);
        fs::write(proc.join("812/comm"), "otbr-agent\n").unwrap();
        assert_eq!(leftover_in(&pidfile, &proc), Some(812));
        for text in ["0\n", "1\n", "-812\n", "812 1\n", ""] {
            fs::write(&pidfile, text).unwrap();
            assert_eq!(leftover_in(&pidfile, &proc), None, "{text:?}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    fn fake_process(proc: &Path, pid: u32, comm: &str, parent: u32, command: &[&str]) {
        let directory = proc.join(pid.to_string());
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("comm"), format!("{comm}\n")).unwrap();
        fs::write(directory.join("status"), format!("Name:\t{comm}\nState:\tS (sleeping)\nPPid:\t{parent}\nUid:\t0\t0\t0\t0\n")).unwrap();
        let mut cmdline = command.join("\0").into_bytes();
        cmdline.push(0);
        fs::write(directory.join("cmdline"), cmdline).unwrap();
    }

    fn own_command(serial: &str, hardware_flow: bool) -> Vec<String> {
        let mut command = vec![program()];
        command.extend(arguments(serial, hardware_flow));
        command
    }

    fn fake_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("wallview-otbr-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn only_other_processes_named_otbr_agent_are_strangers() {
        let proc = fake_root("strangers");
        fake_process(&proc, 100, "otbr-agent", 77, &["otbr-agent"]);
        fake_process(&proc, 200, "otbr-agent", 1, &["otbr-agent"]);
        fake_process(&proc, 300, "sleep", 1, &["sleep", "9"]);
        fake_process(&proc, 400, "otbr-agent-x", 1, &["x"]);
        fs::create_dir_all(proc.join("self")).unwrap();
        fake_process(&proc, 500, "otbr-agent", 1, &["otbr-agent"]);
        let status = proc.join("500/status");
        fs::write(&status, fs::read_to_string(&status).unwrap().replace("S (sleeping)", "Z (zombie)")).unwrap();
        let pids: Vec<u32> = strangers_in(&proc, 77).iter().map(|stranger| stranger.pid).collect();
        assert_eq!(pids, [200]);
        assert!(strangers_in(&proc.join("missing"), 77).is_empty());
        fs::remove_dir_all(&proc).unwrap();
    }

    #[test]
    fn a_leftover_is_an_orphan_with_exactly_the_agents_own_arguments() {
        let leftover = |parent, command: Vec<String>| is_leftover(&Stranger { pid: 5, parent, command }, "/dev/ttyS5");
        assert!(leftover(1, own_command("/dev/ttyS5", false)));
        assert!(leftover(1, own_command("/dev/ttyS5", true)));
        assert!(!leftover(812, own_command("/dev/ttyS5", false)));
        assert!(!leftover(1, own_command("/dev/ttyS4", false)));
        assert!(!leftover(1, vec![program()]));
        let mut extra = own_command("/dev/ttyS5", false);
        extra.push("--extra".into());
        assert!(!leftover(1, extra));
        let mut other_program = own_command("/dev/ttyS5", false);
        other_program[0] = "/tmp/otbr-agent".into();
        assert!(!leftover(1, other_program));
    }

    #[test]
    fn the_guard_stops_a_leftover_and_refuses_everything_else() {
        let proc = fake_root("guard");
        let own = own_command("/dev/ttyS5", false);
        let own: Vec<&str> = own.iter().map(String::as_str).collect();
        fake_process(&proc, 500, "otbr-agent", 1, &own);
        let mut stopped = Vec::new();
        let result = guard_in(&proc, 77, "/dev/ttyS5", &mut |pid| {
            stopped.push(pid);
            fs::remove_dir_all(proc.join(pid.to_string())).unwrap();
        });
        assert_eq!(result, Ok(()));
        assert_eq!(stopped, [500]);

        fake_process(&proc, 600, "otbr-agent", 1, &["otbr-agent", "-I", "wpan0"]);
        fake_process(&proc, 700, "otbr-agent", 1, &own);
        let mut stopped = Vec::new();
        let result = guard_in(&proc, 77, "/dev/ttyS5", &mut |pid| {
            stopped.push(pid);
            fs::remove_dir_all(proc.join(pid.to_string())).unwrap();
        });
        assert_eq!(result, Err(STRANGER.to_string()));
        assert_eq!(stopped, [700]);

        fake_process(&proc, 800, "otbr-agent", 77, &own);
        fs::remove_dir_all(proc.join("600")).unwrap();
        assert_eq!(guard_in(&proc, 77, "/dev/ttyS5", &mut |_| panic!("stopped our own child")), Ok(()));
        fs::remove_dir_all(&proc).unwrap();
    }

    #[test]
    fn the_backbone_index_is_the_number_in_the_file() {
        let root = fake_root("index");
        let path = root.join("ifindex");
        assert_eq!(index_in(&path), None);
        fs::write(&path, "3\n").unwrap();
        assert_eq!(index_in(&path), Some(3));
        fs::write(&path, "x\n").unwrap();
        assert_eq!(index_in(&path), None);
        fs::remove_dir_all(&root).unwrap();
    }
}
