use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use crate::api::VoiceAssistantAnnounceRequest;
use crate::media::{Download, Fetched, Format};

pub const STALL: Duration = Duration::from_secs(30);
pub const LEAD: Duration = Duration::from_secs(1);
pub const LIMIT: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Chime,
    Media,
}

impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Part::Chime => "chime",
            Part::Media => "media",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Received {
    Data(Format, Vec<u8>),
    End,
    Failed(String),
    Nothing,
}

pub struct Source {
    pub part: Part,
    download: Download,
    format: Option<Format>,
    last_data: Instant,
}

impl Source {
    pub fn receive(&mut self, now: Instant) -> Received {
        loop {
            match self.download.try_receive() {
                Ok(Fetched::Format(format)) => self.format = Some(format),
                Ok(Fetched::Data(chunk)) => {
                    self.last_data = now;
                    return match self.format {
                        Some(format) => Received::Data(format, chunk),
                        None => Received::Failed("audio before its format".into()),
                    };
                }
                Ok(Fetched::End(Ok(()))) | Err(TryRecvError::Disconnected) => return Received::End,
                Ok(Fetched::End(Err(error))) => return Received::Failed(error.to_string()),
                Err(TryRecvError::Empty) if now.duration_since(self.last_data) >= STALL => {
                    return Received::Failed(format!("no audio for {} s", STALL.as_secs()));
                }
                Err(TryRecvError::Empty) => return Received::Nothing,
            }
        }
    }
}

pub struct Announcement {
    parts: VecDeque<(Part, String)>,
    media_failed: bool,
    deadline: Instant,
}

impl Announcement {
    pub fn new(now: Instant, request: &VoiceAssistantAnnounceRequest) -> Self {
        let parts = [(Part::Chime, &request.preannounce_media_id), (Part::Media, &request.media_id)]
            .into_iter()
            .filter(|(_, url)| !url.is_empty())
            .map(|(part, url)| (part, url.clone()))
            .collect::<VecDeque<_>>();
        let media_failed = !parts.iter().any(|(part, _)| *part == Part::Media);
        Announcement { parts, media_failed, deadline: now + LIMIT }
    }

    pub fn expire(&mut self, now: Instant, playing: Option<Part>) -> bool {
        if now < self.deadline || (self.parts.is_empty() && playing.is_none()) {
            return false;
        }
        self.parts.clear();
        self.failed(playing.unwrap_or(Part::Media), &format!("longer than {} s", LIMIT.as_secs()));
        self.media_failed = true;
        true
    }

    pub fn next(&mut self, now: Instant, start: impl Fn(String) -> io::Result<Download>) -> Option<Source> {
        while let Some((part, url)) = self.parts.pop_front() {
            match start(url) {
                Ok(download) => return Some(Source { part, download, format: None, last_data: now }),
                Err(error) => self.failed(part, &error.to_string()),
            }
        }
        None
    }

    pub fn failed(&mut self, part: Part, reason: &str) {
        crate::log_notice!("voice: announcement {} not played: {reason}", part.name());
        if part == Part::Media {
            self.media_failed = true;
        }
    }

