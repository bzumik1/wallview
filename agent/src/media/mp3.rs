use std::io::{self, Read};
use std::sync::{Mutex, PoisonError};

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};
use symphonia::default::codecs::MpaDecoder;
use symphonia::default::formats::MpaReader;

use super::wav::Format;

const UNDECODABLE_IN_A_ROW: usize = 50;

struct Body<R>(Mutex<R>);

impl<R: Read> Read for Body<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let body = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
        loop {
            match body.read(buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Err(io::Error::other(format!("the stream broke off: {error}"))),
                result => return result,
            }
        }
    }
}

pub struct Decoder {
    reader: MpaReader<'static>,
    decoder: MpaDecoder,
    samples: Vec<i16>,
}

fn failure(error: Error) -> io::Error {
    match error {
        Error::IoError(error) => error,
        error => io::Error::new(io::ErrorKind::InvalidData, error.to_string()),
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

impl Decoder {
    pub fn new(body: impl Read + Send + 'static) -> io::Result<Decoder> {
        let source = MediaSourceStream::new(Box::new(ReadOnlySource::new(Body(Mutex::new(body)))), Default::default());
        let reader = MpaReader::try_new(source, FormatOptions::default()).map_err(|error| match error {
            Error::IoError(error) if error.kind() != io::ErrorKind::UnexpectedEof => error,
            error => invalid(&format!("not a WAV or MP3 stream: {}", failure(error))),
        })?;
        let parameters = reader.default_track(TrackType::Audio).and_then(|track| track.codec_params.as_ref()).and_then(|parameters| parameters.audio()).ok_or_else(|| invalid("MP3 without an audio track"))?;
        let decoder = MpaDecoder::try_new(parameters, &AudioDecoderOptions::default().gapless(false)).map_err(failure)?;
        Ok(Decoder { reader, decoder, samples: Vec::new() })
    }

    pub fn next(&mut self) -> io::Result<Option<(Format, Vec<u8>)>> {
        let mut undecodable = 0;
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(None),
                Err(Error::IoError(error)) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(error) => return Err(failure(error)),
            };
            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(Error::DecodeError(_)) if undecodable + 1 < UNDECODABLE_IN_A_ROW => {
                    undecodable += 1;
                    continue;
                }
                Err(Error::DecodeError(reason)) => return Err(invalid(&format!("{UNDECODABLE_IN_A_ROW} MP3 frames in a row cannot be decoded: {reason}"))),
                Err(error) => return Err(failure(error)),
            };
            if decoded.frames() == 0 {
                continue;
            }
            let spec = decoded.spec();
            let format = Format { rate: spec.rate(), channels: spec.channels().count() as u16 };
            if !(1..=2).contains(&format.channels) || !(8_000..=48_000).contains(&format.rate) {
                return Err(invalid("unsupported MP3 format"));
            }
            decoded.copy_to_vec_interleaved(&mut self.samples);
            return Ok(Some((format, self.samples.iter().flat_map(|sample| sample.to_le_bytes()).collect())));
        }
    }
}

