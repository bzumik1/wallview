use std::collections::VecDeque;
use std::io;
use std::thread;
use std::time::{Duration, Instant};

use super::bootloader::{crc16, BLOCK};
use super::ezsp::{self, Frame};
use super::gbl;
use super::images::Firmware;
use super::link::Link;
use super::spinel;

const PACKET_TIMEOUT: Duration = Duration::from_millis(2500);

pub const MENU: &[u8] = b"\r\nGecko Bootloader v1.12.00\r\n1. upload gbl\r\n2. run\r\n3. ebl info\r\nBL > ";
pub const RCP_VERSION: &str = "SL-OPENTHREAD/3.1.1.0_GitHub-abc; EFR32; Nov 30 2026 10:00:00";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Flash {
    Empty,
    Partial,
    Complete { firmware: Firmware, data: Vec<u8> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Bootloader,
    Application,
}

#[derive(Default)]
pub struct Faults {
    pub lose_block_replies: Vec<usize>,
    pub refuse_blocks: Vec<usize>,
    pub lose_end_reply: bool,
    pub reject_uploads: usize,
    pub cut_uploads: usize,
    pub silent_new_application: bool,
    pub silent_launch: bool,
    pub launch_refused: bool,
    pub silent_application: bool,
    pub leave_after_block: Option<(usize, Option<u8>, Duration)>,
}

pub struct Chip {
    state: State,
    pub flash: Flash,
    pub faults: Faults,
    pub partial_started: bool,
    pub uploads: usize,
    pub menu_input: Vec<u8>,
    output: VecDeque<u8>,
    delayed: Option<(Instant, Vec<u8>)>,
    input: Vec<u8>,
    last_input: Instant,
    receiving: Option<Vec<u8>>,
    blocks: usize,
    ash: ezsp::Decoder,
    hdlc: spinel::Decoder,
    ncp_frame: u8,
}

fn firmware_of(data: &[u8]) -> Option<Firmware> {
    let image = gbl::validate(data).ok()?;
    match image.metadata?["fw_type"].as_str()? {
        "zigbee_ncp" => Some(Firmware::ZigbeeNcp),
        "openthread_rcp" => Some(Firmware::OpenThreadRcp),
        "zigbee_router" => Some(Firmware::ZigbeeRouter),
        _ => None,
    }
}

impl Chip {
    pub fn running(firmware: Firmware) -> Chip {
        let mut chip = Chip::in_bootloader(Flash::Complete { firmware, data: Vec::new() });
        chip.state = State::Application;
        chip
    }

    pub fn in_bootloader(flash: Flash) -> Chip {
        Chip {
            state: State::Bootloader,
            flash,
            faults: Faults::default(),
            partial_started: false,
            uploads: 0,
            menu_input: Vec::new(),
            output: VecDeque::new(),
            delayed: None,
            input: Vec::new(),
            last_input: Instant::now(),
            receiving: None,
            blocks: 0,
            ash: ezsp::Decoder::default(),
            hdlc: spinel::Decoder::default(),
            ncp_frame: 0,
        }
    }

    pub fn application(&self) -> Option<Firmware> {
        match (&self.state, &self.flash) {
            (State::Application, Flash::Complete { firmware, .. }) => Some(*firmware),
            _ => None,
        }
    }

    pub fn in_menu(&self) -> bool {
        self.state == State::Bootloader
    }

    fn emit(&mut self, data: &[u8]) {
        self.output.extend(data);
    }

    fn reset_into_bootloader(&mut self) {
        self.state = State::Bootloader;
        self.input.clear();
        self.ash = ezsp::Decoder::default();
        self.hdlc = spinel::Decoder::default();
    }

    fn bootloader_byte(&mut self, byte: u8) {
        if let Some(mut received) = self.receiving.take() {
            self.xmodem(&mut received, byte);
            return;
        }
        self.menu_input.push(byte);
        match byte {
            b'1' => {
                self.uploads += 1;
                self.blocks = 0;
                self.input.clear();
                self.receiving = Some(Vec::new());
                self.emit(b"\r\nbegin upload\r\nC");
            }
            b'2' => match self.flash {
                Flash::Complete { .. } => self.state = State::Application,
                Flash::Partial => {
                    self.partial_started = true;
                    self.state = State::Application;
                }
                Flash::Empty => self.emit(MENU),
            },
            b'3' => self.emit(MENU),
            _ => {}
        }
    }

    fn abort(&mut self, message: &[u8]) {
        self.emit(&[0x18, 0x18]);
        self.emit(b"\r\nSerial upload aborted\r\n");
        self.emit(message);
        self.emit(b"\r\n");
        self.emit(MENU);
    }

    fn xmodem(&mut self, received: &mut Vec<u8>, byte: u8) {
        if self.input.is_empty() && byte == 0x04 {
            if !std::mem::take(&mut self.faults.lose_end_reply) {
                self.emit(&[0x06]);
            }
            let image = std::mem::take(received);
            match firmware_of(&image) {
                Some(firmware) => {
                    self.flash = Flash::Complete { firmware, data: image };
                    self.faults.silent_application |= self.faults.silent_new_application;
                    self.emit(b"\r\nSerial upload complete\r\n");
                    self.emit(MENU);
                }
                None => {
                    self.flash = Flash::Partial;
                    self.emit(b"\r\nSerial upload aborted\r\nGBL parse error\r\n");
                    self.emit(MENU);
                }
            }
            return;
        }
        if self.input.is_empty() && byte == 0x18 {
            self.emit(b"\r\nSerial upload aborted\r\ncancelled by host\r\n");
            self.emit(MENU);
            return;
        }
        self.input.push(byte);
        if self.input.len() < BLOCK + 5 {
            self.receiving = Some(std::mem::take(received));
            return;
        }
        let packet = std::mem::take(&mut self.input);
        let number = packet[1];
        let payload = &packet[3..3 + BLOCK];
        let crc_ok = crc16(payload).to_be_bytes() == packet[3 + BLOCK..];
        let expected = ((received.len() / BLOCK + 1) & 0xFF) as u8;
        if packet[0] != 0x01 || packet[2] != 0xFF - number || !crc_ok {
            self.emit(&[0x15]);
            self.receiving = Some(std::mem::take(received));
            return;
        }
        if number == expected.wrapping_sub(1) && !received.is_empty() {
            self.emit(&[0x06]);
            self.receiving = Some(std::mem::take(received));
            return;
        }
        if number != expected {
            self.abort(b"out of sequence");
            return;
        }
        if received.is_empty() && self.faults.reject_uploads > 0 {
            self.faults.reject_uploads -= 1;
            self.abort(b"GBL parse error");
            return;
        }
        if let Some(index) = self.faults.refuse_blocks.iter().position(|&block| block == self.blocks + 1) {
            self.faults.refuse_blocks.remove(index);
            self.emit(&[0x15]);
            self.receiving = Some(std::mem::take(received));
            return;
        }
        received.extend_from_slice(payload);
        self.flash = Flash::Partial;
        self.blocks += 1;
        if self.faults.cut_uploads > 0 && self.blocks == 3 {
            self.faults.cut_uploads -= 1;
            self.abort(b"flash write error");
            return;
        }
        if self.faults.leave_after_block.is_some_and(|(block, _, _)| block == self.blocks) {
            let (_, reply, delay) = self.faults.leave_after_block.take().unwrap();
            if let Some(reply) = reply {
                self.emit(&[reply]);
            }
            let mut message = b"\r\nSerial upload aborted\r\ntimeout\r\n".to_vec();
            message.extend_from_slice(MENU);
            self.delayed = Some((Instant::now() + delay, message));
            return;
        }
        let lost = self.faults.lose_block_replies.iter().position(|&block| block == self.blocks);
        match lost {
            Some(index) => {
                self.faults.lose_block_replies.remove(index);
                received.truncate(received.len() - BLOCK);
            }
            None => self.emit(&[0x06]),
        }
        self.receiving = Some(std::mem::take(received));
    }

    fn ncp_send(&mut self, payload: &[u8]) {
        let frame = ezsp::encode_data(self.ncp_frame, 0, payload);
        self.ncp_frame = (self.ncp_frame + 1) & 7;
        self.emit(&frame);
    }

    fn ncp(&mut self, data: &[u8]) {
        for frame in self.ash.push(data) {
            match frame {
                Frame::Reset => {
                    self.ncp_frame = 0;
                    self.emit(&ezsp::encode_reset_ack());
                }
                Frame::Data { number, payload } => {
                    self.emit(&ezsp::encode_ack((number + 1) & 7));
                    self.ezsp(&payload);
                }
                _ => {}
            }
        }
    }

    fn ezsp(&mut self, payload: &[u8]) {
        let sequence = payload[0];
        let extended = payload.len() > 4 && payload[2] == 0x01;
        let (frame_id, parameters) = if extended { (u16::from_le_bytes([payload[3], payload[4]]), &payload[5..]) } else { (payload[2] as u16, &payload[3..]) };
        let mut response = if extended { vec![sequence, 0x80, 0x01, payload[3], payload[4]] } else { vec![sequence, 0x80, payload[2]] };
        match frame_id {
            0x0000 => {
                response.extend_from_slice(&[19, 2]);
                response.extend_from_slice(&0x9112u16.to_le_bytes());
                self.ncp_send(&response);
            }
            0x008F if !parameters.is_empty() => {
                if self.faults.launch_refused {
                    response.extend_from_slice(&[0x01, 0, 0, 0]);
                    self.ncp_send(&response);
                    return;
                }
                if !self.faults.silent_launch {
                    response.extend_from_slice(&[0, 0, 0, 0]);
                    self.ncp_send(&response);
                }
                self.reset_into_bootloader();
            }
            _ => {}
        }
    }

    fn rcp(&mut self, data: &[u8]) {
        for frame in self.hdlc.push(data) {
            match frame.as_slice() {
                [0x81, 0x02, 0x02] => self.emit(&spinel::version_response(RCP_VERSION)),
                [0x81, 0x01, 0x03] => self.reset_into_bootloader(),
                _ => {}
            }
        }
    }

    fn router(&mut self, data: &[u8]) {
        self.input.extend_from_slice(data);
        while let Some(end) = self.input.windows(2).position(|window| window == b"\r\n") {
            let line: Vec<u8> = self.input.drain(..end + 2).collect();
            match &line[..end] {
                b"version" => self.emit(b"stack ver. [9.1.1.2 GA]\r\nzigbee_router>"),
                b"bootloader reboot" => {
                    self.reset_into_bootloader();
                    self.emit(MENU);
                }
                _ => self.emit(b"\r\nzigbee_router>"),
            }
        }
    }
}

impl Link for Chip {
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        match self.state {
            State::Bootloader => {
                self.last_input = Instant::now();
                data.iter().for_each(|&byte| self.bootloader_byte(byte));
            }
            State::Application if self.partial_started || self.faults.silent_application => {}
            State::Application => match self.application() {
                Some(Firmware::ZigbeeNcp) => self.ncp(data),
                Some(Firmware::OpenThreadRcp) => self.rcp(data),
                Some(Firmware::ZigbeeRouter) => self.router(data),
                None => {}
            },
        }
        Ok(())
    }

    fn receive(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        if self.delayed.as_ref().is_some_and(|(due, _)| Instant::now() >= *due) {
            let (_, message) = self.delayed.take().unwrap();
            self.emit(&message);
        }
        if self.receiving.is_some() && !self.input.is_empty() && self.last_input.elapsed() >= PACKET_TIMEOUT {
            self.receiving = None;
            self.input.clear();
            self.emit(b"\r\nSerial upload aborted\r\ntimeout\r\n");
            self.emit(MENU);
        }
        if self.output.is_empty() {
            thread::sleep(timeout.min(Duration::from_millis(2)));
            return Ok(0);
        }
        let count = buffer.len().min(self.output.len());
        for slot in buffer.iter_mut().take(count) {
            *slot = self.output.pop_front().unwrap();
        }
        Ok(count)
    }

    fn discard_input(&mut self) {
        self.output.clear();
    }
}