    pub fn succeeded(&self) -> bool {
        !self.media_failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::thread;

    fn request(chime: &str, media: &str) -> VoiceAssistantAnnounceRequest {
        VoiceAssistantAnnounceRequest {
            media_id: media.into(),
            preannounce_media_id: chime.into(),
            text: "x".into(),
            start_conversation: false,
        }
    }

    fn refused(_: String) -> io::Result<Download> {
        Err(io::Error::other("refused"))
    }

    fn serve(responses: Vec<Vec<u8>>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/a", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            for response in responses {
                let (mut connection, _) = listener.accept().unwrap();
                let mut request = [0u8; 1024];
                let _ = std::io::Read::read(&mut connection, &mut request).unwrap();
                connection.write_all(&response).unwrap();
            }
        });
        (url, server)
    }

    fn wav(rate: u32, samples: usize) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend(b"RIFF\xff\xff\xff\xffWAVEfmt ");
        body.extend(16u32.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.extend(rate.to_le_bytes());
        body.extend((rate * 2).to_le_bytes());
        body.extend(2u16.to_le_bytes());
        body.extend(16u16.to_le_bytes());
        body.extend(b"data\xff\xff\xff\xff");
        body.extend(vec![1u8; samples * 2]);
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
        response.extend(body);
        response
    }

    fn drain(source: &mut Source) -> (Vec<(Format, usize)>, Received) {
        let mut chunks = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match source.receive(Instant::now()) {
                Received::Data(format, chunk) => chunks.push((format, chunk.len())),
                Received::Nothing => thread::sleep(Duration::from_millis(5)),
                end => return (chunks, end),
            }
        }
        (chunks, Received::Nothing)
    }

    #[test]
    fn plays_the_chime_before_the_media_and_skips_empty_urls() {
        let mut announcement = Announcement::new(Instant::now(), &request("http://h/chime", "http://h/media"));
        let order = std::cell::RefCell::new(Vec::new());
        let start = |url: String| {
            order.borrow_mut().push(url);
            refused(String::new())
        };
        assert!(announcement.next(Instant::now(), start).is_none());
        assert_eq!(*order.borrow(), vec!["http://h/chime", "http://h/media"]);
        assert!(!announcement.succeeded());
        let mut media_only = Announcement::new(Instant::now(), &request("", "http://h/media"));
        assert_eq!(media_only.parts.len(), 1);
        assert!(media_only.succeeded());
        media_only.failed(Part::Chime, "x");
        assert!(media_only.succeeded());
        media_only.failed(Part::Media, "x");
        assert!(!media_only.succeeded());
    }

    #[test]
    fn an_announcement_without_media_is_not_a_success() {
        let mut chime_only = Announcement::new(Instant::now(), &request("http://h/chime", ""));
        assert!(!chime_only.succeeded());
        assert!(chime_only.next(Instant::now(), refused).is_none());
        assert!(!Announcement::new(Instant::now(), &request("", "")).succeeded());
    }

    #[test]
    fn streams_a_wav_part_in_its_own_format() {
        let (url, server) = serve(vec![wav(48_000, 6000)]);
        let mut announcement = Announcement::new(Instant::now(), &request("", &url));
        let mut source = announcement.next(Instant::now(), Download::start_wav_or_mp3).unwrap();
        assert_eq!(source.part, Part::Media);
        let (chunks, end) = drain(&mut source);
        server.join().unwrap();
        assert_eq!(end, Received::End);
        assert!(chunks.iter().all(|(format, _)| *format == Format { rate: 48_000, channels: 1 }));
        assert_eq!(chunks.iter().map(|(_, length)| length).sum::<usize>(), 12_000);
        assert!(announcement.succeeded());
    }

    #[test]
    fn streams_an_mp3_part_decoded_in_its_own_format() {
        let body = crate::media::sine_mp3(44_100, 2, 22_050);
        let mut response = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n", body.len()).into_bytes();
        response.extend(body);
        response.extend(b"\r\n0\r\n\r\n");
        let (url, server) = serve(vec![response]);
        let mut announcement = Announcement::new(Instant::now(), &request("", &url));
        let mut source = announcement.next(Instant::now(), Download::start_wav_or_mp3).unwrap();
        let (chunks, end) = drain(&mut source);
        server.join().unwrap();
        assert_eq!(end, Received::End);
        assert!(chunks.iter().all(|(format, length)| *format == Format { rate: 44_100, channels: 2 } && length % 4 == 0));
        let frames = chunks.iter().map(|(_, length)| length / 4).sum::<usize>();
        assert!((22_050..22_050 + 3 * 1152).contains(&frames), "{frames}");
        assert!(announcement.succeeded());
    }

    #[test]
    fn a_part_that_is_neither_wav_nor_mp3_fails() {
        let ogg = b"OggS\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00".repeat(64);
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", ogg.len()).into_bytes();
        response.extend(ogg);
        let (url, server) = serve(vec![response]);
        let mut announcement = Announcement::new(Instant::now(), &request("", &url));
        let mut source = announcement.next(Instant::now(), Download::start_wav_or_mp3).unwrap();
        let (chunks, end) = drain(&mut source);
        server.join().unwrap();
        assert!(chunks.is_empty());
        assert!(matches!(end, Received::Failed(reason) if reason.contains("not a WAV or MP3 stream")));
    }

    #[test]
    fn an_announcement_longer_than_the_limit_is_cut_once() {
        let start = Instant::now();
        let mut announcement = Announcement::new(start, &request("http://h/chime", "http://h/media"));
        assert!(!announcement.expire(start + LIMIT - Duration::from_millis(1), Some(Part::Chime)));
        assert!(announcement.succeeded());
        assert!(announcement.expire(start + LIMIT, Some(Part::Chime)));
        assert!(!announcement.succeeded());
        assert!(!announcement.expire(start + LIMIT, None));
        assert!(announcement.next(start + LIMIT, refused).is_none());
    }

    #[test]
    fn a_part_that_sends_nothing_for_thirty_seconds_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/a", listener.local_addr().unwrap().port());
        let mut announcement = Announcement::new(Instant::now(), &request("", &url));
        let start = Instant::now();
        let mut source = announcement.next(start, Download::start_wav_or_mp3).unwrap();
        assert_eq!(source.receive(start + Duration::from_secs(29)), Received::Nothing);
        assert!(matches!(source.receive(start + STALL), Received::Failed(_)));
        drop(listener);
    }
}
