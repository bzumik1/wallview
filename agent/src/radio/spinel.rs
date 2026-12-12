use std::io;
use std::time::{Duration, Instant};

use super::link::Link;

const FLAG: u8 = 0x7E;
const ESCAPE: u8 = 0x7D;
const ESCAPED: [u8; 5] = [FLAG, ESCAPE, 0x11, 0x13, 0xF8];
const HEADER: u8 = 0x81;
const COMMAND_RESET: u8 = 0x01;
const COMMAND_PROPERTY_GET: u8 = 0x02;
const COMMAND_PROPERTY_IS: u8 = 0x06;
const PROPERTY_NCP_VERSION: u8 = 0x02;
const RESET_BOOTLOADER: u8 = 0x03;
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

pub fn fcs(data: &[u8]) -> u16 {
    let mut fcs: u16 = 0xFFFF;
    for &byte in data {
        fcs ^= byte as u16;
        for _ in 0..8 {
            fcs = if fcs & 1 != 0 { (fcs >> 1) ^ 0x8408 } else { fcs >> 1 };
        }
    }
    !fcs
}

pub fn encode(payload: &[u8]) -> Vec<u8> {
    let mut unescaped = payload.to_vec();
    unescaped.extend_from_slice(&fcs(payload).to_le_bytes());
    let mut encoded = vec![FLAG];
    for byte in unescaped {
        if ESCAPED.contains(&byte) {
            encoded.push(ESCAPE);
            encoded.push(byte ^ 0x20);
        } else {
            encoded.push(byte);
        }
    }
    encoded.push(FLAG);
    encoded
}

#[derive(Default)]
pub struct Decoder {
    buffer: Vec<u8>,
    escaped: bool,
}

impl Decoder {
    pub fn push(&mut self, input: &[u8]) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        for &byte in input {
            match byte {
                FLAG => {
                    if self.buffer.len() >= 3 {
                        let (payload, check) = self.buffer.split_at(self.buffer.len() - 2);
                        if fcs(payload) == u16::from_le_bytes([check[0], check[1]]) {
                            frames.push(payload.to_vec());
                        }
                    }
                    self.buffer.clear();
                    self.escaped = false;
                }
                ESCAPE => self.escaped = true,
                _ => {
                    self.buffer.push(if self.escaped { byte ^ 0x20 } else { byte });
                    self.escaped = false;
                }
            }
        }
        frames
    }
}

pub fn version_request() -> Vec<u8> {
    encode(&[HEADER, COMMAND_PROPERTY_GET, PROPERTY_NCP_VERSION])
}

pub fn bootloader_request() -> Vec<u8> {
    encode(&[HEADER, COMMAND_RESET, RESET_BOOTLOADER])
}

#[cfg(test)]
pub fn version_response(version: &str) -> Vec<u8> {
    let mut payload = vec![HEADER, COMMAND_PROPERTY_IS, PROPERTY_NCP_VERSION];
    payload.extend_from_slice(version.as_bytes());
    payload.push(0);
    encode(&payload)
}

pub fn probe(link: &mut dyn Link) -> io::Result<Option<String>> {
    link.discard_input();
    link.send(&version_request())?;
    let mut decoder = Decoder::default();
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let mut buffer = [0u8; 256];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        let count = link.receive(&mut buffer, left.min(Duration::from_millis(100)))?;
        for frame in decoder.push(&buffer[..count]) {
            if frame.len() > 3 && frame[0] == HEADER && frame[1] == COMMAND_PROPERTY_IS && frame[2] == PROPERTY_NCP_VERSION {
                let text = frame[3..].split(|&byte| byte == 0).next().unwrap_or_default();
                return Ok(Some(String::from_utf8_lossy(text).into_owned()));
            }
        }
    }
}

pub fn enter_bootloader(link: &mut dyn Link) -> io::Result<()> {
    link.send(&bootloader_request())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fcs_is_crc16_x25() {
        assert_eq!(fcs(b"123456789"), 0x906E);
    }

    #[test]
    fn frames_round_trip_with_escapes() {
        let payload = vec![HEADER, 0x7E, 0x7D, 0x11, 0x13, 0xF8, 0x00];
        let mut decoder = Decoder::default();
        assert_eq!(decoder.push(&encode(&payload)), vec![payload]);
    }

    #[test]
    fn requests_hold_no_bootloader_menu_keys() {
        for request in [version_request(), bootloader_request()] {
            assert!(!request.iter().any(|byte| matches!(byte, b'1' | b'2' | b'3')), "{request:02x?}");
        }
    }
}
