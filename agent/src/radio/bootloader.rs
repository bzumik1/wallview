use std::io;
use std::time::{Duration, Instant};

use super::link::{find, wait_for, Link};

const SOH: u8 = 0x01;
const EOT: u8 = 0x04;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;
const READY: u8 = b'C';
pub const BLOCK: usize = 128;
const MENU_TIMEOUT: Duration = Duration::from_secs(2);
const READY_TIMEOUT: Duration = Duration::from_secs(5);
const BLOCK_TIMEOUT: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(2) };
const SETTLE: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_millis(1500) };
const QUIET: Duration = if cfg!(test) { Duration::from_millis(30) } else { Duration::from_millis(300) };
const POLL: Duration = Duration::from_millis(100);
const BLOCK_RETRIES: usize = 3;
const STATUS_TIMEOUT: Duration = Duration::from_secs(3);
const RUN_TIMEOUT: Duration = Duration::from_secs(2);
const MENU_RETURN: Duration = Duration::from_secs(15);
const CANCEL_GAP: Duration = Duration::from_millis(2500);
const MENU_PROMPT: &[u8] = b"BL > ";
const UPLOAD_BEGINS: &[u8] = b"begin upload";
const VERSION_START: &[u8] = b"Bootloader v";
const COMPLETE: &[u8] = b"Serial upload complete";
const ABORTED: &[u8] = b"Serial upload aborted";

#[derive(Debug, PartialEq, Eq)]
pub enum Upload {
    Complete,
    Failed(String),
}

pub fn menu_version(text: &[u8]) -> Option<String> {
    let start = find(text, VERSION_START)? + VERSION_START.len();
    let length = find(&text[start..], b"\r\n")?;
    find(&text[start + length..], MENU_PROMPT)?;
    Some(String::from_utf8_lossy(&text[start..start + length]).into_owned())
}

pub fn probe(link: &mut dyn Link) -> io::Result<Option<String>> {
    link.discard_input();
    link.send(b"\n")?;
    link.send(b"3")?;
    let mut received = Vec::new();
    wait_for(link, &mut received, MENU_TIMEOUT, |text| menu_version(text).is_some())?;
    Ok(menu_version(&received))
}

pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &byte in data {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

pub fn packet(number: u8, payload: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(BLOCK + 5);
    packet.extend_from_slice(&[SOH, number, 0xFF - number]);
    packet.extend_from_slice(payload);
    packet.extend_from_slice(&crc16(payload).to_be_bytes());
    packet
}

pub fn padded(image: &[u8]) -> Vec<u8> {
    let mut data = image.to_vec();
    let remainder = data.len() % BLOCK;
    if remainder != 0 {
        data.resize(data.len() + BLOCK - remainder, 0xFF);
    }
    data
}

enum Reply {
    Ack,
    Refused,
    Silent,
    Left(Vec<u8>),
}

fn next_byte(link: &mut dyn Link, deadline: Instant) -> io::Result<Option<u8>> {
    let mut byte = [0u8; 1];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if link.receive(&mut byte, left.min(POLL))? == 1 {
            return Ok(Some(byte[0]));
        }
        if left.is_zero() {
            return Ok(None);
        }
    }
}

fn drain(link: &mut dyn Link, mut received: Vec<u8>) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + STATUS_TIMEOUT;
    let mut buffer = [0u8; 256];
    let mut quiet_since = Instant::now();
    while find(&received, MENU_PROMPT).is_none() && quiet_since.elapsed() < QUIET && Instant::now() < deadline {
        let count = link.receive(&mut buffer, QUIET.min(POLL))?;
        if count > 0 {
            received.extend_from_slice(&buffer[..count]);
            quiet_since = Instant::now();
        }
    }
    Ok(received)
}

