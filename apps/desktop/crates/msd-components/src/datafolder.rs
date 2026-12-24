//! Telling the uninstaller about a moved models folder (`installer/hooks.nsh`).
//!
//! When the user moves the models to another folder, the app writes the marker file
//! [`DATA_MARKER`] there and the folder's path to `HKCU\Software\MuteScroll\Desktop`, value
//! `ModelsRoot`. The uninstaller ends `llama-server.exe` in `<ModelsRoot>\runtime\*` and, when
//! the user ticks "Also delete my libraries and downloaded models", deletes the folder only if
//! it holds the marker (never a drive root or a profile folder).
//!
//! The marker is written only into a folder that is ours: new, empty before the move, or
//! already marked. A folder that already held other files gets no marker, so the uninstaller
//! keeps it (and the user's files in it).

use std::path::{Path, PathBuf};

/// Same name as `MSD_DATA_MARKER` in `installer/hooks.nsh`.
pub const DATA_MARKER: &str = ".mutescroll-desktop-data";
/// Same key as `MSD_REGKEY` in `installer/hooks.nsh` (under `HKEY_CURRENT_USER`).
pub const REG_KEY: &str = r"Software\MuteScroll\Desktop";
/// The value `un.MsdResolveDataRoot` reads.
pub const MODELS_ROOT_VALUE: &str = "ModelsRoot";

const MARKER_TEXT: &str = "MuteScroll Desktop data folder. The uninstaller deletes a folder only when it holds this file.\r\n";

/// True when `dir` does not exist or has no entries.
pub fn is_empty_or_missing(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_none(),
        Err(_) => !dir.exists(),
    }
}

pub fn has_marker(dir: &Path) -> bool {
    dir.join(DATA_MARKER).is_file()
}

/// Write the marker into `dir` when `ours` (see the module notes). Returns whether `dir` holds
/// the marker afterwards.
pub fn mark(dir: &Path, ours: bool) -> std::io::Result<bool> {
    if has_marker(dir) {
        return Ok(true);
    }
    if !ours {
        return Ok(false);
    }
    std::fs::write(dir.join(DATA_MARKER), MARKER_TEXT)?;
    Ok(true)
}

/// After the models left `old`: remove our marker when nothing else is left there, then the
/// empty folder itself. A folder with anything else in it is kept as it is.
pub fn release(old: &Path) {
    if !has_marker(old) {
        return;
    }
    let only_marker = std::fs::read_dir(old)
        .map(|entries| {
            entries
                .flatten()
                .all(|e| e.file_name().to_string_lossy() == DATA_MARKER)
        })
        .unwrap_or(false);
    if only_marker {
        let _ = std::fs::remove_file(old.join(DATA_MARKER));
        let _ = std::fs::remove_dir(old);
    }
}

/// Write `ModelsRoot` under `HKCU\<key>` (the app passes [`REG_KEY`]; tests pass their own).
pub fn record_models_root(key: &str, root: &Path) -> Result<(), String> {
    reg::write_string(key, MODELS_ROOT_VALUE, &root.display().to_string())
}

/// `ModelsRoot` under `HKCU\<key>`, if set.
pub fn read_models_root(key: &str) -> Option<PathBuf> {
    reg::read_string(key, MODELS_ROOT_VALUE).map(PathBuf::from)
}

/// Delete `HKCU\<key>` and everything under it (test cleanup).
#[doc(hidden)]
pub fn delete_key(key: &str) -> Result<(), String> {
    reg::delete_tree(key)
}

