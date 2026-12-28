use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use snow::TransportState;

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_SHA256";
const PROLOGUE: &[u8] = b"NoiseAPIInit\x00\x00";
const PLAINTEXT_PREAMBLE: u8 = 0x00;
const NOISE_PREAMBLE: u8 = 0x01;
const PROTOCOL_NOISE: u8 = 0x01;
const MAX_FRAME: usize = 65535;

fn read_frame(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut header = [0u8; 3];
    stream.read_exact(&mut header)?;
    if header[0] != NOISE_PREAMBLE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "client does not use encryption"));
    }
    let mut frame = vec![0u8; ((header[1] as usize) << 8) | header[2] as usize];
    stream.read_exact(&mut frame)?;
    Ok(frame)
}

fn write_frame(stream: &mut TcpStream, payload: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 3);
    frame.push(NOISE_PREAMBLE);
    frame.push((payload.len() >> 8) as u8);
    frame.push(payload.len() as u8);
    frame.extend_from_slice(payload);
    stream.write_all(&frame)
}

fn read_varint(stream: &mut TcpStream) -> io::Result<usize> {
    let mut value = 0usize;
    for shift in (0..28).step_by(7) {
        let mut byte = [0u8; 1];
        stream.read_exact(&mut byte)?;
        value |= ((byte[0] & 0x7f) as usize) << shift;
        if byte[0] & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(protocol_error("varint too long"))
}

fn write_varint(buffer: &mut Vec<u8>, mut value: usize) {
    while value >= 0x80 {
        buffer.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    buffer.push(value as u8);
}

fn read_plaintext(stream: &mut TcpStream) -> io::Result<(u16, Vec<u8>)> {
    let mut preamble = [0u8; 1];
    stream.read_exact(&mut preamble)?;
    if preamble[0] != PLAINTEXT_PREAMBLE {
        return Err(protocol_error("invalid plaintext frame"));
    }
    let length = read_varint(stream)?;
    let message_type = u16::try_from(read_varint(stream)?).map_err(protocol_error)?;
    if length > MAX_FRAME {
        return Err(protocol_error("message too long"));
    }
    let mut data = vec![0u8; length];
    stream.read_exact(&mut data)?;
    Ok((message_type, data))
}

fn reject(stream: &mut TcpStream, reason: &[u8]) -> io::Result<()> {
    let mut failure = vec![0x01];
    failure.extend_from_slice(reason);
    write_frame(stream, &failure)
}

fn protocol_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

type Transport = Option<Arc<Mutex<TransportState>>>;

#[derive(Default)]
struct Health {
    closed: AtomicBool,
    write_timed_out: AtomicBool,
}

impl Health {
    fn fail(&self, error: &io::Error) {
        if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) {
            self.write_timed_out.store(true, Ordering::SeqCst);
        }
        self.closed.store(true, Ordering::SeqCst);
    }

    fn usable(&self) -> io::Result<()> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the connection is closed"));
        }
        Ok(())
    }
}

pub struct Connection {
    reader: TcpStream,
    writer: Arc<Mutex<TcpStream>>,
    shutdown: Arc<TcpStream>,
    transport: Transport,
    keyed: bool,
    health: Arc<Health>,
}

#[derive(Clone)]
pub struct Sender {
    writer: Arc<Mutex<TcpStream>>,
    shutdown: Arc<TcpStream>,
    transport: Transport,
    keyed: bool,
    health: Arc<Health>,
}

