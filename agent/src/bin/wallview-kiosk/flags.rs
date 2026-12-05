use crate::layout;
use crate::url::DashboardUrl;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Display {
    Wayland,
    Headless,
}

const ENABLE: &str = "--enable-features=";
const DISABLE: &str = "--disable-features=";

const COMMON: &[&str] = &[
    "--remote-debugging-pipe",
    "--no-first-run",
    "--noerrdialogs",
    "--no-default-browser-check",
    "--password-store=basic",
    "--hide-crash-restore-bubble",
    "--disable-hang-monitor",
    "--disable-breakpad",
    "--disable-pinch",
    "--pull-to-refresh=0",
    "--disable-features=OverscrollHistoryNavigation,TouchDragAndDrop",
    "--enable-features=OverlayScrollbar:mode/overlay",
    "--enable-gpu-rasterization",
    "--ignore-gpu-blocklist",
    "--gpu-sandbox-failures-fatal=yes",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-field-trial-config",
];

pub fn arguments(display: Display, url: &DashboardUrl, extra: &[String]) -> Vec<String> {
    let mut arguments = Vec::new();
    if display == Display::Wayland {
        arguments.extend(["--ozone-platform=wayland".to_string(), "--kiosk".to_string(), format!("--app={}", url.as_str())]);
    } else {
        arguments.push("--headless".to_string());
    }
    arguments.push(format!("--user-data-dir={}", layout::PROFILE));
    arguments.push(format!("--disk-cache-dir={}", layout::DISK_CACHE));
    arguments.push(format!("--disk-cache-size={}", layout::DISK_CACHE_BYTES));
    arguments.extend(COMMON.iter().map(|flag| flag.to_string()));
    arguments.extend(extra.iter().cloned());
    let mut arguments = merge_features(arguments);
    if display == Display::Headless {
        arguments.push(url.as_str().to_string());
    }
    arguments
}

fn merge_features(arguments: Vec<String>) -> Vec<String> {
    let mut features: Vec<(String, bool, String)> = Vec::new();
    let mut others = Vec::new();
    for argument in arguments {
        let (enabled, list) = if let Some(list) = argument.strip_prefix(ENABLE) {
            (true, list)
        } else if let Some(list) = argument.strip_prefix(DISABLE) {
            (false, list)
        } else {
            others.push(argument);
            continue;
        };
        for feature in list.split(',').filter(|feature| !feature.is_empty()) {
            let name = feature.split([':', '<']).next().unwrap_or(feature).to_string();
            features.retain(|(known, _, _)| *known != name);
            features.push((name, enabled, feature.to_string()));
        }
    }
    for (prefix, enabled) in [(ENABLE, true), (DISABLE, false)] {
        let list: Vec<&str> = features.iter().filter(|(_, on, _)| *on == enabled).map(|(_, _, feature)| feature.as_str()).collect();
        if !list.is_empty() {
            others.push(format!("{prefix}{}", list.join(",")));
        }
    }
    others
}

pub fn environment(display: Display, language: Option<&str>, preload: bool) -> Vec<String> {
    let mut environment = vec![
        format!("HOME={}", layout::PROFILE),
        "PATH=/usr/bin:/bin".to_string(),
        "LANG=C.UTF-8".to_string(),
        "DBUS_SESSION_BUS_ADDRESS=disabled:".to_string(),
        format!("XDG_RUNTIME_DIR={}", layout::RUNTIME_DIRECTORY),
        "MESA_SHADER_CACHE_DISABLE=true".to_string(),
    ];
    if preload {
        environment.push(format!("LD_PRELOAD={}", layout::PRELOAD));
    }
    if let Some(language) = language.filter(|language| valid_language(language)) {
        environment.push(format!("LANGUAGE={language}"));
    }
    if display == Display::Wayland {
        environment.push(format!("WAYLAND_DISPLAY={}", layout::WAYLAND_SOCKET));
    }
    environment
}

fn valid_language(language: &str) -> bool {
    !language.is_empty()
        && language.len() <= 64
        && language.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url() -> DashboardUrl {
        DashboardUrl::parse("https://ha.example:8123/wallview/0").unwrap()
    }

    #[test]
    fn builds_the_kiosk_command_line() {
        let arguments = arguments(Display::Wayland, &url(), &[]);
        assert_eq!(&arguments[..3], ["--ozone-platform=wayland", "--kiosk", "--app=https://ha.example:8123/wallview/0"]);
        for flag in ["--user-data-dir=/home", "--disk-cache-dir=/tmp/cache", "--remote-debugging-pipe", "--gpu-sandbox-failures-fatal=yes"] {
            assert!(arguments.iter().any(|argument| argument == flag), "{flag}");
        }
        for forbidden in ["--no-sandbox", "--disable-web-security", "--allow-file-access-from-files", "--disable-gpu-sandbox"] {
            assert!(!arguments.iter().any(|argument| argument.starts_with(forbidden)), "{forbidden}");
        }
        assert_eq!(arguments.iter().filter(|argument| argument.starts_with(ENABLE)).count(), 1);
        assert_eq!(arguments.iter().filter(|argument| argument.starts_with(DISABLE)).count(), 1);
        assert!(arguments.contains(&"--enable-features=OverlayScrollbar:mode/overlay".to_string()));
        assert!(arguments.contains(&"--disable-features=OverscrollHistoryNavigation,TouchDragAndDrop".to_string()));
    }

    #[test]
    fn headless_takes_the_url_last_and_no_wayland() {
        let arguments = arguments(Display::Headless, &url(), &[]);
        assert_eq!(arguments[0], "--headless");
        assert_eq!(arguments.last().unwrap(), "https://ha.example:8123/wallview/0");
        assert!(!arguments.iter().any(|argument| argument.starts_with("--ozone") || argument.starts_with("--app")));
    }

    #[test]
    fn merges_development_features_into_one_flag_each() {
        let extra = [
            "--enable-features=TouchDragAndDrop,Vulkan".to_string(),
            "--disable-features=OverlayScrollbar".to_string(),
            "--disable-gpu-sandbox".to_string(),
        ];
        let arguments = arguments(Display::Wayland, &url(), &extra);
        assert!(arguments.contains(&"--enable-features=TouchDragAndDrop,Vulkan".to_string()));
        assert!(arguments.contains(&"--disable-features=OverscrollHistoryNavigation,OverlayScrollbar".to_string()));
        assert!(arguments.contains(&"--disable-gpu-sandbox".to_string()));
    }

    #[test]
    fn sets_the_environment_without_untrusted_language_text() {
        let environment = environment(Display::Wayland, Some("cs"), true);
        assert!(environment.contains(&"LANGUAGE=cs".to_string()));
        assert!(environment.contains(&"MESA_SHADER_CACHE_DISABLE=true".to_string()));
        assert!(environment.contains(&"LD_PRELOAD=/run/wallview-preload.so".to_string()));
        assert!(environment.contains(&"WAYLAND_DISPLAY=/run/wayland-0".to_string()));
        assert!(environment.contains(&"DBUS_SESSION_BUS_ADDRESS=disabled:".to_string()));
        let headless = super::environment(Display::Headless, Some("cs;rm -rf"), false);
        assert!(!headless.iter().any(|variable| variable.starts_with("LANGUAGE=") || variable.starts_with("WAYLAND_DISPLAY=") || variable.starts_with("LD_PRELOAD=")));
    }
}
