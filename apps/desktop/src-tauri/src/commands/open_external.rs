//! Open a link in the browser or one of the app's own folders in Explorer.
//!
//! Links: `https` only, no user name or password, no custom port; the host must be
//! mutescroll.xyz or a public video link host that passes the seek-url host rules (the same
//! check the website uses). Folders: only the app's own data folders, by name, never a path
//! from the page. Opening uses ShellExecute through the opener plugin (no PowerShell).

use std::path::PathBuf;

use msd_types::paths;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use crate::setup::{data_root, models_dir_override};

const MAX_URL_LEN: usize = 2048;

/// Check a link. Returns the normalized URL to open.
pub fn allowed_url(raw: &str) -> Result<String, String> {
    if raw.chars().any(|c| c.is_control()) {
        return Err("This link can't be opened.".to_string());
    }
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_URL_LEN {
        return Err("This link can't be opened.".to_string());
    }
    let url = tauri::Url::parse(raw).map_err(|_| "This link can't be opened.".to_string())?;
    if url.scheme() != "https" {
        return Err("Only https links can be opened.".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return Err("This link can't be opened.".to_string());
    }
    let host = url
        .host_str()
        .map(|h| h.to_ascii_lowercase())
        .ok_or_else(|| "This link can't be opened.".to_string())?;
    let own_site = host == "mutescroll.xyz" || host == "www.mutescroll.xyz";
    // The app's own release pages (update notes, "Reinstall previous version"), nothing else
    // on that host.
    let own_releases = host == "github.com"
        && (url.path() == "/lampros1029-dev/MuteScroll-Desktop/releases"
            || url
                .path()
                .starts_with("/lampros1029-dev/MuteScroll-Desktop/releases/"));
    if own_site || own_releases || msd_export::has_seek_form(url.as_str()) {
        Ok(url.to_string())
    } else {
        Err("This link can't be opened from MuteScroll Desktop. Copy it instead.".to_string())
    }
}

/// The app's own folders that Help and Settings may show in Explorer.
pub fn folder_path(name: &str) -> Option<PathBuf> {
    let root = data_root();
    Some(match name {
        "data" => root.to_path_buf(),
        "logs" => paths::logs_dir(root),
        "diagnostics" => paths::diagnostics_dir(root),
        "backups" => paths::backups_dir(root),
        "exports" => root.join("exports"),
        "models" => paths::components_dir_in(root, models_dir_override().as_deref()),
        // The model files themselves ("Show in folder" on a model row).
        "model-files" => {
            paths::components_dir_in(root, models_dir_override().as_deref()).join("models")
        }
        // The answer engine in use: the installer's copy in the app folder, or the downloaded one.
        "runtime" => crate::commands::components::manager()
            .get(msd_components::RUNTIME_ID)
            .ok()
            .and_then(|row| row.folder)
            .map(PathBuf::from)?,
        _ => return None,
    })
}

#[tauri::command(async)]
pub fn open_external(
    app: AppHandle,
    url: Option<String>,
    folder: Option<String>,
) -> Result<bool, String> {
    if let Some(name) = folder {
        let path = folder_path(&name).ok_or_else(|| "That folder can't be opened.".to_string())?;
        std::fs::create_dir_all(&path).map_err(|err| err.to_string())?;
        app.opener()
            .open_path(path.to_string_lossy(), None::<&str>)
            .map_err(|err| format!("The folder could not be opened: {err}"))?;
        return Ok(true);
    }
    let url = allowed_url(&url.unwrap_or_default())?;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|err| format!("The link could not be opened: {err}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_https_on_allowed_hosts() {
        assert_eq!(
            allowed_url("https://mutescroll.xyz/desktop").as_deref(),
            Ok("https://mutescroll.xyz/desktop")
        );
        assert!(allowed_url("https://www.mutescroll.xyz/privacy").is_ok());
        assert!(allowed_url("https://youtu.be/abc123?t=5").is_ok());
        // The app's own release pages, and nothing else on github.com.
        assert!(allowed_url(crate::update::RELEASES_PAGE).is_ok());
        assert!(allowed_url(
            "https://github.com/lampros1029-dev/MuteScroll-Desktop/releases/tag/desktop-v0.2.0"
        )
        .is_ok());
        for bad in [
            "https://github.com/lampros1029-dev/MuteScroll-Desktop",
            "https://github.com/lampros1029-dev/MuteScroll-Desktop/releasesX",
            // the code repository is private and is not the downloads repository
            "https://github.com/lampros1029-dev/MuteScroll/releases",
            "https://github.com/someone/else/releases",
            "http://mutescroll.xyz/",
            "https://mutescroll.xyz.evil.example/",
            "https://evil.example/?u=https://mutescroll.xyz",
            "https://user:pw@mutescroll.xyz/",
            "https://mutescroll.xyz:8443/",
            "file:///C:/Windows/System32/cmd.exe",
            "javascript:alert(1)",
            "mutescroll-desktop://open?transcript=a",
            "ms-settings:privacy",
            "https://mutescroll.xyz/\n",
            "",
        ] {
            assert!(allowed_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn folders_are_named_not_paths() {
        assert!(folder_path("logs").unwrap().ends_with("logs"));
        assert!(folder_path("diagnostics").unwrap().ends_with("diagnostics"));
        assert!(folder_path(r"C:\Windows").is_none());
        assert!(folder_path("..").is_none());
    }
}
