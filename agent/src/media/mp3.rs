use std::io::{self, Read};
use std::sync::{Mutex, PoisonError};

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};
use symphonia::default::codecs::MpaDecoder;
use symphonia::default::formats::MpaReader;

use super::wav::Format;

struct Body<R>(Mutex<R>);

impl<R: Read> Read for Body<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.get_mut().unwrap_or_else(PoisonError::into_inner).read(buffer)
    }
}

pub struct Decoder {
    reader: MpaReader<'static>,
    decoder: MpaDecoder,
    format: Option<Format>,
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
        let reader = MpaReader::try_new(source, FormatOptions::default()).map_err(|error| invalid(&format!("not a WAV or MP3 stream: {}", failure(error))))?;
        let parameters = reader.default_track(TrackType::Audio).and_then(|track| track.codec_params.as_ref()).and_then(|parameters| parameters.audio()).ok_or_else(|| invalid("MP3 without an audio track"))?;
        let decoder = MpaDecoder::try_new(parameters, &AudioDecoderOptions::default()).map_err(failure)?;
        Ok(Decoder { reader, decoder, format: None, samples: Vec::new() })
    }

    pub fn next(&mut self) -> io::Result<Option<(Format, Vec<u8>)>> {
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(None),
                Err(Error::IoError(error)) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(error) => return Err(failure(error)),
            };
            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(Error::DecodeError(_)) => continue,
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
            if *self.format.get_or_insert(format) != format {
                return Err(invalid("MP3 format changed"));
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
    let pcm = (0..frames)
        .flat_map(|frame| {
            let value = (2.0 * std::f64::consts::PI * 1000.0 * frame as f64 / rate as f64).sin() * 0.5 * i16::MAX as f64;
            [value as i16, 0].into_iter().take(channels as usize)
        })
        .collect::<Vec<_>>();
    let mut mp3 = Vec::new();
    encoder.encode(&pcm, &mut mp3).unwrap();
    encoder.flush(&mut mp3).unwrap();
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