impl Connection {
    pub fn accept(mut stream: TcpStream, key: Option<[u8; 32]>, name: &str, mac: &str) -> io::Result<Self> {
        let mut preamble = [0u8; 1];
        stream.peek(&mut preamble)?;
        if preamble[0] == PLAINTEXT_PREAMBLE && key.is_none() {
            return Connection::new(stream, None, false);
        }
        let psk = key.unwrap_or([0u8; 32]);
        if let Err(error) = read_frame(&mut stream) {
            if error.kind() == io::ErrorKind::InvalidData {
                reject(&mut stream, b"Bad indicator byte")?;
            }
            return Err(error);
        }
        let mut hello = vec![PROTOCOL_NOISE];
        hello.extend_from_slice(name.as_bytes());
        hello.push(0);
        hello.extend_from_slice(mac.as_bytes());
        hello.push(0);
        write_frame(&mut stream, &hello)?;

        let handshake = read_frame(&mut stream)?;
        if handshake.first() != Some(&0) {
            return Err(protocol_error("invalid handshake frame"));
        }
        let mut noise = snow::Builder::new(PATTERN.parse().map_err(protocol_error)?)
            .psk(0, &psk)
            .prologue(PROLOGUE)
            .build_responder()
            .map_err(protocol_error)?;
        let mut buffer = vec![0u8; MAX_FRAME];
        if noise.read_message(&handshake[1..], &mut buffer).is_err() {
            reject(&mut stream, b"Handshake MAC failure")?;
            return Err(protocol_error("handshake MAC failure (wrong encryption key)"));
        }
        let length = noise.write_message(&[], &mut buffer).map_err(protocol_error)?;
        let mut reply = vec![0x00];
        reply.extend_from_slice(&buffer[..length]);
        write_frame(&mut stream, &reply)?;

        let transport = noise.into_transport_mode().map_err(protocol_error)?;
        Connection::new(stream, Some(Arc::new(Mutex::new(transport))), key.is_some())
    }

    fn new(stream: TcpStream, transport: Transport, keyed: bool) -> io::Result<Self> {
        Ok(Connection {
            writer: Arc::new(Mutex::new(stream.try_clone()?)),
            shutdown: Arc::new(stream.try_clone()?),
            reader: stream,
            transport,
            keyed,
            health: Arc::default(),
        })
    }

    pub fn sender(&self) -> Sender {
        Sender {
            writer: self.writer.clone(),
            shutdown: self.shutdown.clone(),
            transport: self.transport.clone(),
            keyed: self.keyed,
            health: self.health.clone(),
        }
    }

    pub fn receive(&mut self) -> io::Result<(u16, Vec<u8>)> {
        let Some(transport) = &self.transport else {
            return read_plaintext(&mut self.reader);
        };
        let frame = read_frame(&mut self.reader)?;
        let mut plain = vec![0u8; frame.len()];
        let length = transport
            .lock()
            .map_err(protocol_error)?
            .read_message(&frame, &mut plain)
            .map_err(protocol_error)?;
        if length < 4 {
            return Err(protocol_error("message too short"));
        }
        let message_type = u16::from_be_bytes([plain[0], plain[1]]);
        let data_length = (u16::from_be_bytes([plain[2], plain[3]]) as usize).min(length - 4);
        Ok((message_type, plain[4..4 + data_length].to_vec()))
    }
}

impl Sender {
    pub fn keyed(&self) -> bool {
        self.keyed && self.transport.is_some()
    }

    pub fn close(&self) {
        self.health.closed.store(true, Ordering::SeqCst);
        let _ = self.shutdown.shutdown(std::net::Shutdown::Both);
    }

    #[cfg(test)]
    pub fn connected_for_test() -> (Sender, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(&[PLAINTEXT_PREAMBLE]).unwrap();
        let (server, _) = listener.accept().unwrap();
        (Connection::accept(server, None, "panel", "mac").unwrap().sender(), client)
    }

    pub fn write_timed_out(&self) -> bool {
        self.health.write_timed_out.load(Ordering::SeqCst)
    }

    pub fn send(&self, message_type: u16, data: &[u8]) -> io::Result<()> {
        self.send_if(message_type, data, || true)
    }

    pub(crate) fn send_if(&self, message_type: u16, data: &[u8], allowed: impl FnOnce() -> bool) -> io::Result<()> {
        self.health.usable()?;
        let mut writer = self.writer.lock().map_err(protocol_error)?;
        self.health.usable()?;
        if !allowed() {
            return Ok(());
        }
        let result = self.write(&mut writer, message_type, data);
        if let Err(error) = &result {
            self.health.fail(error);
        }
        result
    }

