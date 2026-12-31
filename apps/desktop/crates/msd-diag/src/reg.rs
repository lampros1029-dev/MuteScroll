//! Small `HKEY_CURRENT_USER` string helpers for the app's own key (`Software\MuteScroll\Desktop`,
//! the same key the installer reads). Every function takes the key, so tests pass a throw-away
//! key and delete it; they never write the real one.

/// The app's key under `HKEY_CURRENT_USER` (same as `MSD_REGKEY` in `installer/hooks.nsh`).
pub const APP_KEY: &str = r"Software\MuteScroll\Desktop";
/// The moved data folder (read by the installer, the uninstaller and the bridge).
pub const DATA_ROOT_VALUE: &str = "DataRoot";

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteKeyW, RegDeleteTreeW,
        RegFlushKey, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        RRF_RT_REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Written through to the disk: the old data folder is deleted right after the new one is
    /// recorded here.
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
                KEY_SET_VALUE | KEY_QUERY_VALUE,
                std::ptr::null(),
                &mut handle,
                std::ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!("could not open the registry key (error {rc})"));
        }
        let len = (d.len() * 2) as u32;
        // SAFETY: `handle` is open; `d` is a NUL-terminated wide string of `len` bytes.
        let rc = unsafe { RegSetValueExW(handle, v.as_ptr(), 0, REG_SZ, d.as_ptr().cast(), len) };
        // SAFETY: `handle` was opened above and is closed once.
        unsafe {
            RegFlushKey(handle);
            RegCloseKey(handle);
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("could not write the registry value (error {rc})"));
        }
        Ok(())
    }

    pub fn read_string(key: &str, value: &str) -> Option<String> {
        let (k, v) = (wide(key), wide(value));
        let mut buf = vec![0u16; 4096];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: `buf` holds `size` bytes; the strings are NUL-terminated.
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
        let text = String::from_utf16_lossy(&buf[..chars]);
        let text = text.trim_end_matches('\0').trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    pub fn delete_value(key: &str, value: &str) -> Result<(), String> {
        let (k, v) = (wide(key), wide(value));
        // SAFETY: NUL-terminated wide strings.
        let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr()) };
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("could not delete the registry value (error {rc})"))
        }
    }

    /// Subkeys and values under `key`, or `None` when it does not exist.
    pub fn counts(key: &str) -> Option<(u32, u32)> {
        let k = wide(key);
        let mut handle: HKEY = std::ptr::null_mut();
        // SAFETY: NUL-terminated name; `handle` receives the opened key.
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut handle,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let (mut subkeys, mut values) = (0u32, 0u32);
        // SAFETY: `handle` is open; unused out pointers are null.
        let rc = unsafe {
            RegQueryInfoKeyW(
                handle,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
                &mut subkeys,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut values,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        // SAFETY: opened above, closed once.
        unsafe { RegCloseKey(handle) };
        (rc == ERROR_SUCCESS).then_some((subkeys, values))
    }

    /// Deletes `key` only when it has no subkeys and no values.
    pub fn delete_if_empty(key: &str) -> Result<bool, String> {
        if counts(key) != Some((0, 0)) {
            return Ok(false);
        }
        let k = wide(key);
        // SAFETY: NUL-terminated wide string. RegDeleteKeyW refuses a key with subkeys.
        let rc = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, k.as_ptr()) };
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
            Ok(rc == ERROR_SUCCESS)
        } else {
            Err(format!("could not delete the registry key (error {rc})"))
        }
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
mod imp {
    pub fn write_string(_key: &str, _value: &str, _data: &str) -> Result<(), String> {
        Err("the registry exists on Windows only".to_string())
    }
    pub fn read_string(_key: &str, _value: &str) -> Option<String> {
        None
    }
    pub fn delete_value(_key: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }
    pub fn delete_tree(_key: &str) -> Result<(), String> {
        Ok(())
    }
    pub fn counts(_key: &str) -> Option<(u32, u32)> {
        None
    }
    pub fn delete_if_empty(_key: &str) -> Result<bool, String> {
        Ok(false)
    }
}

pub use imp::{counts, delete_if_empty, delete_tree, delete_value, read_string, write_string};

/// The parent of every test key (`Software\MuteScroll\DesktopTest-*`) and of the real one.
pub const PARENT_KEY: &str = r"Software\MuteScroll";

/// Test cleanup: delete a throw-away `Software\MuteScroll\DesktopTest-*` key, then
/// `Software\MuteScroll` too when that was left empty (writing the test key created it on a PC
/// without the app, R1-W3-06). The real `Desktop` key is never touched: with it, the parent is
/// not empty.
pub fn delete_test_key(key: &str) -> Result<(), String> {
    if !key.starts_with(r"Software\MuteScroll\DesktopTest-") {
        return Err(format!("{key} is not a test key"));
    }
    delete_tree(key)?;
    delete_if_empty(PARENT_KEY).map(|_| ())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn round_trip_under_a_throw_away_key() {
        let key = format!(
            r"Software\MuteScroll\DesktopTest-diag-{}",
            std::process::id()
        );
        assert_eq!(read_string(&key, DATA_ROOT_VALUE), None);
        write_string(&key, DATA_ROOT_VALUE, r"E:\Μουσική\MuteScroll").unwrap();
        assert_eq!(
            read_string(&key, DATA_ROOT_VALUE).as_deref(),
            Some(r"E:\Μουσική\MuteScroll")
        );
        delete_value(&key, DATA_ROOT_VALUE).unwrap();
        assert_eq!(read_string(&key, DATA_ROOT_VALUE), None);
        delete_value(&key, DATA_ROOT_VALUE).unwrap();
        let parent_before = counts(PARENT_KEY);
        delete_test_key(&key).unwrap();
        assert_eq!(counts(&key), None);
        // No empty parent is left behind (another test may have its own key there right now).
        if parent_before == Some((1, 0)) {
            assert!(
                counts(PARENT_KEY).is_none_or(|(subkeys, _)| subkeys > 0),
                "no empty Software\\MuteScroll left"
            );
        }
        assert!(delete_test_key(APP_KEY).is_err(), "never the real key");
        assert_ne!(key, APP_KEY);
    }
}
