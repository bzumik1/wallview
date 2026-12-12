const HEADER: u32 = 0x03A6_17EB;
const APPLICATION: u32 = 0xF40A_0AF4;
const BOOTLOADER: u32 = 0xF509_09F5;
const SE_UPGRADE: u32 = 0x5EA6_17EB;
const PROG: u32 = 0xFE01_01FE;
const ERASE_PROG: u32 = 0xFD03_03FD;
const METADATA: u32 = 0xF608_08F6;
const END: u32 = 0xFC04_04FC;
const VALID_CRC: u32 = 0x2144_DF1C;
const GBL_MAJOR: u32 = 3;
const PLAIN: u32 = 0;
pub const APPLICATION_START: u32 = 0x4000;
pub const NVM3_START: u32 = 0xB_6000;
const RAM_START: u32 = 0x2000_0000;
const RAM_END: u32 = 0x2001_8000;
const METADATA_LIMIT: usize = 4096;
pub const SIZE_LIMIT: usize = (NVM3_START - APPLICATION_START) as usize + 64 * 1024;

#[derive(Debug, PartialEq)]
pub struct Image {
    pub metadata: Option<serde_json::Value>,
    pub programmed: u32,
}

fn word(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]])
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn tag_name(id: u32) -> String {
    match id {
        BOOTLOADER => "a bootloader upgrade".into(),
        SE_UPGRADE => "a Secure Element upgrade".into(),
        _ => format!("tag {id:#010x}"),
    }
}

fn check_vector_table(data: &[u8]) -> Result<(), String> {
    if data.len() < 8 {
        return Err("the application vector table is truncated".into());
    }
    let stack = word(data, 0);
    let reset = word(data, 4);
    if !(RAM_START..=RAM_END).contains(&stack) {
        return Err(format!("the initial stack pointer {stack:#010x} is outside RAM"));
    }
    if reset & 1 == 0 || !(APPLICATION_START..NVM3_START).contains(&(reset & !1)) {
        return Err(format!("the reset vector {reset:#010x} is outside the application area"));
    }
    Ok(())
}

