//! Folder checks for data, models and backups.
//!
//! OneDrive (and other cloud-synced folders) and network drives are refused: SQLite WAL files
//! and half-synced zips corrupt there. Also reports free space for diagnostics.

use std::path::{Component, Path, PathBuf, Prefix};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationProblem {
    NotAbsolute,
    OneDrive,
    CloudFiles,
    Network,
}

impl LocationProblem {
    pub fn message(&self) -> &'static str {
        match self {
            Self::NotAbsolute => "Choose a folder on this PC.",
            Self::OneDrive => {
                "This folder is in OneDrive. Choose a folder that is not synced, for example on D:."
            }
            Self::CloudFiles => {
                "This folder is synced to the cloud. Choose a folder that is not synced, for example on D:."
            }
            Self::Network => "This folder is on a network drive. Choose a folder on this PC.",
        }
    }

    pub fn message_el(&self) -> &'static str {
        match self {
            Self::NotAbsolute => "Διάλεξε έναν φάκελο σε αυτόν τον υπολογιστή.",
            Self::OneDrive => {
                "Αυτός ο φάκελος είναι στο OneDrive. Διάλεξε έναν φάκελο που δεν συγχρονίζεται, για παράδειγμα στο D:."
            }
            Self::CloudFiles => {
                "Αυτός ο φάκελος συγχρονίζεται με το cloud. Διάλεξε έναν φάκελο που δεν συγχρονίζεται, για παράδειγμα στο D:."
            }
            Self::Network => {
                "Αυτός ο φάκελος είναι σε δίσκο δικτύου. Διάλεξε έναν φάκελο σε αυτόν τον υπολογιστή."
            }
        }
    }
}

/// OneDrive folders from this session's environment (`OneDrive`, `OneDriveConsumer`,
/// `OneDriveCommercial`, and any other `OneDrive*` variable).
pub fn onedrive_roots_from_env() -> Vec<PathBuf> {
    onedrive_roots(
        std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?))),
    )
}

pub fn onedrive_roots(vars: impl Iterator<Item = (String, String)>) -> Vec<PathBuf> {
    vars.filter(|(key, value)| {
        key.to_ascii_lowercase().starts_with("onedrive") && !value.is_empty()
    })
    .map(|(_, value)| PathBuf::from(value))
    .collect()
}

/// Check a folder (it does not need to exist yet).
pub fn location_problem(path: &Path) -> Option<LocationProblem> {
    location_problem_with(path, &onedrive_roots_from_env())
}

pub fn location_problem_with(path: &Path, onedrive_roots: &[PathBuf]) -> Option<LocationProblem> {
    if !is_absolute_windows(path) {
        return Some(LocationProblem::NotAbsolute);
    }
    if is_unc(path) {
        return Some(LocationProblem::Network);
    }
    let lower = path.to_string_lossy().to_lowercase().replace('/', "\\");
    for root in onedrive_roots {
        let root = root.to_string_lossy().to_lowercase().replace('/', "\\");
        let root = root.trim_end_matches('\\');
        if !root.is_empty() && (lower == root || lower.starts_with(&format!("{root}\\"))) {
            return Some(LocationProblem::OneDrive);
        }
    }
    if path.components().any(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .to_lowercase()
            .starts_with("onedrive")
    }) {
        return Some(LocationProblem::OneDrive);
    }
    if is_cloud_file(path) {
        return Some(LocationProblem::CloudFiles);
    }
    if is_remote_drive(path) {
        return Some(LocationProblem::Network);
    }
    None
}

fn is_absolute_windows(path: &Path) -> bool {
    if path.is_absolute() {
        return true;
    }
    // On non-Windows test hosts, accept `X:\...` spellings too.
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
        || text.starts_with("\\\\")
}

fn is_unc(path: &Path) -> bool {
    if let Some(Component::Prefix(prefix)) = path.components().next() {
        return matches!(
            prefix.kind(),
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::DeviceNS(..)
        );
    }
    let text = path.to_string_lossy();
    text.starts_with("\\\\") && !text.starts_with("\\\\?\\") && !text.starts_with("\\\\.\\")
}

