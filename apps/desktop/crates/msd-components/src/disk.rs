//! Free-space preflight and disk-full detection.

use std::path::Path;

/// Windows `ERROR_DISK_FULL` and `ERROR_HANDLE_DISK_FULL`.
pub const ERROR_DISK_FULL: i32 = 112;
pub const ERROR_HANDLE_DISK_FULL: i32 = 39;
/// Windows `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION` (antivirus scanning a new file).
pub const ERROR_SHARING_VIOLATION: i32 = 32;
pub const ERROR_LOCK_VIOLATION: i32 = 33;
pub const ERROR_ACCESS_DENIED: i32 = 5;

const GIB: u64 = 1 << 30;

/// Space a download needs: what is left to fetch, plus 10% of the file, plus 1 GiB.
pub fn required_free(total: u64, already_have: u64) -> u64 {
    total.saturating_sub(already_have) + total / 10 + GIB
}

pub fn is_disk_full(err: &std::io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(ERROR_DISK_FULL) | Some(ERROR_HANDLE_DISK_FULL)
    ) || err.kind() == std::io::ErrorKind::StorageFull
}

pub fn is_sharing_violation(err: &std::io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(ERROR_SHARING_VIOLATION) | Some(ERROR_LOCK_VIOLATION) | Some(ERROR_ACCESS_DENIED)
    )
}

/// Bytes free for the current user on the volume that holds `path` (or its nearest existing parent).
pub fn free_bytes(path: &Path) -> Option<u64> {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            return None;
        }
    }
    free_bytes_impl(&probe)
}

#[cfg(windows)]
fn free_bytes_impl(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_to_caller = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    // SAFETY: `wide` is a NUL-terminated UTF-16 path; the out pointers are valid u64s.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_to_caller,
            &mut total,
            &mut total_free,
        )
    };
    (ok != 0).then_some(free_to_caller)
}

#[cfg(not(windows))]
fn free_bytes_impl(_path: &Path) -> Option<u64> {
    None
}

/// Human size for messages ("1.3 GB").
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_space_includes_margin() {
        assert_eq!(required_free(1000, 0), 1000 + 100 + GIB);
        assert_eq!(required_free(1000, 400), 600 + 100 + GIB);
        assert_eq!(required_free(1000, 5000), 100 + GIB);
    }

    #[test]
    fn free_space_is_known_for_an_existing_folder() {
        let here = std::env::current_dir().unwrap();
        if cfg!(windows) {
            assert!(free_bytes(&here.join("does-not-exist-yet")).unwrap() > 0);
        }
    }

    #[test]
    fn disk_full_codes() {
        assert!(is_disk_full(&std::io::Error::from_raw_os_error(112)));
        assert!(!is_disk_full(&std::io::Error::from_raw_os_error(2)));
        assert!(is_sharing_violation(&std::io::Error::from_raw_os_error(32)));
        assert_eq!(human_size(1_280_835_840), "1.3 GB");
        assert_eq!(human_size(512), "512 B");
    }
}
