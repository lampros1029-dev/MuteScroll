//! Keeps `DATA_ROOT\bin\mutescroll-desktop-mcp.exe` (the path assistant configs point at) equal
//! to the bridge bundled next to the app (ULTRAPLAN §5.2). The folder survives app updates. A
//! running copy cannot be overwritten, but Windows lets it be renamed: the old file moves to
//! `bin\old\` and is deleted at the next start. The installer never kills the bridge.

use std::fs;
use std::path::{Path, PathBuf};

use msd_clientcfg::fileio::sha256_hex;
use msd_clientcfg::BRIDGE_FILE_NAME;

pub fn needs_replace(installed_hash: &str, bundled_hash: &str) -> bool {
    !installed_hash.is_empty() && installed_hash != bundled_hash
}

/// The bridge shipped with the app (install folder, or the cargo target folder in development).
pub fn bundled_bridge() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join(BRIDGE_FILE_NAME);
    path.is_file().then_some(path)
}

pub fn installed_bridge(data_root: &Path) -> PathBuf {
    msd_types::paths::bin_dir(data_root).join(BRIDGE_FILE_NAME)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    Installed,
    Updated,
    Unchanged,
}

/// Copies `bundled` into `bin_dir`, renaming a different running copy into `bin_dir\old`.
pub fn install(bundled: &Path, bin_dir: &Path) -> Result<InstallOutcome, String> {
    fs::create_dir_all(bin_dir).map_err(|e| e.to_string())?;
    let old_dir = bin_dir.join("old");
    if let Ok(entries) = fs::read_dir(&old_dir) {
        for entry in entries.flatten() {
            let _ = fs::remove_file(entry.path());
        }
    }
    let target = bin_dir.join(BRIDGE_FILE_NAME);
    let new_bytes = fs::read(bundled).map_err(|e| e.to_string())?;
    let bundled_hash = sha256_hex(&new_bytes);
    let outcome = match fs::read(&target) {
        Ok(current) if !needs_replace(&sha256_hex(&current), &bundled_hash) => {
            return Ok(InstallOutcome::Unchanged)
        }
        Ok(_) => {
            fs::create_dir_all(&old_dir).map_err(|e| e.to_string())?;
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            fs::rename(
                &target,
                old_dir.join(format!("{BRIDGE_FILE_NAME}.{stamp}.old")),
            )
            .map_err(|e| format!("could not move the running bridge aside: {e}"))?;
            InstallOutcome::Updated
        }
        Err(_) => InstallOutcome::Installed,
    };
    let temp = bin_dir.join(format!("{BRIDGE_FILE_NAME}.new"));
    fs::write(&temp, &new_bytes).map_err(|e| e.to_string())?;
    fs::rename(&temp, &target).map_err(|e| e.to_string())?;
    Ok(outcome)
}

/// Called after the pipe starts; failures are logged, never fatal.
pub fn install_quietly() {
    let Some(bundled) = bundled_bridge() else {
        tracing::warn!("no bundled {BRIDGE_FILE_NAME} next to the app");
        return;
    };
    let bin = msd_types::paths::bin_dir(crate::setup::data_root());
    match install(&bundled, &bin) {
        Ok(outcome) => tracing::info!(?outcome, "assistant bridge in {}", bin.display()),
        Err(err) => tracing::warn!("assistant bridge not installed: {err}"),
    }
}

/// The bridge path written into assistant configs: the stable copy in `DATA_ROOT\bin`
/// (installed on demand), else the bundled one.
pub fn config_bridge_path() -> Result<PathBuf, String> {
    let installed = installed_bridge(crate::setup::data_root());
    if let Some(bundled) = bundled_bridge() {
        install(&bundled, installed.parent().unwrap_or(Path::new(".")))?;
        return Ok(installed);
    }
    if installed.is_file() {
        return Ok(installed);
    }
    Err(format!(
        "{BRIDGE_FILE_NAME} is missing. Reinstall MuteScroll Desktop."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        msd_clientcfg::testutil::scratch(name)
    }

    #[test]
    fn installs_updates_and_moves_a_running_copy_aside() {
        let root = scratch("bridge-update");
        let bundled = root.join("bundle").join(BRIDGE_FILE_NAME);
        fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        fs::write(&bundled, b"v1").unwrap();
        let bin = root.join("bin");
        assert_eq!(install(&bundled, &bin).unwrap(), InstallOutcome::Installed);
        assert_eq!(install(&bundled, &bin).unwrap(), InstallOutcome::Unchanged);
        // Hold the installed file open the way a running bridge would.
        let running = fs::File::open(bin.join(BRIDGE_FILE_NAME)).unwrap();
        fs::write(&bundled, b"v2").unwrap();
        assert_eq!(install(&bundled, &bin).unwrap(), InstallOutcome::Updated);
        assert_eq!(fs::read(bin.join(BRIDGE_FILE_NAME)).unwrap(), b"v2");
        assert_eq!(fs::read_dir(bin.join("old")).unwrap().count(), 1);
        drop(running);
        fs::write(&bundled, b"v3").unwrap();
        install(&bundled, &bin).unwrap();
        // The next start cleans bin\old (the v2 copy may be moved aside again).
        assert!(fs::read_dir(bin.join("old")).unwrap().count() <= 1);
        assert!(needs_replace("a", "b"));
        assert!(!needs_replace("", "b"));
        let _ = fs::remove_dir_all(root);
    }
}
