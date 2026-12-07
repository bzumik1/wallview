mod agent;
#[path = "../../browser_allowed.rs"]
mod browser_allowed;
mod cage;
mod devtools;
mod flags;
mod freezer;
mod ladder;
mod layout;
mod monitor;
mod namespace;
mod policies;
mod profile;
mod supervisor;
mod sys;
mod ui;
mod url;

use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;

use flags::Display;
use namespace::{DevTools, Launch};
use url::DashboardUrl;

const USAGE: &str = "usage: wallview-kiosk launch --tree DIR --profile DIR --url URL (--headless | --wayland SOCKET) \
[--render-node PATH] [--resolv FILE] [--policies FILE] [--language LANGUAGE] [--fresh] [--extra ARGUMENT]...
Chromium reads DevTools commands from file descriptor 3 and writes to file descriptor 4.
       wallview-kiosk run [--run DIR] [--data DIR] [--userdata DIR] [--os-release FILE] [--resolv FILE] [--policies FILE]
[--tree DIR] [--render-node PATH] [--cage BINARY] [--cage-runtime DIR] [--cage-env NAME=VALUE]... [--ui BINARY] [--ui-fonts DIR]
[--event BINARY] [--no-display]
[--agent-socket PATH] [--meminfo FILE] [--builtin-wifi FILE] [--preload FILE]
Exits with 3 when Chromium is not available for this boot.
       wallview-kiosk allow-browser [--data DIR] [--os-release FILE] [--builtin-wifi FILE]
Development images only: writes browser-allowed for the current Wi-Fi configuration.";

struct Options {
    tree: Option<PathBuf>,
    profile: Option<PathBuf>,
    url: Option<String>,
    display: Option<Display>,
    wayland_socket: Option<PathBuf>,
    render_node: Option<PathBuf>,
    resolv_conf: PathBuf,
    policies: PathBuf,
    language: Option<String>,
    fresh: bool,
    extra: Vec<String>,
}

fn parse_run(mut arguments: impl Iterator<Item = String>) -> Result<supervisor::Paths, String> {
    let mut paths = supervisor::Paths {
        run: PathBuf::from("/run/wallview"),
        data: PathBuf::from("/data/wallview"),
        userdata: PathBuf::from("/userdata"),
        os_release: PathBuf::from("/etc/os-release"),
        resolv_conf: PathBuf::from("/etc/resolv.conf"),
        policies: PathBuf::from(policies::STATIC_POLICIES),
        tree: None,
        render_node: None,
        cage: cage::Settings { binary: PathBuf::from("/usr/bin/cage"), runtime_directory: PathBuf::from("/run/compositor"), card: None, environment: Vec::new() },
        ui: ui::Settings {
            binary: PathBuf::from("/usr/bin/wallview-ui"),
            fonts: PathBuf::from("/usr/share/wallview/ui/fonts"),
            socket: PathBuf::new(),
            directory: PathBuf::new(),
        },
        event: PathBuf::from("/usr/sbin/wallview-event"),
        display: true,
        agent_socket: PathBuf::from("/run/wallview/agent/agent.sock"),
        meminfo: PathBuf::from("/proc/meminfo"),
        builtin_wifi: PathBuf::from(browser_allowed::BUILTIN_WIFI),
        preload: PathBuf::from(supervisor::PRELOAD),
    };
    while let Some(option) = arguments.next() {
        let mut value = || arguments.next().ok_or_else(|| format!("{option} needs a value"));
        match option.as_str() {
            "--run" => paths.run = value()?.into(),
            "--data" => paths.data = value()?.into(),
            "--userdata" => paths.userdata = value()?.into(),
            "--os-release" => paths.os_release = value()?.into(),
            "--resolv" => paths.resolv_conf = value()?.into(),
            "--policies" => paths.policies = value()?.into(),
            "--tree" => paths.tree = Some(value()?.into()),
            "--render-node" => paths.render_node = Some(value()?.into()),
            "--cage" => paths.cage.binary = value()?.into(),
            "--cage-runtime" => paths.cage.runtime_directory = value()?.into(),
            "--cage-env" => paths.cage.environment.push(value()?),
            "--ui" => paths.ui.binary = value()?.into(),
            "--ui-fonts" => paths.ui.fonts = value()?.into(),
            "--event" => paths.event = value()?.into(),
            "--no-display" => paths.display = false,
            "--agent-socket" => paths.agent_socket = value()?.into(),
            "--meminfo" => paths.meminfo = value()?.into(),
            "--builtin-wifi" => paths.builtin_wifi = value()?.into(),
            "--preload" => paths.preload = value()?.into(),
            _ => return Err(format!("unknown option {option}\n{USAGE}")),
        }
    }
    paths.ui.socket = paths.run.join("ui.sock");
    paths.ui.directory = paths.run.join("ui");
    Ok(paths)
}

