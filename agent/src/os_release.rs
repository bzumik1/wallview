use std::fs;
use std::sync::OnceLock;

const PATHS: [&str; 2] = ["/etc/os-release", "/usr/lib/os-release"];
pub const UNKNOWN: &str = "unknown";

#[derive(Debug, Default, PartialEq)]
pub struct OsRelease {
    pub version: Option<String>,
    pub development: bool,
}

fn field(text: &str, name: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == name)
        .map(|(_, value)| value.trim().trim_matches(|quote| quote == '"' || quote == '\'').to_string())
        .filter(|value| !value.is_empty())
}

pub fn parse(text: &str) -> OsRelease {
    let version = if field(text, "ID").as_deref() == Some("wallview") { field(text, "VERSION_ID") } else { field(text, "WALLVIEW_VERSION") };
    OsRelease { version, development: field(text, "WALLVIEW_VARIANT").as_deref() == Some("dev") }
}

fn running() -> &'static OsRelease {
    static RUNNING: OnceLock<OsRelease> = OnceLock::new();
    RUNNING.get_or_init(|| PATHS.iter().find_map(|path| fs::read_to_string(path).ok()).map(|text| parse(&text)).unwrap_or_default())
}

pub fn version() -> Option<&'static str> {
    running().version.as_deref()
}

pub fn version_or_unknown() -> &'static str {
    version().unwrap_or(UNKNOWN)
}

pub fn development() -> bool {
    running().development
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_wallview_version_like_the_pre_install_handler() {
        let wallview = "NAME=\"WallView OS\"\nID=wallview\nID_LIKE=buildroot\nVERSION=\"2026.12.1.dev0\"\nVERSION_ID=2026.12.1.dev0\nWALLVIEW_VARIANT=dev\n";
        assert_eq!(parse(wallview), OsRelease { version: Some("2026.12.1.dev0".into()), development: true });
        let release = "ID=wallview\nVERSION_ID=\"2026.12.1\"\nWALLVIEW_VARIANT=release\n";
        assert_eq!(parse(release), OsRelease { version: Some("2026.12.1".into()), development: false });
        assert_eq!(parse("ID=buildroot\nVERSION_ID=2025.02\n").version, None);
        assert_eq!(parse("ID=buildroot\nVERSION_ID=2025.02\nWALLVIEW_VERSION=2026.11.0\n").version.as_deref(), Some("2026.11.0"));
        assert_eq!(parse("ID=wallview\nWALLVIEW_VERSION=2026.11.0\n").version, None);
        assert_eq!(parse("ID=wallview\nVERSION_ID=\n").version, None);
        assert_eq!(parse(""), OsRelease::default());
    }
}