fn reply(link: &mut dyn Link) -> io::Result<Reply> {
    let mut deadline = Instant::now() + BLOCK_TIMEOUT + SETTLE;
    let mut refused = false;
    loop {
        match next_byte(link, deadline)? {
            None if refused => return Ok(Reply::Refused),
            None => return Ok(Reply::Silent),
            Some(ACK) => return Ok(Reply::Ack),
            Some(NAK) => {
                refused = true;
                deadline = Instant::now() + QUIET;
            }
            Some(READY) => {}
            Some(other) => return Ok(Reply::Left(drain(link, vec![other])?)),
        }
    }
}

fn stray_output(link: &mut dyn Link) -> io::Result<Option<Vec<u8>>> {
    let mut byte = [0u8; 1];
    while link.receive(&mut byte, Duration::ZERO)? == 1 {
        if !matches!(byte[0], ACK | NAK | READY) {
            return Ok(Some(drain(link, vec![byte[0]])?));
        }
    }
    Ok(None)
}

fn send_until_acknowledged(link: &mut dyn Link, data: &[u8]) -> io::Result<Reply> {
    for _ in 0..=BLOCK_RETRIES {
        if let Some(received) = stray_output(link)? {
            return Ok(Reply::Left(received));
        }
        link.send(data)?;
        match reply(link)? {
            Reply::Refused => continue,
            done => return Ok(done),
        }
    }
    Ok(Reply::Refused)
}

fn status_message(text: &[u8]) -> Option<Result<(), String>> {
    if find(text, COMPLETE).is_some() {
        return Some(Ok(()));
    }
    let start = find(text, ABORTED)? + ABORTED.len();
    let rest = &text[start..];
    let rest = rest.strip_prefix(b"\r\n").unwrap_or(rest);
    let end = find(rest, b"\r\n").or_else(|| find(rest, MENU_PROMPT))?;
    let message = String::from_utf8_lossy(&rest[..end]).trim_matches(char::from(0)).trim().to_string();
    Some(Err(if message.is_empty() { "the bootloader aborted the upload".into() } else { format!("the bootloader aborted the upload: {message}") }))
}

fn cancel_until_menu(link: &mut dyn Link, received: &mut Vec<u8>) -> io::Result<()> {
    let deadline = Instant::now() + MENU_RETURN;
    while Instant::now() < deadline {
        link.send(&[CAN, CAN, CAN])?;
        let window = CANCEL_GAP.min(deadline.saturating_duration_since(Instant::now()));
        if wait_for(link, received, window, |text| find(text, MENU_PROMPT).is_some())? {
            break;
        }
    }
    Ok(())
}

fn left_xmodem(link: &mut dyn Link, mut received: Vec<u8>, block: usize) -> io::Result<String> {
    if find(&received, MENU_PROMPT).is_none() {
        cancel_until_menu(link, &mut received)?;
    }
    Ok(match status_message(&received) {
        Some(Err(message)) => message,
        _ => format!("the bootloader stopped receiving at block {block}"),
    })
}

pub fn upload(link: &mut dyn Link, image: &[u8], progress: &mut dyn FnMut(u8)) -> io::Result<Upload> {
    if probe(link)?.is_none() {
        return Ok(Upload::Failed("the bootloader menu did not answer".into()));
    }
    link.send(b"1")?;
    let mut received = Vec::new();
    if !wait_for(link, &mut received, READY_TIMEOUT, |text| text.last() == Some(&READY))? {
        return Ok(Upload::Failed("the bootloader did not start XMODEM".into()));
    }
    let data = padded(image);
    let blocks = data.len() / BLOCK;
    progress(0);
    for (index, block) in data.chunks(BLOCK).enumerate() {
        let number = ((index + 1) & 0xFF) as u8;
        match send_until_acknowledged(link, &packet(number, block))? {
            Reply::Ack => progress(((index + 1) * 100 / blocks) as u8),
            Reply::Left(received) => return Ok(Upload::Failed(left_xmodem(link, received, index + 1)?)),
            Reply::Refused | Reply::Silent => {
                cancel_until_menu(link, &mut Vec::new())?;
                return Ok(Upload::Failed(format!("block {} of {blocks} was not acknowledged", index + 1)));
            }
        }
    }
    end_upload(link)
}

