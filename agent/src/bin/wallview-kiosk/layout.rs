pub const KIOSK_UID: libc::uid_t = 1100;
pub const KIOSK_GID: libc::gid_t = 1100;
pub const WAYLAND_GID: libc::gid_t = 1101;
pub const COMPOSITOR_UID: libc::uid_t = 1102;
pub const SEAT_GID: libc::gid_t = 1103;
pub const UI_UID: libc::uid_t = 1104;
pub const UI_GID: libc::gid_t = 1104;

pub const CHROMIUM: &str = "/usr/lib/chromium/chromium";
pub const INSTALLED_VERSION: &str = "/usr/share/wallview/chromium-version";
pub const PROFILE: &str = "/home";
pub const RUNTIME_DIRECTORY: &str = "/run/user/1100";
pub const WAYLAND_SOCKET: &str = "/run/wayland-0";
pub const PRELOAD: &str = "/run/wallview-preload.so";
pub const DISK_CACHE: &str = "/tmp/cache";
pub const DISK_CACHE_BYTES: u64 = 64 << 20;
pub const MAX_TASKS: libc::rlim_t = 1024;
pub const POLICY_DIRECTORY: &str = "/etc/chromium/policies/managed";

pub const DEV_SIZE: &str = "64k";
pub const SHM_SIZE: &str = "512m";
pub const TMP_SIZE: &str = "160m";
pub const RUN_SIZE: &str = "1m";
pub const RUNTIME_SIZE: &str = "16m";
pub const ETC_CHROMIUM_SIZE: &str = "1m";
