//! Library backup zip. Sources and the catalog stay on this PC. Models are excluded.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::engine::Engine;

const MANIFEST_NAME: &str = "manifest.json";

pub fn backup_summary(engine: &Engine) -> String {
    json!({ "transcripts": engine.transcript_count() }).to_string()
}

pub fn default_backup_path() -> PathBuf {
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(base)
            .join("MuteScrollDesktop")
            .join("exports")
            .join("libraries-backup.zip");
    }
    std::env::temp_dir().join("mutescroll-libraries-backup.zip")
}

pub fn create_backup(engine: &Engine, dest: &Path) -> Result<PathBuf, String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let transcripts = engine.stored_transcripts();
    for (index, transcript) in transcripts.iter().enumerate() {
        let name = format!("sources/{index:04}.json");
        let bytes = serde_json::to_vec_pretty(transcript).map_err(|err| err.to_string())?;
        files.push((name, bytes));
    }
    if let Some(dir) = engine.sources_dir() {
        if dir.is_dir() {
            for entry in fs::read_dir(dir).map_err(|err| err.to_string())? {
                let entry = entry.map_err(|err| err.to_string())?;
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                    continue;
                }
                let name = format!(
                    "sources/{}",
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("source.json")
                );
                if files.iter().any(|(existing, _)| existing == &name) {
                    continue;
                }
                files.push((name, fs::read(&path).map_err(|err| err.to_string())?));
            }
        }
    }
    if let Some(catalog) = engine.catalog() {
        let catalog_path = catalog.path();
        if catalog_path.is_file() {
            files.push((
                "catalog.sqlite".into(),
                fs::read(catalog_path).map_err(|err| err.to_string())?,
            ));
        }
    }
    let manifest = json!({
        "version": 1,
        "created_at": now_ms(),
        "transcripts": transcripts.len(),
        "models_included": false,
    });
    files.push((
        MANIFEST_NAME.into(),
        serde_json::to_vec_pretty(&manifest).map_err(|err| err.to_string())?,
    ));
    write_stored_zip(dest, &files)?;
    Ok(dest.to_path_buf())
}

pub fn restore_backup(engine: &mut Engine, src: &Path) -> Result<usize, String> {
    let files = read_stored_zip(src)?;
    let manifest = files
        .iter()
        .find(|(name, _)| name == MANIFEST_NAME)
        .ok_or_else(|| "Backup manifest is missing.".to_string())?;
    let parsed: serde_json::Value =
        serde_json::from_slice(&manifest.1).map_err(|err| err.to_string())?;
    if parsed.get("version").and_then(|value| value.as_u64()) != Some(1) {
        return Err("Backup manifest version is not supported.".to_string());
    }
    let mut restored = 0usize;
    for (name, bytes) in files {
        if !name.starts_with("sources/") || !name.ends_with(".json") {
            continue;
        }
        let file_name = name.rsplit('/').next().unwrap_or("source.json");
        let payload = restore_payload(file_name, &bytes)?;
        engine.import_bytes(&payload.0, payload.1.as_bytes())?;
        restored += 1;
    }
    Ok(restored)
}

