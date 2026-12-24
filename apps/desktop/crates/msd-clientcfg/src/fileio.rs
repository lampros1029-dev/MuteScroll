//! Reading, backing up and atomically replacing assistant config files (ULTRAPLAN §5.8).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::CfgError;

/// Files larger than this are left alone.
pub const MAX_CONFIG_BYTES: usize = 16 * 1024 * 1024;
/// Backups kept per assistant.
pub const KEEP_BACKUPS: usize = 5;

/// A config file decoded for editing, with what is needed to write it back the same way.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    pub text: String,
    pub bom: bool,
    pub existed: bool,
    pub original: Vec<u8>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Reads and decodes a config file. Refuses UTF-16, invalid UTF-8 and very large files.
pub fn read_config(path: &Path) -> Result<Decoded, CfgError> {
    let original = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Decoded {
                text: String::new(),
                bom: false,
                existed: false,
                original: Vec::new(),
            })
        }
        Err(error) => return Err(CfgError::Io(format!("{}: {error}", path.display()))),
    };
    decode(original)
}

pub fn decode(original: Vec<u8>) -> Result<Decoded, CfgError> {
    if original.len() > MAX_CONFIG_BYTES {
        return Err(CfgError::Unsupported(
            "The file is larger than 16 MB, so MuteScroll Desktop does not change it.".into(),
        ));
    }
    if original.starts_with(&[0xFF, 0xFE]) || original.starts_with(&[0xFE, 0xFF]) {
        return Err(CfgError::Unsupported(
            "The file is saved as UTF-16, so MuteScroll Desktop does not change it.".into(),
        ));
    }
    let nul = original.iter().take(4096).filter(|b| **b == 0).count();
    if nul > 0 {
        return Err(CfgError::Unsupported(
            "The file contains NUL bytes (probably UTF-16), so MuteScroll Desktop does not change it."
                .into(),
        ));
    }
    let (bom, body) = match original.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(rest) => (true, rest),
        None => (false, &original[..]),
    };
    let text = std::str::from_utf8(body)
        .map_err(|_| CfgError::Unsupported("The file is not valid UTF-8.".into()))?
        .to_string();
    Ok(Decoded {
        text,
        bom,
        existed: true,
        original,
    })
}

pub fn encode(text: &str, bom: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 3);
    if bom {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    out.extend_from_slice(text.as_bytes());
    out
}

fn now_stamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}{:09}", now.as_secs(), now.subsec_nanos())
}

/// Copies the current bytes to `backups_dir/<ts>.bak`, keeping the newest [`KEEP_BACKUPS`].
pub fn backup(backups_dir: &Path, bytes: &[u8]) -> Result<PathBuf, CfgError> {
    fs::create_dir_all(backups_dir).map_err(|e| CfgError::Io(e.to_string()))?;
    let path = backups_dir.join(format!("{}.bak", now_stamp()));
    fs::write(&path, bytes).map_err(|e| CfgError::Io(e.to_string()))?;
    let mut existing: Vec<PathBuf> = fs::read_dir(backups_dir)
        .map_err(|e| CfgError::Io(e.to_string()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "bak"))
        .collect();
    existing.sort();
    let extra = existing.len().saturating_sub(KEEP_BACKUPS);
    for old in existing.into_iter().take(extra) {
        let _ = fs::remove_file(old);
    }
    Ok(path)
}

/// How long to retry sharing violations (antivirus, editors).
#[derive(Debug, Clone, Copy)]
pub struct Retry {
    pub total: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            total: Duration::from_secs(15),
        }
    }
}

