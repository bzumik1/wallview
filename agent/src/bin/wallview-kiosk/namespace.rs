use std::ffi::CString;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};

use crate::profile::{self, Version};
use crate::{layout, sys};

pub struct DevTools {
    pub commands: OwnedFd,
    pub events: OwnedFd,
}

pub struct Launch {
    pub tree: PathBuf,
    pub profile: PathBuf,
    pub wayland_socket: Option<PathBuf>,
    pub render_node: Option<PathBuf>,
    pub preload: Option<PathBuf>,
    pub resolv_conf: PathBuf,
    pub policies: Vec<(&'static str, Vec<u8>)>,
    pub arguments: Vec<String>,
    pub environment: Vec<String>,
    pub devtools: DevTools,
    pub fresh_profile: bool,
    pub cgroup: Option<std::fs::File>,
}

struct Prepared {
    launch: Launch,
    argv: Vec<CString>,
    envp: Vec<CString>,
}

const COMMANDS_FD: RawFd = 3;
const EVENTS_FD: RawFd = 4;
const SETUP_FAILED: i32 = 70;
const CHILD_FAILED: i32 = 71;
const EXEC_FAILED: i32 = 127;

static CHROMIUM: AtomicI32 = AtomicI32::new(0);

pub fn spawn(launch: Launch) -> io::Result<libc::pid_t> {
    check_profile(&launch.profile)?;
    if !launch.tree.join(layout::CHROMIUM.trim_start_matches('/')).is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("no Chromium in {}", launch.tree.display())));
    }
    let argv = std::iter::once(layout::CHROMIUM.to_string())
        .chain(launch.arguments.iter().cloned())
        .map(|argument| sys::cstring(argument.as_bytes()))
        .collect::<io::Result<_>>()?;
    let envp = launch.environment.iter().map(|variable| sys::cstring(variable.as_bytes())).collect::<io::Result<_>>()?;
    let prepared = Prepared { launch, argv, envp };
    let mut fds = [0; 2];
    sys::check(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) })?;
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    let flags = (libc::CLONE_NEWPID | libc::CLONE_NEWNS | libc::SIGCHLD) as libc::c_ulong;
    let unblocked = block_termination()?;
    let pid = unsafe { libc::syscall(libc::SYS_clone, flags, 0usize, 0usize, 0usize, 0usize) };
    if pid == 0 {
        drop(write);
        init(&prepared, read, &unblocked);
    }
    let cloned = if pid < 0 { Err(io::Error::last_os_error()) } else { Ok(pid) };
    set_signal_mask(&unblocked)?;
    let pid = cloned?;
    drop(read);
    if let Some(procs) = &prepared.launch.cgroup {
        if let Err(error) = std::io::Write::write_all(&mut &*procs, pid.to_string().as_bytes()) {
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
            let mut status = 0;
            unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) };
            return Err(sys::context(error, "the browser's cgroup"));
        }
    }
    let _ = sys::write_all(&write, b"1");
    Ok(pid as libc::pid_t)
}

fn check_profile(profile: &Path) -> io::Result<()> {
    let status = fs::symlink_metadata(profile).map_err(|error| sys::context(error, profile.display()))?;
    if !status.file_type().is_dir() || status.uid() != layout::KIOSK_UID {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is not a directory owned by kiosk", profile.display())));
    }
    Ok(())
}

fn init(prepared: &Prepared, sync: OwnedFd, unblocked: &libc::sigset_t) -> ! {
    let code = match setup(prepared, sync, unblocked).and_then(|chromium| set_signal_mask(unblocked).map(|()| chromium)) {
        Ok(chromium) => reap(chromium),
        Err(error) => {
            eprintln!("wallview-kiosk: namespace: {error}");
            SETUP_FAILED
        }
    };
    sys::exit(code)
}

