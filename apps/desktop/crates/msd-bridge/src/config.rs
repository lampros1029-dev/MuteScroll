//! Where the bridge finds the pipe, the app and the data folder.

use std::path::{Path, PathBuf};
use std::time::Duration;

pub const APP_EXE_NAME: &str = "MuteScrollDesktop.exe";
pub const PIPE_PREFIX: &str = r"\\.\pipe\mutescroll-library-";
/// Registry values written by the installer (lane L7, `installer/hooks.nsh`).
pub const REG_KEY: &str = r"Software\MuteScroll\Desktop";

/// Overrides for tests and development runs.
pub const ENV_PIPE_NAME: &str = "MSD_PIPE_NAME";
pub const ENV_APP_EXE: &str = "MSD_APP_EXE";
pub const ENV_NO_LAUNCH: &str = "MSD_BRIDGE_NO_LAUNCH";
pub const ENV_STARTUP_MS: &str = "MSD_BRIDGE_STARTUP_MS";
pub const ENV_RECONNECT_MS: &str = "MSD_BRIDGE_RECONNECT_MS";

#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub pipe_name: String,
    /// Where `MuteScrollDesktop.exe` may be, in order. Also the images the pipe server may have.
    pub app_candidates: Vec<PathBuf>,
    /// Start the app (`--headless`) when the pipe is absent.
    pub launch: bool,
    /// How long to wait for the pipe at startup (ULTRAPLAN §5.2: 8 s).
    pub startup_wait: Duration,
    /// How long to try to reconnect after the pipe breaks (30 s).
    pub reconnect_wait: Duration,
    /// Refuse a pipe server whose image is not one of `app_candidates`.
    pub strict_server_check: bool,
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn env_ms(key: &str, default: u64) -> Duration {
    Duration::from_millis(
        env_nonempty(key)
            .and_then(|v| v.parse().ok())
            .unwrap_or(default),
    )
}

pub fn pipe_name_for_sid(sid: &str) -> String {
    format!("{PIPE_PREFIX}{sid}")
}

#[cfg(windows)]
fn registry(value: &str) -> Option<String> {
    crate::win::hkcu_string(REG_KEY, value)
}

#[cfg(not(windows))]
fn registry(_value: &str) -> Option<String> {
    None
}

impl BridgeConfig {
    pub fn from_env() -> Result<Self, String> {
        let pipe_name = match env_nonempty(ENV_PIPE_NAME) {
            Some(name) => name,
            None => {
                #[cfg(windows)]
                {
                    pipe_name_for_sid(
                        &crate::win::current_user_sid()
                            .map_err(|e| format!("Could not read the user SID: {e}"))?,
                    )
                }
                #[cfg(not(windows))]
                {
                    return Err("MuteScroll Desktop runs on Windows.".to_string());
                }
            }
        };
        let mut app_candidates = Vec::new();
        if let Some(path) = env_nonempty(ENV_APP_EXE) {
            app_candidates.push(PathBuf::from(path));
        }
        if let Some(dir) = registry("InstallPath") {
            app_candidates.push(Path::new(&dir).join(APP_EXE_NAME));
        }
        if let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
        {
            app_candidates.push(dir.join(APP_EXE_NAME));
        }
        Ok(Self {
            pipe_name,
            app_candidates,
            launch: env_nonempty(ENV_NO_LAUNCH).is_none(),
            startup_wait: env_ms(ENV_STARTUP_MS, 8_000),
            reconnect_wait: env_ms(ENV_RECONNECT_MS, 30_000),
            strict_server_check: !cfg!(feature = "dev-unsigned"),
        })
    }

    /// The first candidate that exists on disk.
    pub fn app_exe(&self) -> Option<PathBuf> {
        self.app_candidates
            .iter()
            .find(|path| path.is_file())
            .cloned()
    }

    /// True when `image` is one of the app paths (case-insensitive, canonicalized when possible).
    pub fn is_trusted_server(&self, image: &Path) -> bool {
        let wanted = normalize(image);
        self.app_candidates
            .iter()
            .any(|candidate| normalize(candidate) == wanted)
    }
}

fn normalize(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().replace('/', "\\");
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_lowercase()
}

/// Data folder for the assistant-config journal: `MSD_DATA_ROOT`, the installer's
/// `DataRoot`, then `%LOCALAPPDATA%\MuteScrollDesktop`.
pub fn data_root() -> PathBuf {
    if std::env::var_os(msd_types::paths::DATA_ROOT_ENV).is_some_and(|v| !v.is_empty()) {
        return msd_types::paths::data_root();
    }
    if let Some(dir) = registry("DataRoot") {
        return PathBuf::from(dir);
    }
    msd_types::paths::data_root()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_server_compares_paths_case_insensitively() {
        let config = BridgeConfig {
            pipe_name: pipe_name_for_sid("S-1-5-21-1"),
            app_candidates: vec![PathBuf::from(r"C:\Apps\MuteScroll\MuteScrollDesktop.exe")],
            launch: false,
            startup_wait: Duration::from_millis(1),
            reconnect_wait: Duration::from_millis(1),
            strict_server_check: true,
        };
        assert_eq!(config.pipe_name, r"\\.\pipe\mutescroll-library-S-1-5-21-1");
        assert!(config.is_trusted_server(Path::new(r"c:\apps\mutescroll\MUTESCROLLDESKTOP.EXE")));
        assert!(!config.is_trusted_server(Path::new(r"C:\Temp\MuteScrollDesktop.exe")));
        assert!(config.app_exe().is_none());
    }
}
