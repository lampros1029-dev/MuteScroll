//! Diagnostics bundle. Stored-only zip so the report can be written without extra crates.
//! Nothing uploads and nothing opens mail.

use crate::logs::redact_line;

pub struct DiagFile {
    pub name: String,
    pub body: String,
}

pub fn preview_notes(files: &[DiagFile]) -> Vec<String> {
    files
        .iter()
        .map(|file| format!("{} ({} bytes)", file.name, file.body.len()))
        .collect()
}

pub fn build_stored_zip(files: &[DiagFile], user_profile: Option<&str>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for file in files {
        let name = file.name.replace('\\', "/");
        let body = redact_line(&file.body, user_profile).into_bytes();
        let offset = out.len() as u32;
        write_local(&mut out, &name, &body);
        write_central(&mut central, &name, &body, offset);
    }
    let central_offset = out.len() as u32;
    out.extend_from_slice(&central);
    write_eocd(
        &mut out,
        files.len() as u16,
        central.len() as u32,
        central_offset,
    );
    out
}

fn write_local(out: &mut Vec<u8>, name: &str, body: &[u8]) {
    out.extend_from_slice(b"PK\x03\x04");
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc32(body).to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(body);
}

fn write_central(out: &mut Vec<u8>, name: &str, body: &[u8], offset: u32) {
    out.extend_from_slice(b"PK\x01\x02");
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc32(body).to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(name.as_bytes());
}

fn write_eocd(out: &mut Vec<u8>, count: u16, central_size: u32, central_offset: u32) {
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (!(crc & 1)).wrapping_add(1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_starts_with_local_header() {
        let zip = build_stored_zip(
            &[DiagFile {
                name: "report.txt".into(),
                body: "Search is ready.".into(),
            }],
            None,
        );
        assert!(zip.starts_with(b"PK\x03\x04"));
        assert!(zip.windows(4).any(|window| window == b"PK\x05\x06"));
    }
}