fn setup(prepared: &Prepared, sync: OwnedFd, unblocked: &libc::sigset_t) -> io::Result<libc::pid_t> {
    sys::check(unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0) })?;
    forward_termination()?;
    let mut byte = [0u8; 1];
    if unsafe { libc::read(sync.as_raw_fd(), byte.as_mut_ptr().cast(), 1) } != 1 {
        return Err(io::Error::other("the supervisor is gone"));
    }
    drop(sync);
    unsafe { libc::umask(0o022) };
    let launch = &prepared.launch;
    mounts(launch)?;
    pivot(&launch.tree)?;
    place_devtools(&launch.devtools)?;
    let installed = fs::read_to_string(layout::INSTALLED_VERSION).ok().and_then(|text| Version::parse(&text));
    if installed.is_none() {
        eprintln!("wallview-kiosk: no installed Chromium version, the downgrade check is skipped");
    }
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    if pid == 0 {
        chromium(prepared, installed, unblocked);
    }
    CHROMIUM.store(pid, Ordering::SeqCst);
    unsafe {
        libc::close(COMMANDS_FD);
        libc::close(EVENTS_FD);
    }
    Ok(pid)
}

extern "C" fn forward(_: libc::c_int) {
    let pid = CHROMIUM.load(Ordering::SeqCst);
    if pid > 0 {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

const TERMINATION: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

fn block_termination() -> io::Result<libc::sigset_t> {
    let mut blocked: libc::sigset_t = unsafe { std::mem::zeroed() };
    let mut previous: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe { libc::sigemptyset(&mut blocked) };
    for signal in TERMINATION {
        unsafe { libc::sigaddset(&mut blocked, signal) };
    }
    sys::check(unsafe { libc::sigprocmask(libc::SIG_BLOCK, &blocked, &mut previous) })?;
    Ok(previous)
}

fn set_signal_mask(mask: &libc::sigset_t) -> io::Result<()> {
    sys::check(unsafe { libc::sigprocmask(libc::SIG_SETMASK, mask, std::ptr::null_mut()) }).map(drop)
}

fn forward_termination() -> io::Result<()> {
    for signal in TERMINATION {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = forward as extern "C" fn(libc::c_int) as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        sys::check(unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) })?;
    }
    Ok(())
}

fn reap(chromium: libc::pid_t) -> i32 {
    let mut code = None;
    loop {
        let mut status = 0;
        let pid = unsafe { libc::waitpid(-1, &mut status, 0) };
        if pid < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return code.unwrap_or(SETUP_FAILED);
        }
        if pid == chromium {
            CHROMIUM.store(0, Ordering::SeqCst);
            code = Some(if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { 128 + libc::WTERMSIG(status) });
            unsafe { libc::kill(-1, libc::SIGKILL) };
        }
    }
}

fn inside(tree: &Path, path: &str) -> PathBuf {
    tree.join(path.trim_start_matches('/'))
}

