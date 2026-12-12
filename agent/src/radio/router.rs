use std::io;
use std::thread;
use std::time::Duration;

use super::link::{find, wait_for, Link};

const PROMPT_TIMEOUT: Duration = Duration::from_secs(2);
const VERSION_TIMEOUT: Duration = Duration::from_secs(2);
const REBOOT_TIMEOUT: Duration = Duration::from_secs(5);
const VERSION_START: &[u8] = b"stack ver. [";

fn version_in(text: &[u8]) -> Option<String> {
    let start = find(text, VERSION_START)? + VERSION_START.len();
    let length = find(&text[start..], b"]\r\n")?;
    Some(String::from_utf8_lossy(&text[start..start + length]).into_owned())
}

fn prompt(link: &mut dyn Link) -> io::Result<bool> {
    link.discard_input();
    thread::sleep(Duration::from_millis(500));
    link.send(b"\r\n")?;
    let mut received = Vec::new();
    wait_for(link, &mut received, PROMPT_TIMEOUT, |text| text.contains(&b'>'))
}

pub fn probe(link: &mut dyn Link) -> io::Result<Option<String>> {
    if !prompt(link)? {
        return Ok(None);
    }
    link.send(b"version\r\n")?;
    let mut received = Vec::new();
    wait_for(link, &mut received, VERSION_TIMEOUT, |text| version_in(text).is_some())?;
    Ok(version_in(&received))
}

pub fn enter_bootloader(link: &mut dyn Link) -> io::Result<bool> {
    if !prompt(link)? {
        return Ok(false);
    }
    link.send(b"bootloader reboot\r\n")?;
    let mut received = Vec::new();
    wait_for(link, &mut received, REBOOT_TIMEOUT, |text| find(text, b"Gecko Bootloader").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_read_from_the_cli_answer() {
        assert_eq!(version_in(b"version\r\nstack ver. [9.1.1.2 GA]\r\nzigbee_router>"), Some("9.1.1.2 GA".into()));
        assert_eq!(version_in(b"stack ver. [9.1"), None);
    }
}