fn restore_payload(file_name: &str, bytes: &[u8]) -> Result<(String, String), String> {
    if let Ok(transcript) = serde_json::from_slice::<msd_types::CanonicalTranscript>(bytes) {
        let mut lines = vec![transcript.title.clone()];
        for segment in transcript.segments {
            let stamp = segment
                .start_ms
                .map(|ms| {
                    let total = ms / 1000;
                    format!("[{:02}:{:02}] ", total / 60, total % 60)
                })
                .unwrap_or_default();
            lines.push(format!("{stamp}{}", segment.text));
        }
        let txt_name = file_name.trim_end_matches(".json").to_string() + ".txt";
        return Ok((txt_name, lines.join("\n")));
    }
    let text = String::from_utf8(bytes.to_vec()).map_err(|err| err.to_string())?;
    Ok((file_name.to_string(), text))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn write_stored_zip(path: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    let mut out = File::create(path).map_err(|err| err.to_string())?;
    let mut central = Vec::new();
    let mut offset = 0u32;
    for (name, data) in files {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let mut local = Vec::new();
        local.extend_from_slice(&0x04034b50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name_bytes);
        out.write_all(&local).map_err(|err| err.to_string())?;
        out.write_all(data).map_err(|err| err.to_string())?;

        let mut entry = Vec::new();
        entry.extend_from_slice(&0x02014b50u32.to_le_bytes());
        entry.extend_from_slice(&20u16.to_le_bytes());
        entry.extend_from_slice(&20u16.to_le_bytes());
        entry.extend_from_slice(&0u16.to_le_bytes());
        entry.extend_from_slice(&0u16.to_le_bytes());
        entry.extend_from_slice(&0u16.to_le_bytes());
        entry.extend_from_slice(&0u16.to_le_bytes());
        entry.extend_from_slice(&crc.to_le_bytes());
        entry.extend_from_slice(&(data.len() as u32).to_le_bytes());
        entry.extend_from_slice(&(data.len() as u32).to_le_bytes());
        entry.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        entry.extend_from_slice(&0u16.to_le_bytes());
        entry.extend_from_slice(&0u16.to_le_bytes());
        entry.extend_from_slice(&0u16.to_le_bytes());
        entry.extend_from_slice(&0u16.to_le_bytes());
        entry.extend_from_slice(&0u32.to_le_bytes());
        entry.extend_from_slice(&offset.to_le_bytes());
        entry.extend_from_slice(name_bytes);
        central.extend_from_slice(&entry);
        offset = offset
            .checked_add(local.len() as u32 + data.len() as u32)
            .ok_or_else(|| "Backup zip is too large.".to_string())?;
    }
    let central_offset = offset;
    out.write_all(&central).map_err(|err| err.to_string())?;
    let mut end = Vec::new();
    end.extend_from_slice(&0x06054b50u32.to_le_bytes());
    end.extend_from_slice(&0u16.to_le_bytes());
    end.extend_from_slice(&0u16.to_le_bytes());
    end.extend_from_slice(&(files.len() as u16).to_le_bytes());
    end.extend_from_slice(&(files.len() as u16).to_le_bytes());
    end.extend_from_slice(&(central.len() as u32).to_le_bytes());
    end.extend_from_slice(&central_offset.to_le_bytes());
    end.extend_from_slice(&0u16.to_le_bytes());
    out.write_all(&end).map_err(|err| err.to_string())?;
    Ok(())
}

fn read_stored_zip(path: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|err| err.to_string())?
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    let mut files = Vec::new();
    let mut cursor = 0usize;
    while cursor + 30 <= bytes.len() {
        let sig = u32::from_le_bytes(bytes[cursor..cursor + 4].try_into().unwrap());
        if sig != 0x04034b50 {
            break;
        }
        let method = u16::from_le_bytes(bytes[cursor + 8..cursor + 10].try_into().unwrap());
        if method != 0 {
            return Err("Backup zip uses an unsupported compression method.".to_string());
        }
        let size = u32::from_le_bytes(bytes[cursor + 18..cursor + 22].try_into().unwrap()) as usize;
        let name_len =
            u16::from_le_bytes(bytes[cursor + 26..cursor + 28].try_into().unwrap()) as usize;
        let extra_len =
            u16::from_le_bytes(bytes[cursor + 28..cursor + 30].try_into().unwrap()) as usize;
        let name_start = cursor + 30;
        let data_start = name_start + name_len + extra_len;
        let data_end = data_start + size;
        if data_end > bytes.len() {
            return Err("Backup zip is truncated.".to_string());
        }
        let name = String::from_utf8(bytes[name_start..name_start + name_len].to_vec())
            .map_err(|err| err.to_string())?;
        files.push((name, bytes[data_start..data_end].to_vec()));
        cursor = data_end;
    }
    if files.is_empty() {
        return Err("Backup zip is empty.".to_string());
    }
    Ok(files)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;

    #[test]
    fn backup_round_trip_keeps_transcripts() {
        let mut engine = Engine::new();
        engine
            .import_bytes(
                "clip.txt",
                b"[00:12] We kept the words as they were said.\n",
            )
            .unwrap();
        let dir = std::env::temp_dir().join(format!("msd-backup-{}", now_ms()));
        fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("libraries-backup.zip");
        create_backup(&engine, &zip).unwrap();
        let mut restored = Engine::new();
        let count = restore_backup(&mut restored, &zip).unwrap();
        assert_eq!(count, 1);
        assert_eq!(restored.transcript_count(), 1);
        let _ = fs::remove_dir_all(dir);
    }
}