fn mounts(launch: &Launch) -> io::Result<()> {
    let tree = launch.tree.as_path();
    let at = |path: &str| inside(tree, path);
    let (nosuid, nodev, noexec) = (libc::MS_NOSUID, libc::MS_NODEV, libc::MS_NOEXEC);
    let tmpfs = |path: &str, flags: libc::c_ulong, options: String| sys::mount(Some(Path::new("tmpfs")), &at(path), Some("tmpfs"), flags, Some(&options));

    sys::mount(None, Path::new("/"), None, libc::MS_REC | libc::MS_PRIVATE, None)?;
    sys::mount(Some(tree), tree, None, libc::MS_BIND | libc::MS_REC, None)?;
    read_only(tree, nosuid | nodev)?;

    sys::mount(Some(Path::new("proc")), &at("/proc"), Some("proc"), nosuid | nodev | noexec, None)?;

    tmpfs("/dev", nosuid | noexec, format!("mode=0755,size={}", layout::DEV_SIZE))?;
    for node in ["null", "zero", "random", "urandom"] {
        bind_file(&Path::new("/dev").join(node), &at("/dev").join(node))?;
    }
    if let Some(render_node) = &launch.render_node {
        let name = render_node.file_name().filter(|name| name.to_string_lossy().starts_with("renderD"));
        let name = name.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the render node is not a renderD node"))?;
        directory(&at("/dev/dri"), 0o755)?;
        bind_file(render_node, &at("/dev/dri").join(name))?;
    }
    std::os::unix::fs::symlink("/proc/self/fd", at("/dev/fd"))?;
    directory(&at("/dev/shm"), 0o755)?;
    tmpfs("/dev/shm", nosuid | nodev | noexec, format!("mode=1777,size={}", layout::SHM_SIZE))?;

    sys::mount(Some(Path::new("/sys")), &at("/sys"), None, libc::MS_BIND, None)?;
    read_only(&at("/sys"), nosuid | nodev | noexec)?;

    tmpfs("/tmp", nosuid | nodev | noexec, format!("mode=1777,size={}", layout::TMP_SIZE))?;

    tmpfs("/run", nosuid | nodev | noexec, format!("mode=0755,size={}", layout::RUN_SIZE))?;
    directory(&at("/run/user"), 0o755)?;
    directory(&at(layout::RUNTIME_DIRECTORY), 0o700)?;
    let runtime = format!("mode=0700,uid={},gid={},size={}", layout::KIOSK_UID, layout::KIOSK_GID, layout::RUNTIME_SIZE);
    tmpfs(layout::RUNTIME_DIRECTORY, nosuid | nodev | noexec, runtime)?;
    if let Some(socket) = &launch.wayland_socket {
        bind_file(socket, &at(layout::WAYLAND_SOCKET))?;
    }
    if let Some(preload) = &launch.preload {
        bind_file(preload, &at(layout::PRELOAD))?;
        read_only(&at(layout::PRELOAD), nosuid | nodev)?;
    }

    if launch.resolv_conf.exists() {
        sys::mount(Some(&launch.resolv_conf), &at("/etc/resolv.conf"), None, libc::MS_BIND, None)?;
        read_only(&at("/etc/resolv.conf"), nosuid | nodev | noexec)?;
    } else {
        eprintln!("wallview-kiosk: no {}, the browser starts without a resolver", launch.resolv_conf.display());
    }

    let master_preferences = match fs::read(at("/etc/chromium/master_preferences")) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(sys::context(error, "master_preferences")),
    };
    tmpfs("/etc/chromium", nosuid | nodev | noexec, format!("mode=0755,size={}", layout::ETC_CHROMIUM_SIZE))?;
    if let Some(contents) = master_preferences {
        new_file(&at("/etc/chromium/master_preferences"), &contents)?;
    }
    directory(&at("/etc/chromium/policies"), 0o755)?;
    directory(&at(layout::POLICY_DIRECTORY), 0o755)?;
    for (name, contents) in &launch.policies {
        new_file(&at(layout::POLICY_DIRECTORY).join(name), contents)?;
    }
    sys::mount(None, &at("/etc/chromium"), None, libc::MS_REMOUNT | libc::MS_RDONLY | nosuid | nodev | noexec, None)?;

    sys::mount(Some(&launch.profile), &at(layout::PROFILE), None, libc::MS_BIND, None)?;
    sys::mount(None, &at(layout::PROFILE), None, libc::MS_REMOUNT | libc::MS_BIND | nosuid | nodev | noexec, None)
}

fn read_only(target: &Path, flags: libc::c_ulong) -> io::Result<()> {
    sys::mount(None, target, None, libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY | flags, None)
}

fn directory(path: &Path, mode: u32) -> io::Result<()> {
    DirBuilder::new().mode(mode).create(path).map_err(|error| sys::context(error, path.display()))
}

fn new_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o644).open(path).map_err(|error| sys::context(error, path.display()))?;
    file.write_all(contents)
}

fn bind_file(source: &Path, target: &Path) -> io::Result<()> {
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(target).map_err(|error| sys::context(error, target.display()))?;
    sys::mount(Some(source), target, None, libc::MS_BIND, None)
}

fn pivot(tree: &Path) -> io::Result<()> {
    std::env::set_current_dir(tree)?;
    let dot = c".";
    sys::check(unsafe { libc::syscall(libc::SYS_pivot_root, dot.as_ptr(), dot.as_ptr()) } as libc::c_int)
        .map_err(|error| sys::context(error, "pivot_root"))?;
    sys::check(unsafe { libc::umount2(dot.as_ptr(), libc::MNT_DETACH) }).map_err(|error| sys::context(error, "detach the old root"))?;
    std::env::set_current_dir("/")
}

