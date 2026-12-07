mod http;
mod mp3;
mod speaker;
mod tuning;
mod wav;

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::process::{Child, ChildStdin, Command as Process, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub use speaker::{Claim, Speaker};
pub(crate) use tuning::Biquad;
pub use tuning::Tuning;
pub use wav::Format;
#[cfg(test)]
pub use mp3::sine as sine_mp3;

const PCM_DEVICE: &str = "plughw:CARD=Pro,DEV=0";
const CHUNK_BYTES: usize = 4096;
const BUFFER_CHUNKS: usize = 48;
const POLL: Duration = Duration::from_millis(50);
const PAUSE_LIMIT: Duration = Duration::from_secs(60);
pub const VOLUME_STEP: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Playing,
    Paused,
    Announcing,
}

enum Command {
    Play { url: String, announcement: bool },
    Pause,
    Resume,
    Stop,
}

struct Shared {
    state: Mutex<State>,
    muted: Mutex<bool>,
    changes: AtomicU64,
    speaker: Arc<Speaker>,
    commands: Mutex<Option<Receiver<Command>>>,
}

#[derive(Clone)]
pub struct Media {
    shared: Arc<Shared>,
    commands: Sender<Command>,
}

impl Media {
    pub fn new() -> Self {
        let (commands, received) = mpsc::channel();
        Media {
            shared: Arc::new(Shared {
                state: Mutex::new(State::Idle),
                muted: Mutex::new(false),
                changes: AtomicU64::new(0),
                speaker: Arc::new(Speaker::default()),
                commands: Mutex::new(Some(received)),
            }),
            commands,
        }
    }

    pub fn start(&self) {
        let Some(commands) = self.shared.commands.lock().unwrap().take() else {
            return;
        };
        let shared = self.shared.clone();
        let started = thread::Builder::new().name("media".into()).spawn(move || Worker::new(shared).run(commands));
        if let Err(error) = started {
            crate::log_warning!("media: cannot start: {error}");
        }
    }

    pub fn speaker(&self) -> &Arc<Speaker> {
        &self.shared.speaker
    }

    pub fn play(&self, url: String, announcement: bool) {
        let _ = self.commands.send(Command::Play { url, announcement });
    }

    pub fn pause(&self) {
        let _ = self.commands.send(Command::Pause);
    }

    pub fn resume(&self) {
        let _ = self.commands.send(Command::Resume);
    }

    pub fn stop(&self) {
        let _ = self.commands.send(Command::Stop);
    }

    pub fn state(&self) -> State {
        *self.shared.state.lock().unwrap()
    }

    pub fn muted(&self) -> bool {
        *self.shared.muted.lock().unwrap()
    }

    pub fn set_muted(&self, muted: bool) {
        *self.shared.muted.lock().unwrap() = muted;
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }
}

pub enum Fetched {
    Format(Format),
    Data(Vec<u8>),
    End(io::Result<()>),
}