fn allow_browser(mut arguments: impl Iterator<Item = String>) -> Result<i32, String> {
    let mut data = PathBuf::from("/data/wallview");
    let mut os_release = PathBuf::from("/etc/os-release");
    let mut builtin_wifi = PathBuf::from(browser_allowed::BUILTIN_WIFI);
    while let Some(option) = arguments.next() {
        let mut value = || arguments.next().ok_or_else(|| format!("{option} needs a value"));
        match option.as_str() {
            "--data" => data = value()?.into(),
            "--os-release" => os_release = value()?.into(),
            "--builtin-wifi" => builtin_wifi = value()?.into(),
            _ => return Err(format!("unknown option {option}\n{USAGE}")),
        }
    }
    if !supervisor::development(&os_release) {
        return Err("allow-browser is only for development images".into());
    }
    let url = std::fs::read_to_string(data.join("url")).unwrap_or_default();
    if url.trim().is_empty() {
        return Err(format!("no dashboard URL in {}", data.join("url").display()));
    }
    let grant = browser_allowed::Grant { url_known: true, network_trusted: true, wifi: browser_allowed::current_wifi_hash(&data, &builtin_wifi) };
    browser_allowed::write(&data, &grant).map_err(|error| format!("{}: {error}", data.join(browser_allowed::FILE_NAME).display()))?;
    println!("wallview-kiosk: {} written for the current Wi-Fi configuration", data.join(browser_allowed::FILE_NAME).display());
    Ok(0)
}

fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        tree: None,
        profile: None,
        url: None,
        display: None,
        wayland_socket: None,
        render_node: None,
        resolv_conf: PathBuf::from("/etc/resolv.conf"),
        policies: PathBuf::from(policies::STATIC_POLICIES),
        language: None,
        fresh: false,
        extra: Vec::new(),
    };
    while let Some(option) = arguments.next() {
        let mut value = || arguments.next().ok_or_else(|| format!("{option} needs a value"));
        match option.as_str() {
            "--tree" => options.tree = Some(value()?.into()),
            "--profile" => options.profile = Some(value()?.into()),
            "--url" => options.url = Some(value()?),
            "--headless" => options.display = Some(Display::Headless),
            "--wayland" => {
                options.wayland_socket = Some(value()?.into());
                options.display = Some(Display::Wayland);
            }
            "--render-node" => options.render_node = Some(value()?.into()),
            "--resolv" => options.resolv_conf = value()?.into(),
            "--policies" => options.policies = value()?.into(),
            "--language" => options.language = Some(value()?),
            "--fresh" => options.fresh = true,
            "--extra" => options.extra.push(value()?),
            _ => return Err(format!("unknown option {option}\n{USAGE}")),
        }
    }
    Ok(options)
}

fn inherited(fd: RawFd) -> Result<OwnedFd, String> {
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return Err(format!("file descriptor {fd} is not open\n{USAGE}"));
    }
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn launch(options: Options) -> Result<i32, String> {
    let missing = |name: &str| format!("{name} is missing\n{USAGE}");
    let url = DashboardUrl::parse(&options.url.ok_or_else(|| missing("--url"))?).map_err(|reason| format!("the dashboard URL {reason}"))?;
    let display = options.display.ok_or_else(|| missing("--headless or --wayland"))?;
    let static_policies = std::fs::read(&options.policies).map_err(|error| format!("{}: {error}", options.policies.display()))?;
    let launch = Launch {
        tree: options.tree.ok_or_else(|| missing("--tree"))?,
        profile: options.profile.ok_or_else(|| missing("--profile"))?,
        wayland_socket: options.wayland_socket,
        render_node: options.render_node,
        preload: None,
        resolv_conf: options.resolv_conf,
        policies: policies::files(&static_policies, &url)?,
        arguments: flags::arguments(display, &url, &options.extra),
        environment: flags::environment(display, options.language.as_deref(), false),
        devtools: DevTools { commands: inherited(3)?, events: inherited(4)? },
        fresh_profile: options.fresh,
        cgroup: None,
    };
    let pid = namespace::spawn(launch).map_err(|error| error.to_string())?;
    let mut status = 0;
    while unsafe { libc::waitpid(pid, &mut status, 0) } < 0 {
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Err(format!("waiting for the namespace: {}", std::io::Error::last_os_error()));
        }
    }
    Ok(if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { 128 + libc::WTERMSIG(status) })
}

fn main() {
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("wallview-kiosk: runs as root");
        std::process::exit(2);
    }
    let mut arguments = std::env::args().skip(1);
    let result = match arguments.next().as_deref() {
        Some("launch") => parse(arguments).and_then(launch),
        Some("run") => parse_run(arguments).and_then(supervisor::run),
        Some("allow-browser") => allow_browser(arguments),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(code) => std::process::exit(code),
        Err(message) => {
            eprintln!("wallview-kiosk: {message}");
            std::process::exit(2);
        }
    }
}