fn place_devtools(devtools: &DevTools) -> io::Result<()> {
    let commands = sys::check(unsafe { libc::fcntl(devtools.commands.as_raw_fd(), libc::F_DUPFD, 10) })?;
    let events = sys::check(unsafe { libc::fcntl(devtools.events.as_raw_fd(), libc::F_DUPFD, 10) })?;
    sys::check(unsafe { libc::dup2(commands, COMMANDS_FD) })?;
    sys::check(unsafe { libc::dup2(events, EVENTS_FD) })?;
    sys::check(unsafe { libc::syscall(libc::SYS_close_range, EVENTS_FD as libc::c_uint + 1, libc::c_uint::MAX, 0) } as libc::c_int)?;
    Ok(())
}

fn chromium(prepared: &Prepared, installed: Option<Version>, unblocked: &libc::sigset_t) -> ! {
    for signal in TERMINATION {
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
    if let Err(error) = drop_privileges() {
        eprintln!("wallview-kiosk: privileges: {error}");
        sys::exit(CHILD_FAILED);
    }
    let request = profile::Request { fresh: prepared.launch.fresh_profile, installed, cache_limit: profile::CACHE_LIMIT };
    let prepared_profile = sys::path(Path::new(layout::PROFILE))
        .and_then(|path| sys::check(unsafe { libc::fchmodat(libc::AT_FDCWD, path.as_ptr(), 0o700, 0) }).map(|_| path))
        .and_then(|path| sys::open_directory(libc::AT_FDCWD, &path))
        .and_then(|profile| profile::prepare(&profile, &request));
    match prepared_profile {
        Ok(notes) => notes.iter().for_each(|note| eprintln!("wallview-kiosk: {note}")),
        Err(error) => {
            eprintln!("wallview-kiosk: profile: {error}");
            sys::exit(CHILD_FAILED);
        }
    }
    unsafe { libc::umask(0o077) };
    let pointers = |strings: &[CString]| strings.iter().map(|string| string.as_ptr()).chain(std::iter::once(std::ptr::null())).collect::<Vec<_>>();
    let (argv, envp) = (pointers(&prepared.argv), pointers(&prepared.envp));
    if let Err(error) = set_signal_mask(unblocked) {
        eprintln!("wallview-kiosk: signal mask: {error}");
        sys::exit(CHILD_FAILED);
    }
    unsafe { libc::execve(argv[0], argv.as_ptr(), envp.as_ptr()) };
    eprintln!("wallview-kiosk: exec {}: {}", layout::CHROMIUM, io::Error::last_os_error());
    sys::exit(EXEC_FAILED)
}

fn drop_privileges() -> io::Result<()> {
    let nice = libc::rlimit { rlim_cur: 30, rlim_max: 30 };
    let realtime = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let tasks = libc::rlimit { rlim_cur: layout::MAX_TASKS, rlim_max: layout::MAX_TASKS };
    sys::check(unsafe { libc::setrlimit(libc::RLIMIT_NICE, &nice) })?;
    sys::check(unsafe { libc::setrlimit(libc::RLIMIT_RTPRIO, &realtime) })?;
    sys::check(unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &tasks) })?;
    let last = fs::read_to_string("/proc/sys/kernel/cap_last_cap")?.trim().parse::<libc::c_ulong>().map_err(io::Error::other)?;
    for capability in 0..=last {
        sys::check(unsafe { libc::prctl(libc::PR_CAPBSET_DROP, capability, 0, 0, 0) })?;
    }
    let groups = [layout::WAYLAND_GID];
    sys::check(unsafe { libc::setgroups(groups.len(), groups.as_ptr()) })?;
    sys::check(unsafe { libc::setresgid(layout::KIOSK_GID, layout::KIOSK_GID, layout::KIOSK_GID) })?;
    sys::check(unsafe { libc::setresuid(layout::KIOSK_UID, layout::KIOSK_UID, layout::KIOSK_UID) })?;
    if unsafe { libc::setuid(0) } == 0 || unsafe { libc::geteuid() } != layout::KIOSK_UID {
        return Err(io::Error::other("still able to become root"));
    }
    sys::check(unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) })?;
    Ok(())
}