fn read_full(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

fn fetch_mp3(body: impl Read + Send + 'static, data: &SyncSender<Fetched>) -> io::Result<()> {
    let mut decoder = mp3::Decoder::new(body)?;
    let mut started = false;
    while let Some((format, chunk)) = decoder.next()? {
        if !std::mem::replace(&mut started, true) && data.send(Fetched::Format(format)).is_err() {
            return Ok(());
        }
        if data.send(Fetched::Data(chunk)).is_err() {
            return Ok(());
        }
    }
    Ok(())
}

fn fetch(url: &str, accepts_mp3: bool, socket: &Mutex<Option<TcpStream>>, data: &SyncSender<Fetched>) -> io::Result<()> {
    let mut body = http::get(url, |stream| *socket.lock().unwrap() = stream.try_clone().ok())?;
    let mut start = [0u8; 4];
    let started = read_full(&mut body, &mut start)?;
    let mut body = io::Cursor::new(start[..started].to_vec()).chain(body);
    if accepts_mp3 && &start != b"RIFF" {
        return fetch_mp3(body, data);
    }
    let format = wav::read_header(&mut body)?;
    if data.send(Fetched::Format(format)).is_err() {
        return Ok(());
    }
    loop {
        let mut chunk = vec![0u8; CHUNK_BYTES];
        let read = read_full(&mut body, &mut chunk)?;
        chunk.truncate(read / format.frame_bytes() * format.frame_bytes());
        if !chunk.is_empty() && data.send(Fetched::Data(chunk)).is_err() {
            return Ok(());
        }
        if read < CHUNK_BYTES {
            return Ok(());
        }
    }
}

pub struct Download {
    data: Receiver<Fetched>,
    socket: Arc<Mutex<Option<TcpStream>>>,
}

impl Download {
    pub fn start(url: String) -> io::Result<Download> {
        Download::spawn(url, false)
    }

    pub fn start_wav_or_mp3(url: String) -> io::Result<Download> {
        Download::spawn(url, true)
    }

    fn spawn(url: String, accepts_mp3: bool) -> io::Result<Download> {
        let (sender, data) = mpsc::sync_channel(BUFFER_CHUNKS);
        let socket = Arc::new(Mutex::new(None));
        let fetcher_socket = socket.clone();
        thread::Builder::new().name("media-fetch".into()).spawn(move || {
            let result = fetch(&url, accepts_mp3, &fetcher_socket, &sender);
            let _ = sender.send(Fetched::End(result));
        })?;
        Ok(Download { data, socket })
    }

    pub fn receive(&self, wait: Duration) -> Result<Fetched, RecvTimeoutError> {
        self.data.recv_timeout(wait)
    }

    pub fn try_receive(&self) -> Result<Fetched, TryRecvError> {
        self.data.try_recv()
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        if let Some(socket) = self.socket.lock().unwrap().take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

struct Stream {
    download: Download,
    format: Option<Format>,
    pending: Option<Vec<u8>>,
    announcement: bool,
    paused: bool,
    stalled_since: Option<Instant>,
    ended: bool,
}

impl Stream {
    fn start(url: String, announcement: bool) -> Option<Stream> {
        match Download::start(url) {
            Ok(download) => Some(Stream { download, format: None, pending: None, announcement, paused: false, stalled_since: None, ended: false }),
            Err(error) => {
                crate::log_warning!("media: cannot start a download: {error}");
                None
            }
        }
    }
}

struct Player {
    child: Child,
    stdin: Option<ChildStdin>,
    tuning: Tuning,
}

impl Player {
    fn open(format: Format, tuned: bool) -> io::Result<Player> {
        let mut child = Process::new("aplay")
            .args(["-q", "-D", PCM_DEVICE, "-t", "raw", "-f", "S16_LE", "-r", &format.rate.to_string(), "-c", &format.channels.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child.stdin.take();
        Ok(Player { child, stdin, tuning: Tuning::new(format.rate, format.channels, tuned) })
    }

    fn write(&mut self, data: &[u8], tuned: bool) -> io::Result<()> {
        self.tuning.set_enabled(tuned);
        let processed = self.tuning.process(data);
        match &mut self.stdin {
            Some(stdin) => stdin.write_all(&processed),
            None => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn finish(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = stdin.write_all(&self.tuning.tail());
        }
    }

    fn finished(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stdin = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Worker {
    shared: Arc<Shared>,
    current: Option<Stream>,
    suspended: Option<Stream>,
    player: Option<Player>,
}

impl Worker {
    fn new(shared: Arc<Shared>) -> Self {
        Worker { shared, current: None, suspended: None, player: None }
    }

    fn run(mut self, commands: Receiver<Command>) {
        loop {
            let wait = if self.wants_data() { Duration::ZERO } else { POLL };
            match commands.recv_timeout(wait) {
                Ok(command) => self.command(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            while let Ok(command) = commands.try_recv() {
                self.command(command);
            }
            self.step();
            self.publish();
        }
    }

    fn voice_active(&self) -> bool {
        self.shared.speaker.voice_active()
    }

    fn wants_data(&self) -> bool {
        self.current.as_ref().is_some_and(|stream| !stream.paused && !stream.ended) && !self.voice_active()
    }

    fn state(&self) -> State {
        match &self.current {
            None => State::Idle,
            Some(stream) if stream.announcement => State::Announcing,
            Some(stream) if stream.paused || self.voice_active() => State::Paused,
            Some(_) => State::Playing,
        }
    }

    fn publish(&self) {
        let state = self.state();
        let mut current = self.shared.state.lock().unwrap();
        if *current != state {
            *current = state;
            self.shared.changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn release_player(&mut self) {
        if self.player.take().is_some() {
            self.shared.speaker.close_media();
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Play { url, announcement } => {
                self.release_player();
                let interrupted = self.current.take();
                if announcement {
                    if let Some(mut stream) = interrupted.filter(|stream| !stream.announcement) {
                        stream.stalled_since = None;
                        self.suspended = Some(stream);
                    }
                } else {
                    self.suspended = None;
                }
                crate::log_info!("media: {}", if announcement { "announcement" } else { "play" });
                self.current = Stream::start(url, announcement);
            }
            Command::Pause => {
                if let Some(stream) = self.current.as_mut().filter(|stream| !stream.announcement) {
                    stream.paused = true;
                }
            }
            Command::Resume => {
                if let Some(stream) = &mut self.current {
                    stream.paused = false;
                }
            }
            Command::Stop => {
                self.release_player();
                self.current = None;
                self.suspended = None;
            }
        }
    }

    fn finish_stream(&mut self) {
        self.release_player();
        self.current = self.suspended.take();
    }

    fn step(&mut self) {
        if self.current.is_none() {
            self.current = self.suspended.take();
        }
        let voice = self.voice_active();
        let Some(stream) = &mut self.current else {
            self.release_player();
            return;
        };
        if voice || stream.paused {
            let since = *stream.stalled_since.get_or_insert_with(Instant::now);
            self.release_player();
            if since.elapsed() >= PAUSE_LIMIT {
                crate::log_info!("media: paused for {} s, stopping", PAUSE_LIMIT.as_secs());
                self.current = None;
                self.suspended = None;
            }
            return;
        }
        stream.stalled_since = None;
        if stream.ended {
            if self.player.as_mut().is_none_or(Player::finished) {
                self.finish_stream();
            }
            return;
        }
        let received = match stream.pending.take() {
            Some(chunk) => Ok(Fetched::Data(chunk)),
            None => stream.download.receive(POLL),
        };
        match received {
            Ok(Fetched::Format(format)) => stream.format = Some(format),
            Ok(Fetched::Data(chunk)) => self.write(chunk),
            Ok(Fetched::End(result)) => {
                if let Err(error) = result {
                    crate::log_notice!("media: stream ended: {error}");
                }
                self.end_stream();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => self.end_stream(),
        }
    }

    fn end_stream(&mut self) {
        if let Some(stream) = &mut self.current {
            stream.ended = true;
        }
        if let Some(player) = &mut self.player {
            player.finish();
        }
    }

    fn write(&mut self, mut chunk: Vec<u8>) {
        let Some(stream) = &mut self.current else {
            return;
        };
        let Some(format) = stream.format else {
            return;
        };
        if self.player.is_none() {
            if !self.shared.speaker.open_media() {
                stream.pending = Some(chunk);
                return;
            }
            match Player::open(format, self.shared.speaker.tuned()) {
                Ok(player) => self.player = Some(player),
                Err(error) => {
                    self.shared.speaker.close_media();
                    crate::log_warning!("media: cannot start aplay: {error}");
                    self.finish_stream();
                    return;
                }
            }
        }
        if *self.shared.muted.lock().unwrap() {
            chunk.fill(0);
        }
        let tuned = self.shared.speaker.tuned();
        let written = self.player.as_mut().map_or(Ok(()), |player| player.write(&chunk, tuned));
        if let Err(error) = written {
            crate::log_notice!("media: aplay stopped: {error}");
            self.finish_stream();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_reads_frames_from_a_wav_stream() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = connection.read(&mut request).unwrap();
            let mut body = wav::header(16_000, 1);
            body.extend(std::iter::repeat_n(7u8, CHUNK_BYTES + 3));
            let mut response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            response.extend(format!("{:x}\r\n", body.len()).as_bytes());
            response.extend(body);
            response.extend(b"\r\n0\r\n\r\n");
            connection.write_all(&response).unwrap();
        });
        let (sender, received) = mpsc::sync_channel(BUFFER_CHUNKS);
        let socket = Mutex::new(None);
        fetch(&format!("http://127.0.0.1:{port}/a.wav"), false, &socket, &sender).unwrap();
        server.join().unwrap();
        assert!(matches!(received.try_recv(), Ok(Fetched::Format(Format { rate: 16_000, channels: 1 }))));
        assert!(matches!(received.try_recv(), Ok(Fetched::Data(chunk)) if chunk.len() == CHUNK_BYTES));
        assert!(matches!(received.try_recv(), Ok(Fetched::Data(chunk)) if chunk == [7, 7]));
        assert!(received.try_recv().is_err());
        assert!(socket.lock().unwrap().is_some());
    }

    fn serve_response(response: Vec<u8>) -> (String, thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/a", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = connection.read(&mut request).unwrap();
            let _ = connection.write_all(&response);
        });
        (url, server)
    }

    fn serve_once(body: Vec<u8>) -> (String, thread::JoinHandle<()>) {
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
        response.extend(body);
        serve_response(response)
    }

    #[test]
    fn an_mp3_whose_connection_drops_in_a_chunk_fails() {
        let mp3 = sine_mp3(44_100, 2, 44_100);
        let mut response = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n", mp3.len()).into_bytes();
        response.extend(&mp3[..mp3.len() / 2]);
        let (url, server) = serve_response(response);
        let (sender, received) = mpsc::sync_channel(1024);
        let error = fetch(&url, true, &Mutex::new(None), &sender).unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("broke off"), "{error}");
        assert!(matches!(received.try_recv(), Ok(Fetched::Format(_))));
    }

    #[test]
    fn a_wav_whose_connection_drops_before_its_length_fails() {
        let mut body = wav::header(16_000, 1);
        body.extend(std::iter::repeat_n(7u8, CHUNK_BYTES + 4));
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len() + CHUNK_BYTES).into_bytes();
        response.extend(body);
        let (url, server) = serve_response(response);
        let (sender, received) = mpsc::sync_channel(BUFFER_CHUNKS);
        let error = fetch(&url, true, &Mutex::new(None), &sender).unwrap_err();
        server.join().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert!(matches!(received.try_recv(), Ok(Fetched::Format(Format { rate: 16_000, channels: 1 }))));
        assert!(matches!(received.try_recv(), Ok(Fetched::Data(chunk)) if chunk.len() == CHUNK_BYTES));
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn an_mp3_whose_connection_drops_before_its_length_fails() {
        let mp3 = sine_mp3(44_100, 2, 44_100);
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", mp3.len()).into_bytes();
        response.extend(&mp3[..mp3.len() / 2]);
        let (url, server) = serve_response(response);
        let (sender, received) = mpsc::sync_channel(1024);
        let error = fetch(&url, true, &Mutex::new(None), &sender).unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("broke off"), "{error}");
        assert!(matches!(received.try_recv(), Ok(Fetched::Format(_))));
    }

    #[test]
    fn only_a_download_that_accepts_mp3_decodes_it() {
        let mp3 = sine_mp3(48_000, 1, 4_800);
        let (url, server) = serve_once(mp3.clone());
        let (sender, _received) = mpsc::sync_channel(BUFFER_CHUNKS);
        let refused = fetch(&url, false, &Mutex::new(None), &sender).unwrap_err();
        server.join().unwrap();
        assert!(refused.to_string().contains("not a WAV stream"), "{refused}");
        let (url, server) = serve_once(mp3);
        let (sender, received) = mpsc::sync_channel(BUFFER_CHUNKS);
        fetch(&url, true, &Mutex::new(None), &sender).unwrap();
        server.join().unwrap();
        assert!(matches!(received.try_recv(), Ok(Fetched::Format(Format { rate: 48_000, channels: 1 }))));
        let bytes = received.try_iter().map(|fetched| if let Fetched::Data(chunk) = fetched { chunk.len() } else { panic!("a second format") }).sum::<usize>();
        assert!((9_600..9_600 + 6 * 1152).contains(&bytes), "{bytes}");
    }

    #[test]
    fn a_download_that_accepts_mp3_still_reads_wav() {
        let mut wav = wav::header(16_000, 1);
        wav.extend([1, 0, 2, 0, 3]);
        let (url, server) = serve_once(wav);
        let (sender, received) = mpsc::sync_channel(BUFFER_CHUNKS);
        fetch(&url, true, &Mutex::new(None), &sender).unwrap();
        server.join().unwrap();
        assert!(matches!(received.try_recv(), Ok(Fetched::Format(Format { rate: 16_000, channels: 1 }))));
        assert!(matches!(received.try_recv(), Ok(Fetched::Data(chunk)) if chunk == [1, 0, 2, 0]));
        assert!(received.try_recv().is_err());
    }
}