#[cfg(windows)]
mod reg {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn write_string(key: &str, value: &str, data: &str) -> Result<(), String> {
        let (k, v, d) = (wide(key), wide(value), wide(data));
        let mut handle: HKEY = std::ptr::null_mut();
        // SAFETY: NUL-terminated wide strings; `handle` receives the opened key.
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut handle,
                std::ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!("could not open the registry key (error {rc})"));
        }
        // SAFETY: `handle` is open; `d` is a NUL-terminated wide string of `len` bytes.
        let len = (d.len() * 2) as u32;
        let rc = unsafe { RegSetValueExW(handle, v.as_ptr(), 0, REG_SZ, d.as_ptr().cast(), len) };
        // SAFETY: `handle` was opened above and is closed once.
        unsafe { RegCloseKey(handle) };
        if rc != ERROR_SUCCESS {
            return Err(format!("could not write the registry value (error {rc})"));
        }
        Ok(())
    }

    pub fn read_string(key: &str, value: &str) -> Option<String> {
        let (k, v) = (wide(key), wide(value));
        let mut buf = vec![0u16; 4096];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: NUL-terminated wide strings; `buf` holds `size` bytes.
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                v.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let chars = (size as usize / 2).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..chars]))
    }

    pub fn delete_tree(key: &str) -> Result<(), String> {
        let k = wide(key);
        // SAFETY: NUL-terminated wide string.
        let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("could not delete the registry key (error {rc})"))
        }
    }
}

#[cfg(not(windows))]
mod reg {
    pub fn write_string(_: &str, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    pub fn read_string(_: &str, _: &str) -> Option<String> {
        None
    }
    pub fn delete_tree(_: &str) -> Result<(), String> {
        Ok(())
    }
}

/// A registry key only tests use (`HKCU\Software\MuteScrollDesktopTest-<name>-<pid>`, never
/// under the app's own key), deleted with everything in it when dropped.
#[doc(hidden)]
pub struct TestKey(pub String);

impl TestKey {
    pub fn new(name: &str) -> Self {
        let key = Self(format!(
            r"Software\MuteScrollDesktopTest-{name}-{}",
            std::process::id()
        ));
        let _ = delete_key(&key.0);
        key
    }
}

impl Drop for TestKey {
    fn drop(&mut self) {
        let _ = delete_key(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = crate::scratch_dir().join(format!("datafolder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn marks_only_folders_that_are_ours() {
        let dir = scratch("mark");
        let fresh = dir.join("fresh");
        assert!(is_empty_or_missing(&fresh));
        std::fs::create_dir_all(&fresh).unwrap();
        assert!(is_empty_or_missing(&fresh));
        assert!(mark(&fresh, true).unwrap());
        let text = std::fs::read_to_string(fresh.join(DATA_MARKER)).unwrap();
        assert!(text.contains("The uninstaller deletes a folder only when it holds this file."));

        // A folder with the user's own files gets no marker.
        let busy = dir.join("busy");
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join("notes.txt"), "mine").unwrap();
        assert!(!is_empty_or_missing(&busy));
        assert!(!mark(&busy, false).unwrap());
        assert!(!has_marker(&busy));

        // Releasing: a folder with only the marker goes away; one with other files stays.
        release(&fresh);
        assert!(!fresh.exists());
        std::fs::write(busy.join(DATA_MARKER), MARKER_TEXT).unwrap();
        release(&busy);
        assert!(busy.join("notes.txt").is_file() && has_marker(&busy));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[test]
    fn records_models_root_in_a_test_key_and_cleans_up() {
        let key = TestKey::new("unit");
        assert_eq!(read_models_root(&key.0), None);
        let root = PathBuf::from(r"E:\Μοντέλα\MuteScroll models");
        record_models_root(&key.0, &root).unwrap();
        assert_eq!(read_models_root(&key.0), Some(root.clone()));
        record_models_root(&key.0, Path::new(r"F:\Models")).unwrap();
        assert_eq!(read_models_root(&key.0), Some(PathBuf::from(r"F:\Models")));
        let name = key.0.clone();
        drop(key);
        assert_eq!(read_models_root(&name), None, "the test key was deleted");
    }

    #[test]
    fn names_match_the_uninstaller() {
        let hooks = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer/hooks.nsh"),
        )
        .unwrap();
        assert!(hooks.contains(&format!(r#"!define MSD_DATA_MARKER "{DATA_MARKER}""#)));
        assert!(hooks.contains(&format!(r#"!define MSD_REGKEY "{REG_KEY}""#)));
        assert!(hooks.contains(&format!(
            r#"ReadRegStr $MsdModelsRoot HKCU "${{MSD_REGKEY}}" "{MODELS_ROOT_VALUE}""#
        )));
        assert!(hooks.contains(r#"Push "$MsdModelsRoot\runtime""#));
    }
}
