use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::gbl;

const DIRECTORY: &str = "/usr/share/wallview/radio";
const DIRECTORY_ENV: &str = "WALLVIEW_RADIO_IMAGES";
const CHECKSUMS: &str = "SHA256SUMS";
const BAUD_RATE: u64 = 115_200;

mod pins {
    include!(concat!(env!("OUT_DIR"), "/radio_pins.rs"));
}

#[cfg(test)]
thread_local! {
    static TEST_PINS: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Firmware {
    ZigbeeNcp,
    ZigbeeRouter,
    OpenThreadRcp,
}

impl Firmware {
    pub fn from_metadata(name: &str) -> Option<Firmware> {
        match name {
            "zigbee_ncp" => Some(Firmware::ZigbeeNcp),
            "zigbee_router" => Some(Firmware::ZigbeeRouter),
            #[cfg(feature = "radio-test-pins")]
            "zigbee_router_guard_report" => Some(Firmware::ZigbeeRouter),
            "openthread_rcp" => Some(Firmware::OpenThreadRcp),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Firmware::ZigbeeNcp => "zigbee_ncp",
            Firmware::ZigbeeRouter => "zigbee_router",
            Firmware::OpenThreadRcp => "openthread_rcp",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Firmware::ZigbeeNcp => "Zigbee coordinator (EmberZNet NCP)",
            Firmware::ZigbeeRouter => "Zigbee router",
            Firmware::OpenThreadRcp => "Thread (OpenThread RCP)",
        }
    }

    fn version_key(self) -> &'static str {
        match self {
            Firmware::ZigbeeNcp => "ezsp_version",
            Firmware::ZigbeeRouter => "sdk_version",
            Firmware::OpenThreadRcp => "ot_rcp_version",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub firmware: Firmware,
    pub version: String,
    pub path: PathBuf,
    pub sha256: String,
}

pub fn directory() -> PathBuf {
    PathBuf::from(std::env::var(DIRECTORY_ENV).unwrap_or_else(|_| DIRECTORY.to_string()))
}

pub fn sha256(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn listed(pins: &[(&str, Option<&str>)], sum: &str, name: &str) -> bool {
    pins.iter().any(|(pin, file)| *pin == sum && file.is_none_or(|file| file == name))
}

#[cfg(test)]
fn pinned_by_test(sum: &str, name: &str) -> bool {
    TEST_PINS.with(|pins| pins.borrow().iter().any(|(pin, file)| pin == sum && file == name))
}

#[cfg(not(test))]
fn pinned_by_test(_sum: &str, _name: &str) -> bool {
    false
}

fn is_pinned(sum: &str, name: &str) -> bool {
    listed(pins::PACKAGE_PINS, sum, name) || listed(pins::EXTRA_PINS, sum, name) || pinned_by_test(sum, name)
}

pub fn carries_test_pins() -> bool {
    !pins::EXTRA_PINS.is_empty()
}

pub fn test_pins() -> Vec<String> {
    pins::EXTRA_PINS.iter().map(|(sum, name)| format!("{sum}  {}", name.unwrap_or("*"))).collect()
}

fn describe(data: &[u8]) -> Result<(Firmware, String), String> {
    let image = gbl::validate(data)?;
    let metadata = image.metadata.ok_or("the image has no metadata tag")?;
    let name = metadata["fw_type"].as_str().ok_or("the metadata names no firmware type")?;
    let firmware = Firmware::from_metadata(name).ok_or_else(|| format!("unknown firmware type {name}"))?;
    if metadata["baudrate"].as_u64() != Some(BAUD_RATE) {
        return Err(format!("the image does not run at {BAUD_RATE} baud"));
    }
    let version = metadata[firmware.version_key()].as_str().ok_or("the metadata has no version")?;
    Ok((firmware, version.to_string()))
}

fn checksum_line(line: &str) -> Option<(String, String)> {
    let (sum, name) = line.split_once(char::is_whitespace)?;
    let name = name.trim_start().trim_start_matches('*');
    let valid_sum = sum.len() == 64 && sum.bytes().all(|byte| byte.is_ascii_hexdigit());
    let valid_name = !name.is_empty() && !name.contains('/') && name.ends_with(".gbl");
    (valid_sum && valid_name).then(|| (sum.to_ascii_lowercase(), name.to_string()))
}

pub fn load(directory: &Path) -> (Vec<Image>, Vec<String>) {
    let mut images: Vec<Image> = Vec::new();
    let mut problems = Vec::new();
    let mut duplicated: Vec<Firmware> = Vec::new();
    let Ok(list) = fs::read_to_string(directory.join(CHECKSUMS)) else {
        return (images, problems);
    };
    for line in list.lines().filter(|line| !line.trim().is_empty()) {
        let Some((sum, name)) = checksum_line(line) else {
            problems.push(format!("{CHECKSUMS}: cannot read the line {line:?}"));
            continue;
        };
        if !is_pinned(&sum, &name) {
            problems.push(format!("{name}: not pinned in the package's hash file, so neither offered nor flashed"));
            continue;
        }
        let path = directory.join(&name);
        let checked = fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(|data| if sha256(&data) == sum { describe(&data) } else { Err("the SHA-256 does not match".into()) });
        match checked {
            Ok((firmware, _)) if duplicated.contains(&firmware) => {
                problems.push(format!("{name}: more than one {} image, none is used", firmware.id()));
            }
            Ok((firmware, _)) if images.iter().any(|image| image.firmware == firmware) => {
                images.retain(|image| image.firmware != firmware);
                duplicated.push(firmware);
                problems.push(format!("{name}: more than one {} image, none is used", firmware.id()));
            }
            Ok((firmware, version)) => images.push(Image { firmware, version, path, sha256: sum }),
            Err(error) => problems.push(format!("{name}: {error}")),
        }
    }
    (images, problems)
}

impl Image {
    pub fn file_name(&self) -> String {
        self.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn read(&self) -> Result<Vec<u8>, String> {
        let data = fs::read(&self.path).map_err(|error| format!("{}: {error}", self.path.display()))?;
        let actual = sha256(&data);
        if actual != self.sha256 {
            return Err(format!("{}: the SHA-256 changed since the agent started", self.path.display()));
        }
        if !is_pinned(&actual, &self.file_name()) {
            return Err(format!("{}: the SHA-256 is not pinned in the package's hash file", self.path.display()));
        }
        let (firmware, _) = describe(&data)?;
        if firmware != self.firmware {
            return Err(format!("{}: the firmware type changed", self.path.display()));
        }
        Ok(data)
    }
}

pub fn numbers(version: &str) -> Vec<u32> {
    let tail = version.rsplit('/').next().unwrap_or(version);
    let leading: String = tail.chars().take_while(|character| character.is_ascii_digit() || *character == '.').collect();
    leading.split('.').map_while(|part| part.parse().ok()).collect()
}

pub fn is_newer(candidate: &str, running: &str) -> bool {
    let (candidate, running) = (numbers(candidate), numbers(running));
    let length = candidate.len().min(running.len());
    length > 0 && candidate[..length] > running[..length]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::gbl::tests::image;

    fn temporary(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-radio-images-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn pin(data: &[u8], name: &str) {
        TEST_PINS.with(|pins| pins.borrow_mut().push((sha256(data), name.to_string())));
    }

    fn add_unpinned(directory: &Path, name: &str, data: &[u8], sums: &mut String) {
        fs::write(directory.join(name), data).unwrap();
        sums.push_str(&format!("{}  {name}\n", sha256(data)));
    }

    fn add(directory: &Path, name: &str, data: &[u8], sums: &mut String) {
        pin(data, name);
        add_unpinned(directory, name, data, sums);
    }

    #[test]
    fn images_are_catalogued_from_their_metadata() {
        let directory = temporary("good");
        let mut sums = String::new();
        add(&directory, "ncp.gbl", &image(r#"{"metadata_version":2,"fw_type":"zigbee_ncp","ezsp_version":"9.1.1.2","baudrate":115200}"#, 512), &mut sums);
        add(
            &directory,
            "rcp.gbl",
            &image(r#"{"metadata_version":2,"fw_type":"openthread_rcp","ot_rcp_version":"SL-OPENTHREAD/3.1.1.0_GitHub-abc","baudrate":115200}"#, 512),
            &mut sums,
        );
        fs::write(directory.join(CHECKSUMS), sums).unwrap();
        let (images, problems) = load(&directory);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].firmware, Firmware::ZigbeeNcp);
        assert_eq!(images[0].version, "9.1.1.2");
        assert_eq!(images[1].firmware, Firmware::OpenThreadRcp);
        assert!(images[1].read().is_ok());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_guard_report_image_is_known_only_to_a_test_pins_build() {
        let report = image(r#"{"fw_type":"zigbee_router_guard_report","sdk_version":"2026.6.1","baudrate":115200}"#, 512);
        let described = describe(&report);
        if cfg!(feature = "radio-test-pins") {
            assert_eq!(described, Ok((Firmware::ZigbeeRouter, "2026.6.1".to_string())));
        } else {
            assert_eq!(described, Err("unknown firmware type zigbee_router_guard_report".to_string()));
        }
        let router = image(r#"{"fw_type":"zigbee_router","sdk_version":"2026.6.1","baudrate":115200}"#, 512);
        assert_eq!(describe(&router), Ok((Firmware::ZigbeeRouter, "2026.6.1".to_string())));
    }

    #[test]
    fn two_images_of_one_firmware_type_are_both_dropped() {
        let directory = temporary("twice");
        let mut sums = String::new();
        add(&directory, "ncp-a.gbl", &image(r#"{"fw_type":"zigbee_ncp","ezsp_version":"9.1.1.2","baudrate":115200}"#, 512), &mut sums);
        add(&directory, "rcp.gbl", &image(r#"{"fw_type":"openthread_rcp","ot_rcp_version":"SL-OPENTHREAD/3.1.1.0_GitHub-abc","baudrate":115200}"#, 512), &mut sums);
        add(&directory, "ncp-b.gbl", &image(r#"{"fw_type":"zigbee_ncp","ezsp_version":"9.1.1.3","baudrate":115200}"#, 512), &mut sums);
        add(&directory, "ncp-c.gbl", &image(r#"{"fw_type":"zigbee_ncp","ezsp_version":"9.1.1.4","baudrate":115200}"#, 512), &mut sums);
        fs::write(directory.join(CHECKSUMS), sums).unwrap();
        let (images, problems) = load(&directory);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].firmware, Firmware::OpenThreadRcp);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().all(|problem| problem.contains("more than one zigbee_ncp image")));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn wrong_checksums_baud_rates_and_names_are_refused() {
        let directory = temporary("bad");
        let ncp = image(r#"{"fw_type":"zigbee_ncp","ezsp_version":"9.1.1.2","baudrate":460800}"#, 512);
        fs::write(directory.join("fast.gbl"), &ncp).unwrap();
        fs::write(directory.join("other.gbl"), &ncp).unwrap();
        pin(&ncp, "fast.gbl");
        TEST_PINS.with(|pins| pins.borrow_mut().push(("0".repeat(64), "other.gbl".to_string())));
        let sums = format!("{}  fast.gbl\n{}  other.gbl\n{}  ../escape.gbl\nnot a line\n", sha256(&ncp), "0".repeat(64), sha256(&ncp));
        fs::write(directory.join(CHECKSUMS), sums).unwrap();
        let (images, problems) = load(&directory);
        assert!(images.is_empty());
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(problems[0].contains("115200"));
        assert!(problems[1].contains("SHA-256"));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_changed_file_is_refused_before_flashing() {
        let directory = temporary("changed");
        let mut sums = String::new();
        add(&directory, "ncp.gbl", &image(r#"{"fw_type":"zigbee_ncp","ezsp_version":"9.1.1.2","baudrate":115200}"#, 512), &mut sums);
        fs::write(directory.join(CHECKSUMS), sums).unwrap();
        let (images, _) = load(&directory);
        fs::write(directory.join("ncp.gbl"), b"changed").unwrap();
        assert!(images[0].read().unwrap_err().contains("SHA-256"));
        fs::remove_dir_all(directory).unwrap();
    }

    const NCP: &str = r#"{"fw_type":"zigbee_ncp","ezsp_version":"9.1.1.2","baudrate":115200}"#;

    #[test]
    fn an_unpinned_image_is_neither_offered_nor_read() {
        let directory = temporary("unpinned");
        let mut sums = String::new();
        add_unpinned(&directory, "ncp.gbl", &image(NCP, 512), &mut sums);
        fs::write(directory.join(CHECKSUMS), sums).unwrap();
        let (images, problems) = load(&directory);
        assert!(images.is_empty());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("ncp.gbl: not pinned"), "{problems:?}");
        let data = fs::read(directory.join("ncp.gbl")).unwrap();
        let loaded = Image { firmware: Firmware::ZigbeeNcp, version: "9.1.1.2".into(), path: directory.join("ncp.gbl"), sha256: sha256(&data) };
        assert!(loaded.read().unwrap_err().contains("not pinned"));
        pin(&data, "ncp.gbl");
        assert!(loaded.read().is_ok());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_pinned_name_with_another_image_is_refused() {
        let directory = temporary("other-sha");
        let pinned = image(NCP, 512);
        pin(&pinned, "ncp.gbl");
        let mut sums = String::new();
        add_unpinned(&directory, "ncp.gbl", &image(NCP, 1024), &mut sums);
        fs::write(directory.join(CHECKSUMS), sums).unwrap();
        let (images, problems) = load(&directory);
        assert!(images.is_empty());
        assert!(problems[0].contains("not pinned"), "{problems:?}");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_pin_belongs_to_its_file_name() {
        let directory = temporary("other-name");
        let data = image(NCP, 512);
        pin(&data, "ncp.gbl");
        let mut sums = String::new();
        add_unpinned(&directory, "renamed.gbl", &data, &mut sums);
        fs::write(directory.join(CHECKSUMS), sums).unwrap();
        let (images, problems) = load(&directory);
        assert!(images.is_empty());
        assert!(problems[0].contains("not pinned"), "{problems:?}");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_file_and_sums_changed_together_are_refused() {
        let directory = temporary("both-changed");
        let mut sums = String::new();
        add(&directory, "ncp.gbl", &image(NCP, 512), &mut sums);
        fs::write(directory.join(CHECKSUMS), sums).unwrap();
        let (images, _) = load(&directory);
        assert_eq!(images.len(), 1);
        let replacement = image(NCP, 2048);
        fs::write(directory.join("ncp.gbl"), &replacement).unwrap();
        fs::write(directory.join(CHECKSUMS), format!("{}  ncp.gbl\n", sha256(&replacement))).unwrap();
        let (images, problems) = load(&directory);
        assert!(images.is_empty());
        assert!(problems[0].contains("not pinned"), "{problems:?}");
        let forced = Image { firmware: Firmware::ZigbeeNcp, version: String::new(), path: directory.join("ncp.gbl"), sha256: sha256(&replacement) };
        assert!(forced.read().unwrap_err().contains("not pinned"));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_package_pins_are_the_hash_file_lines() {
        assert!(!pins::PACKAGE_PINS.is_empty());
        assert!(pins::PACKAGE_PINS.iter().all(|(sum, name)| sum.len() == 64 && name.is_some_and(|name| name.ends_with(".gbl"))));
        assert!(!carries_test_pins() || cfg!(feature = "radio-test-pins"));
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("9.1.1.2", "8.0.2.0"));
        assert!(is_newer("9.1.1.10", "9.1.1.2"));
        assert!(!is_newer("9.1.1.2", "9.1.1.2"));
        assert!(!is_newer("6.10.1.0", "9.1.1.2"));
        assert!(is_newer("SL-OPENTHREAD/3.1.2.0_GitHub-abc", "SL-OPENTHREAD/3.1.1.0_GitHub-abc; EFR32; Nov 30 2026"));
        assert!(!is_newer("", "9.1.1.2"));
        assert!(!is_newer("9.1.1.2", ""));
    }

    #[test]
    fn a_part_that_only_one_version_states_is_not_compared() {
        assert!(!is_newer("9.1.1.2", "9.1.1"));
        assert!(!is_newer("9.1.1.9", "9.1.1"));
        assert!(is_newer("9.1.2.0", "9.1.1"));
        assert!(is_newer("9.1.1.2", "8.0.2"));
        assert!(!is_newer("9.1.1", "9.1.1.2"));
        assert!(is_newer("9.1.1", "9.1.0.5"));
        assert!(!is_newer("SL-OPENTHREAD/3.1.2.0.1_GitHub-abc", "SL-OPENTHREAD/3.1.2.0_GitHub-abc; EFR32; Nov 30 2026"));
    }
}
