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

/// UTF-8 first; otherwise a legacy single-byte Windows code page: Greek (1253) when the result
/// reads as Greek, else Western (1252). Binary files (NUL bytes) are refused.
fn decode_utf8(bytes: &[u8]) -> Result<String, DecodeError> {
    if let Ok(text) = String::from_utf8(bytes.to_vec()) {
        return Ok(text);
    }
    if bytes.iter().take(65_536).filter(|b| **b == 0).count() > 0 {
        return Err(DecodeError {
            reason: "This file is not text.".to_string(),
        });
    }
    let greek = decode_single_byte(bytes, cp1253);
    if msd_normalize::lang::greek_letter_ratio(&greek) > 0.30 {
        return Ok(greek);
    }
    Ok(decode_single_byte(bytes, cp1252))
}

fn decode_single_byte(bytes: &[u8], table: fn(u8) -> char) -> String {
    bytes
        .iter()
        .map(|b| if *b < 0x80 { *b as char } else { table(*b) })
        .collect()
}

const C1_1252: [u32; 32] = [
    0x20AC, 0xFFFD, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0xFFFD, 0x017D, 0xFFFD, 0xFFFD, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0xFFFD, 0x017E, 0x0178,
];

const C1_1253: [u32; 32] = [
    0x20AC, 0xFFFD, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0xFFFD, 0x2030, 0xFFFD, 0x2039,
    0xFFFD, 0xFFFD, 0xFFFD, 0xFFFD, 0xFFFD, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0xFFFD, 0x2122, 0xFFFD, 0x203A, 0xFFFD, 0xFFFD, 0xFFFD, 0xFFFD,
];

fn cp1252(byte: u8) -> char {
    match byte {
        0x80..=0x9F => char::from_u32(C1_1252[(byte - 0x80) as usize]).unwrap_or('\u{FFFD}'),
        _ => byte as char,
    }
}

/// Windows-1253 (Greek).
fn cp1253(byte: u8) -> char {
    let code = match byte {
        0x80..=0x9F => C1_1253[(byte - 0x80) as usize],
        0xA1 => 0x0385,
        0xA2 => 0x0386,
        0xAA | 0xD2 | 0xFF => 0xFFFD,
        0xAF => 0x2015,
        0xB4 => 0x0384,
        0xB8 => 0x0388,
        0xB9 => 0x0389,
        0xBA => 0x038A,
        0xBC => 0x038C,
        0xBE => 0x038E,
        0xBF => 0x038F,
        0xC0..=0xFE => 0x0390 + u32::from(byte - 0xC0),
        _ => u32::from(byte),
    };
    char::from_u32(code).unwrap_or('\u{FFFD}')
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, DecodeError> {
    if !bytes.len().is_multiple_of(2) {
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
    fn legacy_greek_windows_1253() {
        // "Καλημέρα κόσμε" in Windows-1253.
        let bytes = [
            0xCA, 0xE1, 0xEB, 0xE7, 0xEC, 0xDD, 0xF1, 0xE1, 0x20, 0xEA, 0xFC, 0xF3, 0xEC, 0xE5,
        ];
        assert_eq!(decode_bytes(&bytes).unwrap(), "Καλημέρα κόσμε");
        // Western text with an e-acute stays Western.
        assert_eq!(decode_bytes(b"caf\xE9 au lait").unwrap(), "café au lait");
        assert!(decode_bytes(b"\x00\x01\xFF").is_err());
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
