use std::io::{self, Read};

const FORMAT_PCM: u16 = 1;
const FORMAT_EXTENSIBLE: u16 = 0xfffe;
const BITS: u16 = 16;
const MAXIMUM_SKIPPED_CHUNK: u32 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    pub channels: u16,
}

impl Format {
    pub fn frame_bytes(self) -> usize {
        self.channels as usize * 2
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
}

fn parse_fmt(bytes: &[u8]) -> io::Result<Format> {
    if bytes.len() < 16 {
        return Err(invalid("short fmt chunk"));
    }
    let tag = u16_at(bytes, 0);
    let pcm = tag == FORMAT_PCM || (tag == FORMAT_EXTENSIBLE && bytes.len() >= 26 && u16_at(bytes, 24) == FORMAT_PCM);
    let format = Format { rate: u32_at(bytes, 4), channels: u16_at(bytes, 2) };
    if !pcm || u16_at(bytes, 14) != BITS || !(1..=2).contains(&format.channels) || !(8_000..=96_000).contains(&format.rate) {
        return Err(invalid("not 16-bit PCM WAV"));
    }
    Ok(format)
}

pub fn read_header(reader: &mut impl Read) -> io::Result<Format> {
    let mut riff = [0u8; 12];
    reader.read_exact(&mut riff)?;
    if &riff[..4] != b"RIFF" || &riff[8..] != b"WAVE" {
        return Err(invalid("not a WAV stream"));
    }
    let mut format = None;
    loop {
        let mut header = [0u8; 8];
        reader.read_exact(&mut header)?;
        let size = u32_at(&header, 4);
        match &header[..4] {
            b"data" => return format.ok_or_else(|| invalid("data before fmt")),
            _ if size > MAXIMUM_SKIPPED_CHUNK => return Err(invalid("oversized chunk")),
            id => {
                let mut body = vec![0u8; size as usize + (size as usize & 1)];
                reader.read_exact(&mut body)?;
                if id == b"fmt " {
                    format = Some(parse_fmt(&body[..size as usize])?);
                }
            }
        }
    }
}

#[cfg(test)]
pub fn header(rate: u32, channels: u16) -> Vec<u8> {
    let mut bytes = b"RIFF\xff\xff\xff\xffWAVEfmt \x10\0\0\0".to_vec();
    bytes.extend_from_slice(&FORMAT_PCM.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
    bytes.extend_from_slice(&(channels * 2).to_le_bytes());
    bytes.extend_from_slice(&BITS.to_le_bytes());
    bytes.extend_from_slice(b"LIST\x03\0\0\0abc\0data\xff\xff\xff\xff");
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_streamed_header_and_stops_at_the_samples() {
        let mut stream = header(48_000, 1);
        stream.extend_from_slice(&[1, 2, 3, 4]);
        let mut reader = stream.as_slice();
        assert_eq!(read_header(&mut reader).unwrap(), Format { rate: 48_000, channels: 1 });
        assert_eq!(reader, &[1, 2, 3, 4]);
    }

    #[test]
    fn refuses_other_formats() {
        let mut eight_bit = header(16_000, 1);
        eight_bit[34] = 8;
        assert!(read_header(&mut eight_bit.as_slice()).is_err());
        assert!(read_header(&mut b"ID3\x04\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0".as_slice()).is_err());
        assert!(read_header(&mut b"RIFF\0\0\0\0WAVEdata\0\0\0\0".as_slice()).is_err());
        assert!(read_header(&mut header(48_000, 1)[..20].as_ref()).is_err());
    }
}
