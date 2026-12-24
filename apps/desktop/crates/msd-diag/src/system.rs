//! Small system facts for diagnostics.

/// Windows major, minor and build number (RtlGetVersion is not affected by manifests).
pub fn windows_version() -> Option<(u32, u32, u32)> {
    #[cfg(windows)]
    {
        use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
        use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
        // SAFETY: OSVERSIONINFOW is plain data; size is set before the call as required.
        unsafe {
            let mut info: OSVERSIONINFOW = std::mem::zeroed();
            info.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
            if RtlGetVersion(&mut info) == 0 {
                return Some((info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber));
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Whether Windows apps use the dark theme (`HKCU\...\Themes\Personalize`,
/// `AppsUseLightTheme` = 0). `None` when the value is missing (older Windows, other systems).
/// Read once before the window opens, so its background matches the page (ULTRAPLAN 6.1).
pub fn apps_use_dark_theme() -> Option<bool> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{
            RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
        };
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let name = wide("AppsUseLightTheme");
        let mut value: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call; the output
        // buffer is a u32 and `size` holds its length, as RRF_RT_REG_DWORD requires.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut value as *mut u32).cast(),
                &mut size,
            )
        };
        (status == 0).then_some(value == 0)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Civil date (year, month, day) from days since 1970-01-01.
pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year as i32, m as u32, d as u32)
}

/// Today's date as `YYYY-MM-DD` (UTC).
pub fn today_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Wait until process `pid` has ended, at most `timeout`. True when it is gone (or never
/// existed); false when it still runs after the wait.
pub fn wait_for_exit(pid: u32, timeout: std::time::Duration) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        if pid == std::process::id() {
            return false;
        }
        // SAFETY: OpenProcess only takes a pid; a null handle means it is gone or not ours.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if handle.is_null() {
            return true;
        }
        let ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        // SAFETY: `handle` is a valid process handle with SYNCHRONIZE access, closed once.
        let rc = unsafe { WaitForSingleObject(handle, ms) };
        unsafe { CloseHandle(handle) };
        rc == WAIT_OBJECT_0
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, timeout);
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn waits_for_a_process_to_end() {
        use std::time::Duration;
        assert!(!super::wait_for_exit(
            std::process::id(),
            Duration::from_millis(10)
        ));
        // A pid that is not running is gone at once.
        assert!(super::wait_for_exit(
            u32::MAX - 3,
            Duration::from_millis(10)
        ));
        #[cfg(windows)]
        {
            let mut child = std::process::Command::new(std::env::var("ComSpec").unwrap())
                .args(["/d", "/c", "exit 0"])
                .spawn()
                .unwrap();
            assert!(super::wait_for_exit(child.id(), Duration::from_secs(10)));
            let _ = child.wait();
        }
    }

    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_810), (2026, 12, 23));
        assert_eq!(today_iso().len(), 10);
    }

    #[test]
    fn reads_the_windows_build() {
        if cfg!(windows) {
            let (major, _, build) = windows_version().expect("version");
            assert!(major >= 10 && build > 0);
        }
    }

    #[test]
    fn reads_the_app_theme_without_failing() {
        // Windows 10 1809 and later always have the value; the answer depends on this PC.
        if cfg!(windows) {
            assert!(apps_use_dark_theme().is_some());
        } else {
            assert_eq!(apps_use_dark_theme(), None);
        }
    }
}