fn end_upload(link: &mut dyn Link) -> io::Result<Upload> {
    let mut received = Vec::new();
    for _ in 0..=BLOCK_RETRIES {
        link.send(&[EOT])?;
        wait_for(link, &mut received, STATUS_TIMEOUT, |text| status_message(text).is_some() || text.last() == Some(&NAK))?;
        if status_message(&received).is_some() {
            break;
        }
        if received.last() == Some(&NAK) {
            received.clear();
        }
    }
    let status = status_message(&received);
    let menu = wait_for(link, &mut received, MENU_TIMEOUT, |text| find(text, MENU_PROMPT).is_some())?;
    Ok(match status {
        Some(Ok(())) if !menu => Upload::Failed("the bootloader printed no menu after the upload".into()),
        Some(Ok(())) => Upload::Complete,
        Some(Err(message)) => Upload::Failed(message),
        None => Upload::Failed("the bootloader reported no upload result".into()),
    })
}

pub struct Launch {
    pub started: bool,
    pub output: Vec<u8>,
}

pub fn run(link: &mut dyn Link) -> io::Result<Launch> {
    link.discard_input();
    link.send(b"2")?;
    let mut output = Vec::new();
    let menu_again = wait_for(link, &mut output, RUN_TIMEOUT, |text| find(text, MENU_PROMPT).is_some())?;
    Ok(Launch { started: !menu_again, output })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MENU: &[u8] = b"\r\nGecko Bootloader v1.12.00\r\n1. upload gbl\r\n2. run\r\n3. ebl info\r\nBL > ";

    #[test]
    fn menu_is_recognised_only_when_complete() {
        assert_eq!(menu_version(MENU), Some("1.12.00".into()));
        assert_eq!(menu_version(&MENU[..MENU.len() - 3]), None);
    }

    #[test]
    fn xmodem_crc_matches_the_reference() {
        assert_eq!(crc16(b"123456789"), 0x31C3);
        let packet = packet(1, &[0xFF; BLOCK]);
        assert_eq!(&packet[..3], &[SOH, 1, 0xFE]);
        assert_eq!(packet.len(), BLOCK + 5);
    }

    #[test]
    fn images_are_padded_with_erased_flash() {
        let data = padded(&[0u8; 130]);
        assert_eq!(data.len(), 256);
        assert!(data[130..].iter().all(|&byte| byte == 0xFF));
        assert_eq!(padded(&[0u8; 256]).len(), 256);
    }

    #[test]
    fn upload_status_messages_are_parsed() {
        assert_eq!(status_message(b"\r\nSerial upload complete\r\n"), Some(Ok(())));
        assert_eq!(
            status_message(b"\r\nSerial upload aborted\r\nGBL parse error\r\n"),
            Some(Err("the bootloader aborted the upload: GBL parse error".into()))
        );
        assert_eq!(status_message(b"\r\nSerial upload"), None);
    }
}

pub fn cancel(link: &mut dyn Link) -> io::Result<()> {
    link.send(&[CAN, CAN, CAN])
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UploadEvent {
    Began,
    Completed,
    Aborted,
    Ended,
}

#[derive(Default)]
pub struct UploadWatch {
    uploading: bool,
    tail: Vec<u8>,
}

impl UploadWatch {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<UploadEvent> {
        let mut events = Vec::new();
        for &byte in bytes {
            self.tail.push(byte);
            if self.uploading && self.tail.ends_with(COMPLETE) {
                events.push(UploadEvent::Completed);
            }
            if self.uploading && self.tail.ends_with(ABORTED) {
                events.push(UploadEvent::Aborted);
            }
            let marker = if self.uploading { MENU_PROMPT } else { UPLOAD_BEGINS };
            if self.tail.ends_with(marker) {
                self.uploading = !self.uploading;
                self.tail.clear();
                events.push(if self.uploading { UploadEvent::Began } else { UploadEvent::Ended });
            } else if self.tail.len() > COMPLETE.len() {
                self.tail.remove(0);
            }
        }
        events
    }
}