/// Cloud Files placeholders (OneDrive, and other sync clients built on it) carry recall or pin
/// attributes. Checks the folder or its nearest existing parent.
fn is_cloud_file(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const RECALL_ON_OPEN: u32 = 0x0004_0000;
        const PINNED: u32 = 0x0008_0000;
        const UNPINNED: u32 = 0x0010_0000;
        const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        let mut current = Some(path);
        while let Some(dir) = current {
            if let Ok(meta) = std::fs::metadata(dir) {
                let attrs = meta.file_attributes();
                return attrs & (RECALL_ON_OPEN | PINNED | UNPINNED | RECALL_ON_DATA_ACCESS) != 0;
            }
            current = dir.parent();
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

fn drive_root(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let text = text.strip_prefix("\\\\?\\").unwrap_or(&text);
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("{}:\\", &text[..1]))
    } else {
        None
    }
}

fn is_remote_drive(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        const DRIVE_REMOTE: u32 = 4;
        let Some(root) = drive_root(path) else {
            return false;
        };
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
        unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_REMOTE }
    }
    #[cfg(not(windows))]
    {
        let _ = drive_root(path);
        false
    }
}

/// Free bytes available to this user on the drive that holds `path` (or its nearest parent).
pub fn free_bytes(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let mut current = Some(path);
        while let Some(dir) = current {
            if dir.exists() {
                let wide: Vec<u16> = dir
                    .as_os_str()
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let mut free: u64 = 0;
                // SAFETY: valid NUL-terminated path; out pointers are valid or null.
                let ok = unsafe {
                    GetDiskFreeSpaceExW(
                        wide.as_ptr(),
                        &mut free,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
                return if ok != 0 { Some(free) } else { None };
            }
            current = dir.parent();
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots() -> Vec<PathBuf> {
        onedrive_roots(
            vec![
                ("OneDrive".to_string(), r"C:\Users\Ada\OneDrive".to_string()),
                (
                    "OneDriveCommercial".to_string(),
                    r"C:\Users\Ada\Contoso Ltd".to_string(),
                ),
                ("PATH".to_string(), r"C:\Windows".to_string()),
            ]
            .into_iter(),
        )
    }

    #[test]
    fn refuses_onedrive_and_network_folders() {
        let roots = roots();
        assert_eq!(roots.len(), 2);
        assert_eq!(
            location_problem_with(Path::new(r"C:\Users\Ada\OneDrive\Backups"), &roots),
            Some(LocationProblem::OneDrive)
        );
        assert_eq!(
            location_problem_with(Path::new(r"c:\users\ada\contoso ltd\x"), &roots),
            Some(LocationProblem::OneDrive)
        );
        assert_eq!(
            location_problem_with(Path::new(r"E:\OneDrive - Work\x"), &roots),
            Some(LocationProblem::OneDrive)
        );
        assert_eq!(
            location_problem_with(Path::new(r"\\nas\share\backups"), &roots),
            Some(LocationProblem::Network)
        );
        assert_eq!(
            location_problem_with(Path::new(r"\\?\UNC\nas\share"), &roots),
            Some(LocationProblem::Network)
        );
        assert_eq!(
            location_problem_with(Path::new(r"backups"), &roots),
            Some(LocationProblem::NotAbsolute)
        );
    }

    #[test]
    fn accepts_local_folders() {
        let roots = roots();
        assert_eq!(
            location_problem_with(Path::new(r"D:\msd-tmp\shell\backups"), &roots),
            None
        );
        assert_eq!(
            location_problem_with(Path::new(r"C:\Users\Ada\OneDriveNot"), &[]),
            Some(LocationProblem::OneDrive)
        );
        assert!(free_bytes(Path::new(r"D:\msd-tmp")).is_some_and(|free| free > 0));
        assert!(LocationProblem::Network.message().contains("network drive"));
    }
}