/// Writes `bytes` to `target` atomically: temp file in the same folder, flush to disk, check the
/// original still hashes to `expected_sha256` (someone else may have saved it meanwhile), then
/// `ReplaceFileW` (keeps the ACL) or `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`.
/// Read-only files are never forced.
pub fn replace_atomically(
    target: &Path,
    bytes: &[u8],
    expected_sha256: Option<&str>,
    retry: Retry,
) -> Result<(), CfgError> {
    let dir = target
        .parent()
        .ok_or_else(|| CfgError::Io("The config path has no folder.".into()))?;
    fs::create_dir_all(dir).map_err(|e| CfgError::Io(e.to_string()))?;
    if let Ok(meta) = fs::metadata(target) {
        if meta.permissions().readonly() {
            return Err(CfgError::ReadOnly(target.display().to_string()));
        }
    }
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".into());
    let temp = dir.join(format!(
        ".{name}.msd-{}-{}.tmp",
        std::process::id(),
        now_stamp()
    ));
    let result = (|| {
        {
            let mut file = fs::File::create(&temp).map_err(|e| CfgError::Io(e.to_string()))?;
            file.write_all(bytes)
                .map_err(|e| CfgError::Io(e.to_string()))?;
            file.sync_all().map_err(|e| CfgError::Io(e.to_string()))?;
        }
        let current = match fs::read(target) {
            Ok(current) => Some(current),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(CfgError::Io(e.to_string())),
        };
        let current_hash = current.as_deref().map(sha256_hex);
        if current_hash.as_deref() != expected_sha256 {
            return Err(CfgError::Changed);
        }
        let started = Instant::now();
        let mut delay = Duration::from_millis(50);
        loop {
            match swap(&temp, target, current.is_some()) {
                Ok(()) => return Ok(()),
                Err(code) if (code == 32 || code == 5) && started.elapsed() < retry.total => {
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(Duration::from_secs(1));
                }
                Err(code) => {
                    return Err(CfgError::Io(format!(
                        "Could not replace {} (Windows error {code}).",
                        target.display()
                    )))
                }
            }
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(windows)]
fn swap(temp: &Path, target: &Path, target_exists: bool) -> Result<(), u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, ReplaceFileW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        REPLACEFILE_IGNORE_MERGE_ERRORS,
    };
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(Some(0)).collect() };
    let (temp_w, target_w) = (wide(temp), wide(target));
    // SAFETY: NUL-terminated wide paths; null optional arguments.
    unsafe {
        if target_exists
            && ReplaceFileW(
                target_w.as_ptr(),
                temp_w.as_ptr(),
                std::ptr::null(),
                REPLACEFILE_IGNORE_MERGE_ERRORS,
                std::ptr::null(),
                std::ptr::null(),
            ) != 0
        {
            return Ok(());
        }
        if MoveFileExW(
            temp_w.as_ptr(),
            target_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        ) != 0
        {
            return Ok(());
        }
        Err(GetLastError())
    }
}

#[cfg(not(windows))]
fn swap(temp: &Path, target: &Path, _target_exists: bool) -> Result<(), u32> {
    fs::rename(temp, target).map_err(|e| e.raw_os_error().unwrap_or(1) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        crate::testutil::scratch(name)
    }

    #[test]
    fn decodes_bom_and_refuses_utf16() {
        let decoded = decode(b"\xEF\xBB\xBF{\"a\":1}".to_vec()).unwrap();
        assert!(decoded.bom);
        assert_eq!(decoded.text, "{\"a\":1}");
        assert_eq!(encode(&decoded.text, true), decoded.original);
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("{}".encode_utf16().flat_map(|u| u.to_le_bytes()))
            .collect();
        assert!(matches!(decode(utf16), Err(CfgError::Unsupported(_))));
        let no_bom: Vec<u8> = "{}".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert!(matches!(decode(no_bom), Err(CfgError::Unsupported(_))));
        assert!(matches!(
            decode(vec![0xC3, 0x28]),
            Err(CfgError::Unsupported(_))
        ));
    }

    #[test]
    fn replaces_atomically_and_detects_concurrent_changes() {
        let dir = temp_dir("replace");
        let target = dir.join("mcp.json");
        replace_atomically(&target, b"one", None, Retry::default()).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"one");
        let hash = sha256_hex(b"one");
        replace_atomically(&target, b"two", Some(&hash), Retry::default()).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"two");
        assert!(matches!(
            replace_atomically(&target, b"three", Some(&hash), Retry::default()),
            Err(CfgError::Changed)
        ));
        assert_eq!(fs::read(&target).unwrap(), b"two");
        let leftovers = fs::read_dir(&dir).unwrap().count();
        assert_eq!(leftovers, 1, "temp files must be cleaned up");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn never_forces_read_only_files() {
        let dir = temp_dir("readonly");
        let target = dir.join("config.toml");
        fs::write(&target, b"x").unwrap();
        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&target, perms.clone()).unwrap();
        let hash = sha256_hex(b"x");
        assert!(matches!(
            replace_atomically(&target, b"y", Some(&hash), Retry::default()),
            Err(CfgError::ReadOnly(_))
        ));
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(&target, perms).unwrap();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn keeps_the_newest_five_backups() {
        let dir = temp_dir("backups");
        for index in 0..8 {
            backup(&dir, format!("v{index}").as_bytes()).unwrap();
        }
        let mut names: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        names.sort();
        assert_eq!(names.len(), KEEP_BACKUPS);
        assert_eq!(fs::read(names.last().unwrap()).unwrap(), b"v7");
        let _ = fs::remove_dir_all(dir);
    }
}
