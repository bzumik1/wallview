use std::io;
use std::time::{Duration, Instant};

use super::link::Link;

const FLAG: u8 = 0x7E;
const ESCAPE: u8 = 0x7D;
const XON: u8 = 0x11;
const XOFF: u8 = 0x13;
const SUBSTITUTE: u8 = 0x18;
const CANCEL: u8 = 0x1A;
const RESET: u8 = 0xC0;
const RESET_ACK: u8 = 0xC1;
const ERROR: u8 = 0xC2;
const RESET_TIMEOUT: Duration = Duration::from_secs(3);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
const LEGACY_PROTOCOL: u8 = 4;
const EXTENDED_FROM: u8 = 8;
const VERSION: u16 = 0x0000;
const LAUNCH_STANDALONE_BOOTLOADER: u16 = 0x008F;
const STANDALONE_BOOTLOADER_NORMAL_MODE: u8 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub protocol: u8,
    pub stack_version: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Data { number: u8, payload: Vec<u8> },
    Ack(u8),
    Nak(u8),
    Reset,
    ResetAck,
    Error,
}

pub fn crc(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

fn randomize(data: &mut [u8]) {
    let mut random: u8 = 0x42;
    for byte in data {
        *byte ^= random;
        random = if random & 1 == 0 { random >> 1 } else { (random >> 1) ^ 0xB8 };
    }
}

fn frame(body: Vec<u8>) -> Vec<u8> {
    let mut unstuffed = body;
    let check = crc(&unstuffed);
    unstuffed.extend_from_slice(&check.to_be_bytes());
    let mut encoded = Vec::with_capacity(unstuffed.len() + 4);
    for byte in unstuffed {
        if matches!(byte, FLAG | ESCAPE | XON | XOFF | SUBSTITUTE | CANCEL) {
            encoded.push(ESCAPE);
            encoded.push(byte ^ 0x20);
        } else {
            encoded.push(byte);
        }
    }
    encoded.push(FLAG);
    encoded
}

pub fn encode_data(number: u8, ack: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = vec![((number & 7) << 4) | (ack & 7)];
    let mut data = payload.to_vec();
    randomize(&mut data);
    body.extend_from_slice(&data);
    frame(body)
}

pub fn encode_ack(ack: u8) -> Vec<u8> {
    frame(vec![0x80 | (ack & 7)])
}

pub fn encode_control(control: u8) -> Vec<u8> {
    frame(vec![control])
}

#[cfg(test)]
pub fn encode_reset_ack() -> Vec<u8> {
    frame(vec![RESET_ACK, 0x02, 0x0B])
}

#[derive(Default)]
pub struct Decoder {
    buffer: Vec<u8>,
    escaped: bool,
    discard: bool,
}

impl Decoder {
    pub fn push(&mut self, input: &[u8]) -> Vec<Frame> {
        let mut frames = Vec::new();
        for &byte in input {
            match byte {
                CANCEL => {
                    self.buffer.clear();
                    self.escaped = false;
                    self.discard = false;
                }
                SUBSTITUTE => self.discard = true,
                XON | XOFF => {}
                FLAG => {
                    if !self.discard {
                        if let Some(frame) = parse(&self.buffer) {
                            frames.push(frame);
                        }
                    }
                    self.buffer.clear();
                    self.escaped = false;
                    self.discard = false;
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

fn parse(buffer: &[u8]) -> Option<Frame> {
    if buffer.len() < 3 {
        return None;
    }
    let (body, check) = buffer.split_at(buffer.len() - 2);
    if crc(body) != u16::from_be_bytes([check[0], check[1]]) {
        return None;
    }
    let control = body[0];
    if control & 0x80 == 0 {
        let mut payload = body[1..].to_vec();
        randomize(&mut payload);
        return Some(Frame::Data { number: (control >> 4) & 7, payload });
    }
    match control {
        RESET => Some(Frame::Reset),
        RESET_ACK => Some(Frame::ResetAck),
        ERROR => Some(Frame::Error),
        _ if control & 0xE0 == 0x80 => Some(Frame::Ack(control & 7)),
        _ if control & 0xE0 == 0xA0 => Some(Frame::Nak(control & 7)),
        _ => None,
    }
}

fn stack_version(raw: u16) -> String {
    format!("{}.{}.{}.{}", raw >> 12, (raw >> 8) & 0xF, (raw >> 4) & 0xF, raw & 0xF)
}

struct Session<'a> {
    link: &'a mut dyn Link,
    decoder: Decoder,
    next_frame: u8,
    ack: u8,
    sequence: u8,
    protocol: u8,
}

impl<'a> Session<'a> {
    fn reset(link: &'a mut dyn Link) -> io::Result<Option<Session<'a>>> {
        link.discard_input();
        let mut request = vec![CANCEL];
        request.extend_from_slice(&encode_control(RESET));
        link.send(&request)?;
        let mut session = Session { link, decoder: Decoder::default(), next_frame: 0, ack: 0, sequence: 0, protocol: LEGACY_PROTOCOL };
        let deadline = Instant::now() + RESET_TIMEOUT;
        while let Some(frames) = session.frames_until(deadline)? {
            if frames.contains(&Frame::ResetAck) {
                return Ok(Some(session));
            }
        }
        Ok(None)
    }

    fn frames_until(&mut self, deadline: Instant) -> io::Result<Option<Vec<Frame>>> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        let mut buffer = [0u8; 256];
        let count = self.link.receive(&mut buffer, left.min(Duration::from_millis(100)))?;
        Ok(Some(self.decoder.push(&buffer[..count])))
    }

    fn command(&mut self, frame_id: u16, parameters: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let sequence = self.sequence;
        self.sequence = self.sequence.wrapping_add(1);
        let mut payload = vec![sequence, 0x00];
        if self.protocol >= EXTENDED_FROM {
            payload.push(0x01);
            payload.extend_from_slice(&frame_id.to_le_bytes());
        } else {
            payload.push(frame_id as u8);
        }
        payload.extend_from_slice(parameters);
        let request = encode_data(self.next_frame, self.ack, &payload);
        self.next_frame = (self.next_frame + 1) & 7;
        self.link.send(&request)?;
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        while let Some(frames) = self.frames_until(deadline)? {
            for frame in frames {
                let Frame::Data { number, payload } = frame else {
                    continue;
                };
                self.ack = (number + 1) & 7;
                self.link.send(&encode_ack(self.ack))?;
                if let Some(parameters) = self.response(&payload, sequence, frame_id) {
                    return Ok(Some(parameters));
                }
            }
        }
        Ok(None)
    }

    fn response(&self, payload: &[u8], sequence: u8, frame_id: u16) -> Option<Vec<u8>> {
        if payload.len() < 3 || payload[0] != sequence || payload[1] & 0x80 == 0 {
            return None;
        }
        if self.protocol >= EXTENDED_FROM {
            if payload.len() < 5 || payload[2] & 0x01 == 0 {
                return None;
            }
            return (u16::from_le_bytes([payload[3], payload[4]]) == frame_id).then(|| payload[5..].to_vec());
        }
        (payload[2] as u16 == frame_id).then(|| payload[3..].to_vec())
    }

    fn version(&mut self, desired: u8) -> io::Result<Option<Info>> {
        let Some(response) = self.command(VERSION, &[desired])? else {
            return Ok(None);
        };
        if response.len() < 4 {
            return Ok(None);
        }
        Ok(Some(Info { protocol: response[0], stack_version: stack_version(u16::from_le_bytes([response[2], response[3]])) }))
    }

    fn negotiate(&mut self) -> io::Result<Option<Info>> {
        let Some(info) = self.version(LEGACY_PROTOCOL)? else {
            return Ok(None);
        };
        if info.protocol < EXTENDED_FROM {
            self.protocol = info.protocol;
            return Ok(Some(info));
        }
        self.protocol = info.protocol;
        self.version(info.protocol)
    }
}

pub fn probe(link: &mut dyn Link) -> io::Result<Option<Info>> {
    let Some(mut session) = Session::reset(link)? else {
        return Ok(None);
    };
    session.version(LEGACY_PROTOCOL)
}

pub fn launch_bootloader(link: &mut dyn Link) -> io::Result<Result<(), String>> {
    let Some(mut session) = Session::reset(link)? else {
        return Ok(Err("the EmberZNet NCP did not answer the ASH reset".into()));
    };
    if session.negotiate()?.is_none() {
        return Ok(Err("the EmberZNet NCP did not answer the version command".into()));
    }
    match session.command(LAUNCH_STANDALONE_BOOTLOADER, &[STANDALONE_BOOTLOADER_NORMAL_MODE])? {
        None => Ok(Ok(())),
        Some(status) if status.iter().all(|&byte| byte == 0) && !status.is_empty() => Ok(Ok(())),
        Some(status) => Ok(Err(format!("the EmberZNet NCP refused to start the bootloader (status {status:02x?})"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_frames_match_the_ash_specification() {
        assert_eq!(encode_control(RESET), vec![0xC0, 0x38, 0xBC, 0x7E]);
        assert_eq!(encode_reset_ack(), vec![0xC1, 0x02, 0x0B, 0x0A, 0x52, 0x7E]);
    }

    #[test]
    fn data_frames_round_trip_with_stuffing_and_randomisation() {
        let payload: Vec<u8> = (0..=255).collect();
        let encoded = encode_data(5, 3, &payload);
        assert!(!encoded[..encoded.len() - 1].contains(&FLAG));
        let mut decoder = Decoder::default();
        assert_eq!(decoder.push(&encoded), vec![Frame::Data { number: 5, payload }]);
    }

    #[test]
    fn decoder_drops_bad_crc_cancelled_and_substituted_frames() {
        let mut decoder = Decoder::default();
        let mut corrupted = encode_ack(2);
        corrupted[0] ^= 1;
        assert!(decoder.push(&corrupted).is_empty());
        let mut cancelled = vec![0x12, 0x34, CANCEL];
        cancelled.extend_from_slice(&encode_ack(4));
        assert_eq!(decoder.push(&cancelled), vec![Frame::Ack(4)]);
        let mut substituted = vec![0x80, SUBSTITUTE];
        substituted.push(FLAG);
        substituted.extend_from_slice(&[XON]);
        substituted.extend_from_slice(&encode_ack(1));
        assert_eq!(decoder.push(&substituted), vec![Frame::Ack(1)]);
    }

    #[test]
    fn stack_versions_are_read_from_nibbles() {
        assert_eq!(stack_version(0x6A10), "6.10.1.0");
        assert_eq!(stack_version(0x9112), "9.1.1.2");
    }
}
