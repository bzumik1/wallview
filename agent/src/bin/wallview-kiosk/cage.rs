use std::fs::{self, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::{layout, sys};

const DISPLAY_LINK: &str = "/dev/dri/by-path/platform-display-subsystem-card";
const DISPLAY_DRIVER: &str = "rockchip-drm";
const RENDER_DRIVER: &str = "panfrost";
const DRM_IOCTL_SET_MASTER: libc::c_ulong = 0x641e;
const DRM_IOCTL_DROP_MASTER: libc::c_ulong = 0x641f;
const SPLASH: &str = "wallview-splash";
const SPLASH_SECONDS: u64 = 10;

pub struct Settings {
    pub binary: PathBuf,
    pub runtime_directory: PathBuf,
    pub card: Option<PathBuf>,
    pub environment: Vec<String>,
}

pub fn display_card() -> io::Result<PathBuf> {
    if let Ok(card) = fs::canonicalize(DISPLAY_LINK) {
        return Ok(card);
    }
    device_by_driver("card", DISPLAY_DRIVER)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no {DISPLAY_LINK} and no card driven by {DISPLAY_DRIVER}")))
}

pub fn render_node() -> io::Result<Option<PathBuf>> {
    device_by_driver("renderD", RENDER_DRIVER)
}

fn device_by_driver(prefix: &str, driver: &str) -> io::Result<Option<PathBuf>> {
    let mut names = fs::read_dir("/sys/class/drm")?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.strip_prefix(prefix).is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())))
        .collect::<Vec<_>>();
    names.sort();
    Ok(names.into_iter().find_map(|name| {
        let link = fs::read_link(Path::new("/sys/class/drm").join(&name).join("device/driver")).ok()?;
        (link.file_name()? == driver).then(|| Path::new("/dev/dri").join(name))
    }))
}

pub fn drop_splash(card: &Path, stop: impl Fn() -> bool) -> io::Result<()> {
    let device = OpenOptions::new().read(true).write(true).custom_flags(libc::O_CLOEXEC).open(card).map_err(|error| sys::context(error, card.display()))?;
    let splash = processes_named(SPLASH);
    for pid in &splash {
        unsafe { libc::kill(*pid, libc::SIGUSR1) };
    }
    let deadline = Instant::now() + Duration::from_secs(SPLASH_SECONDS);
    loop {
        if unsafe { libc::ioctl(device.as_raw_fd(), DRM_IOCTL_SET_MASTER as _, 0) } == 0 {
            unsafe { libc::ioctl(device.as_raw_fd(), DRM_IOCTL_DROP_MASTER as _, 0) };
            return Ok(());
        }
        if stop() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopping"));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{} is still held after {SPLASH_SECONDS} s", card.display())));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn processes_named(name: &str) -> Vec<libc::pid_t> {
    let Ok(entries) = fs::read_dir("/proc") else { return Vec::new() };
    entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok()?.parse::<libc::pid_t>().ok())
        .filter(|pid| fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|comm| comm.trim_end() == name))
        .collect()
}

pub fn prepare_runtime_directory(directory: &Path) -> io::Result<()> {
    match fs::symlink_metadata(directory) {
        Ok(status) if status.is_dir() && status.uid() == layout::COMPOSITOR_UID => {
            fs::remove_dir_all(directory)?;
        }
        Ok(_) => return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is not the compositor's directory", directory.display()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let path = sys::path(directory)?;
    sys::check(unsafe { libc::mkdir(path.as_ptr(), 0o750) })?;
    sys::check(unsafe { libc::chown(path.as_ptr(), layout::COMPOSITOR_UID, layout::WAYLAND_GID) })?;
    sys::check(unsafe { libc::chmod(path.as_ptr(), 0o750) }).map(drop)
}

pub fn spawn(settings: &Settings, ui: bool) -> io::Result<libc::pid_t> {
    let video = group_id(c"video")?;
    let parent = unsafe { libc::getpid() };
    let last_capability = fs::read_to_string("/proc/sys/kernel/cap_last_cap")?.trim().parse::<libc::c_ulong>().map_err(io::Error::other)?;
    let mut command = Command::new(&settings.binary);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &settings.runtime_directory)
        .env("XDG_RUNTIME_DIR", &settings.runtime_directory)
        .env("LIBSEAT_BACKEND", "seatd")
        .current_dir("/")
        .stdin(Stdio::null());
    command.envs(environment(settings, ui));
    unsafe {
        command.pre_exec(move || {
            for capability in 0..=last_capability {
                sys::check(libc::prctl(libc::PR_CAPBSET_DROP, capability, 0, 0, 0))?;
            }
            let groups = [layout::SEAT_GID, video];
            sys::check(libc::setgroups(groups.len(), groups.as_ptr()))?;
            sys::check(libc::setresgid(layout::WAYLAND_GID, layout::WAYLAND_GID, layout::WAYLAND_GID))?;
            sys::check(libc::setresuid(layout::COMPOSITOR_UID, layout::COMPOSITOR_UID, layout::COMPOSITOR_UID))?;
            sys::check(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0))?;
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            libc::umask(0o007);
            Ok(())
        });
    }
    let child = command.spawn().map_err(|error| sys::context(error, settings.binary.display()))?;
    Ok(child.id() as libc::pid_t)
}

pub fn environment(settings: &Settings, ui: bool) -> Vec<(String, String)> {
    let mut variables: Vec<(String, String)> = settings
        .environment
        .iter()
        .filter_map(|variable| variable.split_once('='))
        .filter(|(name, _)| *name != "CAGE_UI_UID")
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    if let Some(card) = &settings.card {
        variables.push(("WLR_DRM_DEVICES".into(), card.display().to_string()));
    }
    if ui {
        variables.push(("CAGE_UI_UID".into(), layout::UI_UID.to_string()));
    }
    variables
}

fn group_id(name: &std::ffi::CStr) -> io::Result<libc::gid_t> {
    let group = unsafe { libc::getgrnam(name.as_ptr()) };
    if group.is_null() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("no group {}", name.to_string_lossy())));
    }
    Ok(unsafe { (*group).gr_gid })
}

pub fn socket(settings: &Settings) -> PathBuf {
    settings.runtime_directory.join("wayland-0")
}

pub fn socket_ready(settings: &Settings) -> bool {
    fs::symlink_metadata(socket(settings)).is_ok_and(|status| {
        use std::os::unix::fs::FileTypeExt;
        status.file_type().is_socket() && status.uid() == layout::COMPOSITOR_UID
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_ui_uid_only_with_the_ui() {
        let settings = Settings {
            binary: "/usr/bin/cage".into(),
            runtime_directory: "/run/compositor".into(),
            card: Some("/dev/dri/card0".into()),
            environment: vec!["WLR_RENDERER=pixman".into(), "CAGE_UI_UID=1100".into(), "broken".into()],
        };
        assert_eq!(
            environment(&settings, false),
            [("WLR_RENDERER".to_string(), "pixman".to_string()), ("WLR_DRM_DEVICES".to_string(), "/dev/dri/card0".to_string())]
        );
        assert_eq!(
            environment(&settings, true),
            [
                ("WLR_RENDERER".to_string(), "pixman".to_string()),
                ("WLR_DRM_DEVICES".to_string(), "/dev/dri/card0".to_string()),
                ("CAGE_UI_UID".to_string(), "1104".to_string()),
            ]
        );
    }
}