pub fn validate(data: &[u8]) -> Result<Image, String> {
    if data.len() > SIZE_LIMIT {
        return Err(format!("the image is {} bytes, larger than the application area", data.len()));
    }
    let mut offset = 0;
    let mut index = 0;
    let mut application = false;
    let mut vector_table = false;
    let mut metadata = None;
    let mut programmed: u32 = 0;
    loop {
        if data.len() < offset + 8 {
            return Err("the image ends without an end tag".into());
        }
        let id = word(data, offset);
        let length = word(data, offset + 4) as usize;
        let body = offset + 8;
        if data.len() < body + length {
            return Err(format!("{} is truncated", tag_name(id)));
        }
        let value = &data[body..body + length];
        match (index, id) {
            (0, HEADER) => {
                if length != 8 {
                    return Err("the GBL header has the wrong length".into());
                }
                let version = word(value, 0);
                if version >> 24 != GBL_MAJOR {
                    return Err(format!("GBL version {version:#010x} is not version 3"));
                }
                if word(value, 4) != PLAIN {
                    return Err("encrypted or signed images are not accepted".into());
                }
            }
            (0, _) => return Err("the image does not start with a GBL header".into()),
            (_, HEADER) => return Err("the image has a second GBL header".into()),
            (_, APPLICATION) => {
                if length != 28 {
                    return Err("the application tag has the wrong length".into());
                }
                application = true;
            }
            (_, METADATA) => {
                if length > METADATA_LIMIT {
                    return Err("the metadata tag is too large".into());
                }
                metadata = Some(serde_json::from_slice(value).map_err(|error| format!("the metadata tag is not JSON: {error}"))?);
            }
            (_, PROG | ERASE_PROG) => {
                if length < 4 {
                    return Err("a programming tag has no address".into());
                }
                let address = word(value, 0);
                let bytes = (length - 4) as u32;
                let end = address.checked_add(bytes).ok_or("a programming tag overflows the address space")?;
                if address < APPLICATION_START || end > NVM3_START {
                    return Err(format!("a programming tag writes {address:#x}..{end:#x}, outside the application area"));
                }
                if address == APPLICATION_START {
                    check_vector_table(&value[4..])?;
                    vector_table = true;
                }
                programmed += bytes;
            }
            (_, END) => {
                if length != 4 {
                    return Err("the end tag has the wrong length".into());
                }
                if crc32(&data[..body + length]) != VALID_CRC {
                    return Err("the image CRC is wrong".into());
                }
                if data[body + length..].iter().any(|&byte| byte != 0xFF) {
                    return Err("data follows the end tag".into());
                }
                break;
            }
            (_, other) => return Err(format!("the image contains {}, which is never sent to the radio", tag_name(other))),
        }
        offset = body + length;
        index += 1;
    }
    if !application {
        return Err("the image has no application tag".into());
    }
    if !vector_table {
        return Err(format!("the image does not program the application start {APPLICATION_START:#x}"));
    }
    Ok(Image { metadata, programmed })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn tag(id: u32, value: &[u8]) -> Vec<u8> {
        let mut tag = id.to_le_bytes().to_vec();
        tag.extend_from_slice(&(value.len() as u32).to_le_bytes());
        tag.extend_from_slice(value);
        tag
    }

    pub fn build(tags: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut data = Vec::new();
        for (id, value) in tags {
            data.extend(tag(*id, value));
        }
        data.extend_from_slice(&END.to_le_bytes());
        data.extend_from_slice(&4u32.to_le_bytes());
        let crc = crc32(&data);
        data.extend_from_slice(&crc.to_le_bytes());
        data
    }

    fn header() -> (u32, Vec<u8>) {
        let mut value = 0x0300_0000u32.to_le_bytes().to_vec();
        value.extend_from_slice(&PLAIN.to_le_bytes());
        (HEADER, value)
    }

    pub fn program(address: u32, size: usize) -> (u32, Vec<u8>) {
        let mut value = address.to_le_bytes().to_vec();
        let mut code = vec![0xA5; size];
        code[..4].copy_from_slice(&0x2000_1000u32.to_le_bytes());
        code[4..8].copy_from_slice(&0x0000_4E9Du32.to_le_bytes());
        value.extend(code);
        (PROG, value)
    }

    pub fn image(metadata: &str, size: usize) -> Vec<u8> {
        build(&[header(), (APPLICATION, vec![0; 28]), (METADATA, metadata.as_bytes().to_vec()), program(APPLICATION_START, size)])
    }

    #[test]
    fn crc32_matches_zlib() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn test_images_start_like_the_built_ones() {
        let data = image("{}", 1000);
        assert_eq!(&data[..16], &[0xEB, 0x17, 0xA6, 0x03, 0x08, 0, 0, 0, 0, 0, 0, 0x03, 0, 0, 0, 0]);
    }

    #[test]
    fn a_plain_application_image_is_accepted() {
        let data = image(r#"{"fw_type":"zigbee_ncp"}"#, 1000);
        let parsed = validate(&data).unwrap();
        assert_eq!(parsed.programmed, 1000);
        assert_eq!(parsed.metadata.unwrap()["fw_type"], "zigbee_ncp");
        let mut with_padding = data.clone();
        with_padding.extend_from_slice(&[0xFF; 100]);
        assert!(validate(&with_padding).is_ok());
    }

    #[test]
    fn a_corrupted_image_is_refused() {
        let mut data = image("{}", 1000);
        data[100] ^= 1;
        assert_eq!(validate(&data), Err("the image CRC is wrong".into()));
        assert!(validate(&data[..500]).is_err());
    }

    #[test]
    fn bootloader_and_secure_element_upgrades_are_refused() {
        for id in [BOOTLOADER, SE_UPGRADE] {
            let data = build(&[header(), (APPLICATION, vec![0; 28]), (id, vec![0; 16]), program(APPLICATION_START, 64)]);
            assert!(validate(&data).unwrap_err().contains("never sent to the radio"));
        }
    }

    #[test]
    fn compressed_encrypted_and_signed_images_are_refused() {
        let data = build(&[header(), (APPLICATION, vec![0; 28]), (0xFD05_05FD, vec![0; 16])]);
        assert!(validate(&data).is_err());
        let mut signed = header();
        signed.1[4..8].copy_from_slice(&0x100u32.to_le_bytes());
        assert!(validate(&build(&[signed, (APPLICATION, vec![0; 28]), program(APPLICATION_START, 64)])).is_err());
    }

    #[test]
    fn writes_outside_the_application_area_are_refused() {
        for address in [0x0000, 0x3F00, NVM3_START - 32] {
            let data = build(&[header(), (APPLICATION, vec![0; 28]), program(APPLICATION_START, 64), program(address, 64)]);
            assert!(validate(&data).unwrap_err().contains("outside the application area"), "{address:#x}");
        }
    }

    #[test]
    fn an_image_needs_an_application_tag_and_a_valid_vector_table() {
        assert!(validate(&build(&[header(), program(APPLICATION_START, 64)])).unwrap_err().contains("no application tag"));
        assert!(validate(&build(&[header(), (APPLICATION, vec![0; 28]), program(0x5000, 64)])).unwrap_err().contains("application start"));
        let mut bad = program(APPLICATION_START, 64);
        bad.1[8..12].copy_from_slice(&0x0000_0100u32.to_le_bytes());
        assert!(validate(&build(&[header(), (APPLICATION, vec![0; 28]), bad])).unwrap_err().contains("reset vector"));
    }
}