    fn write(&self, writer: &mut TcpStream, message_type: u16, data: &[u8]) -> io::Result<()> {
        let Some(transport) = &self.transport else {
            let mut frame = vec![PLAINTEXT_PREAMBLE];
            write_varint(&mut frame, data.len());
            write_varint(&mut frame, message_type as usize);
            frame.extend_from_slice(data);
            return writer.write_all(&frame);
        };
        let mut plain = Vec::with_capacity(data.len() + 4);
        plain.extend_from_slice(&message_type.to_be_bytes());
        plain.extend_from_slice(&(data.len() as u16).to_be_bytes());
        plain.extend_from_slice(data);
        let mut encrypted = vec![0u8; plain.len() + 16];
        let length = transport
            .lock()
            .map_err(protocol_error)?
            .write_message(&plain, &mut encrypted)
            .map_err(protocol_error)?;
        write_frame(writer, &encrypted[..length])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_write_that_times_out_is_remembered_for_every_sender() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(&[PLAINTEXT_PREAMBLE]).unwrap();
        let (server, _) = listener.accept().unwrap();
        server.set_write_timeout(Some(std::time::Duration::from_millis(50))).unwrap();
        let connection = Connection::accept(server, None, "panel", "mac").unwrap();
        let (sender, other) = (connection.sender(), connection.sender());
        assert!(!other.write_timed_out());
        let frame = vec![0u8; 60_000];
        let error = (0..2_000).find_map(|_| sender.send(1, &frame).err()).unwrap();
        assert!(matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut));
        assert!(other.write_timed_out());
        drop(client);
    }

    fn plaintext_connection(write_timeout: std::time::Duration) -> (Connection, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(&[PLAINTEXT_PREAMBLE]).unwrap();
        let (server, _) = listener.accept().unwrap();
        server.set_write_timeout(Some(write_timeout)).unwrap();
        (Connection::accept(server, None, "panel", "mac").unwrap(), client)
    }

    #[test]
    fn permission_is_checked_with_the_writer_held_and_a_skipped_frame_keeps_it_usable() {
        let (sender, mut client) = Sender::connected_for_test();
        sender.send_if(1, &[1], || {
            assert!(matches!(sender.writer.try_lock(), Err(std::sync::TryLockError::WouldBlock)));
            false
        }).unwrap();
        sender.send(2, &[2]).unwrap();
        sender.close();
        let mut wire = Vec::new();
        client.read_to_end(&mut wire).unwrap();
        assert_eq!(wire, [0, 1, 2, 2]);
    }

    #[test]
    fn close_returns_at_once_and_ends_a_blocked_send() {
        let (connection, client) = plaintext_connection(std::time::Duration::from_secs(5));
        let sender = connection.sender();
        let blocked = std::thread::spawn(move || {
            let frame = vec![0u8; 60_000];
            loop {
                if let Err(error) = sender.send(1, &frame) {
                    return (error, Instant::now());
                }
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(500));
        let started = Instant::now();
        connection.sender().close();
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
        let (error, failed_at) = blocked.join().unwrap();
        assert!(failed_at >= started);
        assert!(failed_at.duration_since(started) < std::time::Duration::from_secs(1));
        assert!(!matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut));
        assert!(connection.sender().send(1, b"after close").is_err());
        drop(client);
    }

    #[test]
    fn a_send_after_a_timed_out_write_fails_at_once() {
        let (connection, client) = plaintext_connection(std::time::Duration::from_millis(500));
        let sender = connection.sender();
        let frame = vec![0u8; 60_000];
        (0..2_000).find_map(|_| sender.send(1, &frame).err()).unwrap();
        let started = Instant::now();
        assert!(connection.sender().send(1, b"x").is_err());
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
        drop(client);
    }

    #[test]
    fn varint_round_trip() {
        for value in [0usize, 1, 127, 128, 300, 16_383, 16_384, 65_535] {
            let mut buffer = Vec::new();
            write_varint(&mut buffer, value);
            let decoded = buffer
                .iter()
                .enumerate()
                .fold(0usize, |sum, (index, byte)| sum | (((byte & 0x7f) as usize) << (7 * index)));
            assert_eq!(decoded, value);
        }
    }
}