#[cfg(test)]
pub fn sine(rate: u32, channels: u8, frames: usize) -> Vec<u8> {
    use audio2mp3_core::{Bitrate, EncoderConfig, Mp3Encoder};
    let mut encoder = Mp3Encoder::new(EncoderConfig { sample_rate: rate, channels, bitrate: Bitrate::Kbps128 }).unwrap();
    encoder.enable_info_frame().unwrap();
    let pcm = (0..frames)
        .flat_map(|frame| {
            let value = (2.0 * std::f64::consts::PI * 1000.0 * frame as f64 / rate as f64).sin() * 0.5 * i16::MAX as f64;
            [value as i16, 0].into_iter().take(channels as usize)
        })
        .collect::<Vec<_>>();
    let mut mp3 = Vec::new();
    encoder.encode(&pcm, &mut mp3).unwrap();
    encoder.flush(&mut mp3).unwrap();
    let size = encoder.info_frame_size();
    encoder.info_frame_into(&mut mp3[..size]).unwrap();
    mp3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(mp3: Vec<u8>) -> io::Result<(Vec<Format>, Vec<i16>)> {
        let mut decoder = Decoder::new(io::Cursor::new(mp3))?;
        let mut formats = Vec::new();
        let mut samples = Vec::new();
        while let Some((format, chunk)) = decoder.next()? {
            formats.push(format);
            samples.extend(chunk.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])));
        }
        Ok((formats, samples))
    }

    fn rms(samples: impl Iterator<Item = i16>) -> f64 {
        let (sum, count) = samples.fold((0.0, 0usize), |(sum, count), sample| (sum + (sample as f64).powi(2), count + 1));
        (sum / count as f64).sqrt()
    }

    fn frames_of(samples: &[i16], channels: usize, expected: usize) -> bool {
        (expected..expected + 3 * 1152).contains(&(samples.len() / channels))
    }

    fn crossings(samples: &[i16]) -> usize {
        samples.windows(2).filter(|pair| (pair[0] < 0) != (pair[1] < 0)).count()
    }

    #[test]
    fn decodes_a_mono_sine_to_its_rate_length_level_and_pitch() {
        let (formats, samples) = decode(sine(32_000, 1, 32_000)).unwrap();
        assert!(!formats.is_empty());
        assert!(formats.iter().all(|format| *format == Format { rate: 32_000, channels: 1 }));
        assert!(frames_of(&samples, 1, 32_000), "{}", samples.len());
        let middle = &samples[3_200..28_800];
        let level = rms(middle.iter().copied()) / (0.5 * i16::MAX as f64 / 2f64.sqrt());
        assert!((0.89..1.12).contains(&level), "level {level}");
        assert!((1_598..=1_602).contains(&crossings(middle)), "crossings {}", crossings(middle));
    }

    #[test]
    fn keeps_stereo_interleaved_left_then_right() {
        let (formats, samples) = decode(sine(44_100, 2, 44_100)).unwrap();
        assert!(formats.iter().all(|format| *format == Format { rate: 44_100, channels: 2 }));
        assert!(frames_of(&samples, 2, 44_100), "{}", samples.len());
        let left = rms(samples.iter().step_by(2).copied());
        let right = rms(samples.iter().skip(1).step_by(2).copied());
        assert!(left > 10_000.0 && right < left / 100.0, "left {left} right {right}");
    }

    #[test]
    fn skips_an_id3_tag_before_the_first_frame() {
        let mut tagged = b"ID3\x04\x00\x00\x00\x00\x00\x14TIT2\x00\x00\x00\x0a\x00\x00\x03announce".to_vec();
        tagged.extend(sine(48_000, 1, 4_800));
        let (formats, samples) = decode(tagged).unwrap();
        assert_eq!(formats[0], Format { rate: 48_000, channels: 1 });
        assert!(frames_of(&samples, 1, 4_800), "{}", samples.len());
    }

    #[test]
    fn a_stream_without_mpeg_frames_is_refused() {
        let error = decode(b"OggS\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00".repeat(100)).unwrap_err();
        assert!(error.to_string().contains("not a WAV or MP3 stream"), "{error}");
        assert!(decode(Vec::new()).is_err());
    }

    #[test]
    fn a_cut_stream_ends_with_the_audio_it_had() {
        let mp3 = sine(48_000, 1, 48_000);
        let (_, samples) = decode(mp3[..mp3.len() / 2 + 7].to_vec()).unwrap();
        assert!((20_000..28_000).contains(&samples.len()), "{}", samples.len());
    }

    #[test]
    fn joined_files_with_frame_counts_play_in_full() {
        let mut joined = sine(48_000, 1, 24_000);
        joined.extend(sine(48_000, 1, 24_000));
        let (_, samples) = decode(joined).unwrap();
        assert!(samples.len() >= 48_000, "{}", samples.len());
    }

    #[test]
    fn frames_in_another_format_fail_the_stream() {
        let mut joined = sine(44_100, 2, 44_100);
        joined.extend(sine(32_000, 1, 96_000));
        let error = decode(joined).unwrap_err();
        assert!(error.to_string().contains("in a row cannot be decoded"), "{error}");
    }

    struct BreaksOff(io::Cursor<Vec<u8>>);

    impl Read for BreaksOff {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            match self.0.read(buffer)? {
                0 => Err(io::ErrorKind::UnexpectedEof.into()),
                read => Ok(read),
            }
        }
    }

    #[test]
    fn a_body_that_breaks_off_is_an_error_not_the_end() {
        let mp3 = sine(48_000, 1, 48_000);
        let mut decoder = Decoder::new(BreaksOff(io::Cursor::new(mp3[..mp3.len() / 2].to_vec()))).unwrap();
        let error = loop {
            match decoder.next() {
                Ok(Some(_)) => {}
                Ok(None) => panic!("ended cleanly"),
                Err(error) => break error,
            }
        };
        assert!(error.to_string().contains("broke off"), "{error}");
    }

    #[test]
    fn damaged_frames_never_panic_or_fail_the_stream() {
        let mp3 = sine(44_100, 2, 22_050);
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        for _ in 0..300 {
            let mut damaged = mp3.clone();
            for _ in 0..1 + random(40) {
                let at = 418 + random(damaged.len() - 418);
                damaged[at] = random(256) as u8;
            }
            let (formats, _) = decode(damaged).unwrap();
            assert!(formats.iter().all(|format| *format == Format { rate: 44_100, channels: 2 }));
        }
    }
}
