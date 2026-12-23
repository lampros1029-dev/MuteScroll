//! Decode transcript bytes: UTF-8 with or without BOM, UTF-16 LE/BE by BOM.
//! CRLF is normalized to LF. Display text is otherwise kept as decoded.

const MAX_FILE_BYTES: usize = 50 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError {
    pub reason: String,
}

pub fn decode_bytes(bytes: &[u8]) -> Result<String, DecodeError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(DecodeError {
            reason: "File is larger than 50 MB.".to_string(),
        });
    }
    let text = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        decode_utf8(&bytes[3..])?
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        decode_utf16(&bytes[2..], true)?
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        decode_utf16(&bytes[2..], false)?
    } else {
        decode_utf8(bytes)?
    };
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

fn decode_utf8(bytes: &[u8]) -> Result<String, DecodeError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| DecodeError {
        reason: "File is not valid UTF-8 text.".to_string(),
    })
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, DecodeError> {
    if bytes.len() % 2 != 0 {
        return Err(DecodeError {
            reason: "UTF-16 file has an odd byte length.".to_string(),
        });
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let unit = if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        };
        units.push(unit);
    }
    String::from_utf16(&units).map_err(|_| DecodeError {
        reason: "File is not valid UTF-16 text.".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_utf8_bom_and_crlf() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(b"Hello\r\nworld");
        assert_eq!(decode_bytes(&bytes).unwrap(), "Hello\nworld");
    }

    #[test]
    fn utf16_le_bom() {
        let mut bytes = vec![0xFF, 0xFE];
        for unit in "Hi".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_bytes(&bytes).unwrap(), "Hi");
    }
}
