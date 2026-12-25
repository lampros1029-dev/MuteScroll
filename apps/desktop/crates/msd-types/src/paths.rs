//! On-disk layout shared by every lane (integrator-owned; additive changes only).
//!
//! Default root: `%LOCALAPPDATA%\MuteScrollDesktop`. Tests and dev runs set `MSD_DATA_ROOT`
//! (for example `D:\msd-dev-data`) so they never touch a user's real data. Only the user's
//! "Move models to another drive" choice changes `components_dir`, through the settings stored
//! in the catalog; callers that know that choice pass it to [`components_dir_in`].

use std::path::{Path, PathBuf};

pub const APP_DIR_NAME: &str = "MuteScrollDesktop";
pub const DATA_ROOT_ENV: &str = "MSD_DATA_ROOT";

/// Root folder for libraries, catalog, components, logs and backups.
pub fn data_root() -> PathBuf {
    if let Some(value) = std::env::var_os(DATA_ROOT_ENV) {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            return PathBuf::from(local).join(APP_DIR_NAME);
        }
    }
    std::env::temp_dir().join(APP_DIR_NAME)
}

/// SQLite corpus (transcripts, segments, chunks, FTS, vectors).
pub fn corpus_db(root: &Path) -> PathBuf {
    root.join("corpus.sqlite")
}

/// SQLite catalog (settings, libraries metadata, chatbots, conversations).
pub fn catalog_db(root: &Path) -> PathBuf {
    root.join("catalog.sqlite")
}

/// Canonical transcript JSON copies (source of truth for rebuilds).
pub fn sources_dir(root: &Path) -> PathBuf {
    root.join("sources")
}

/// Downloaded runtime and model files, unless the user moved them.
pub fn components_dir_in(root: &Path, moved_to: Option<&Path>) -> PathBuf {
    match moved_to {
        Some(dir) => dir.to_path_buf(),
        None => root.join("components"),
    }
}

pub fn logs_dir(root: &Path) -> PathBuf {
    root.join("logs")
}

pub fn backups_dir(root: &Path) -> PathBuf {
    root.join("backups")
}

/// Local diagnostics bundles (never uploaded, never mailed).
pub fn diagnostics_dir(root: &Path) -> PathBuf {
    root.join("diagnostics")
}

/// Stable `bin` folder outside the install dir for the MCP bridge (survives app updates).
pub fn bin_dir(root: &Path) -> PathBuf {
    root.join("bin")
}

/// How long the bridge treats a fresh [`install_handover_marker`] like the installer's setup
/// mutex (the gap between the app stopping its pipe and NSIS reaching `.onInit`).
pub const INSTALL_HANDOVER_HOLD_MS: u64 = 120_000;

/// `state\update-installing`: Unix milliseconds the app wrote just before it stopped its pipe
/// to hand over to an installer. The bridge does not start the app while it is fresh; the app
/// deletes it at its next start.
pub fn install_handover_marker(root: &Path) -> PathBuf {
    root.join("state").join("update-installing")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_under_the_root() {
        let root = Path::new(r"D:\msd-dev-data");
        assert_eq!(corpus_db(root), root.join("corpus.sqlite"));
        assert_eq!(catalog_db(root), root.join("catalog.sqlite"));
        assert_eq!(components_dir_in(root, None), root.join("components"));
        assert_eq!(
            components_dir_in(root, Some(Path::new(r"E:\models"))),
            PathBuf::from(r"E:\models")
        );
    }
}
