//! Finds assistants by their well-known folders and CLIs (no admin, no PowerShell).

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::cli::{find_claude, find_on_path};
use crate::writer::ClientId;
use crate::UserDirs;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Detected {
    pub id: String,
    pub label: String,
    pub found: bool,
    /// The config file a file merge would edit, if the assistant uses one.
    pub config: Option<String>,
}

pub fn codex_home(dirs: &UserDirs) -> PathBuf {
    dirs.codex_home
        .clone()
        .unwrap_or_else(|| dirs.home.join(".codex"))
}

/// Claude Desktop's config: the MSIX (Store/packaged) location when that package exists,
/// else the classic `%APPDATA%\Claude` location.
pub fn claude_desktop_config(dirs: &UserDirs) -> PathBuf {
    if let Some(package) = claude_msix_package(&dirs.localappdata) {
        return package
            .join("LocalCache")
            .join("Roaming")
            .join("Claude")
            .join("claude_desktop_config.json");
    }
    dirs.appdata
        .join("Claude")
        .join("claude_desktop_config.json")
}

/// `%LOCALAPPDATA%\Packages\<family>` for Claude Desktop, matched on the package folder name
/// (`Claude_<publisher>` or `AnthropicPBC.Claude_<publisher>`).
fn claude_msix_package(localappdata: &Path) -> Option<PathBuf> {
    let packages = localappdata.join("Packages");
    let mut found: Vec<PathBuf> = std::fs::read_dir(packages)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            (name.starts_with("claude_") || name.starts_with("anthropicpbc.claude_"))
                && entry
                    .path()
                    .join("LocalCache")
                    .join("Roaming")
                    .join("Claude")
                    .is_dir()
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found.into_iter().next()
}

pub fn config_path(client: ClientId, dirs: &UserDirs) -> Option<PathBuf> {
    match client {
        ClientId::ClaudeCode => None,
        ClientId::Codex => Some(codex_home(dirs).join("config.toml")),
        ClientId::Cursor => Some(dirs.home.join(".cursor").join("mcp.json")),
        ClientId::VsCode => Some(dirs.appdata.join("Code").join("User").join("mcp.json")),
        ClientId::ClaudeDesktop => Some(claude_desktop_config(dirs)),
    }
}

pub fn found(client: ClientId, dirs: &UserDirs) -> bool {
    match client {
        ClientId::ClaudeCode => find_claude(dirs).is_some(),
        ClientId::Codex => codex_home(dirs).is_dir() || find_on_path(&dirs.path, "codex").is_some(),
        ClientId::Cursor => dirs.home.join(".cursor").is_dir(),
        ClientId::VsCode => {
            dirs.appdata.join("Code").is_dir() || find_on_path(&dirs.path, "code").is_some()
        }
        ClientId::ClaudeDesktop => {
            dirs.appdata.join("Claude").is_dir()
                || claude_msix_package(&dirs.localappdata).is_some()
        }
    }
}

pub fn detect_all(dirs: &UserDirs) -> Vec<Detected> {
    ClientId::ALL
        .iter()
        .map(|client| Detected {
            id: client.as_str().to_string(),
            label: client.label().to_string(),
            found: found(*client, dirs),
            config: config_path(*client, dirs).map(|p| p.display().to_string()),
        })
        .collect()
}

/// True when Claude Desktop (not the Claude Code CLI) is running.
#[cfg(windows)]
pub fn claude_desktop_running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: toolhelp snapshot walk with properly sized structs; handles are closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut running = false;
        let mut ok = Process32FirstW(snapshot, &mut entry);
        while ok != 0 {
            let len = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
            if name == "claude.exe" {
                let process =
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                let mut path = String::new();
                if !process.is_null() {
                    let mut buffer = vec![0u16; 32_768];
                    let mut size = buffer.len() as u32;
                    if QueryFullProcessImageNameW(
                        process,
                        PROCESS_NAME_WIN32,
                        buffer.as_mut_ptr(),
                        &mut size,
                    ) != 0
                    {
                        path = String::from_utf16_lossy(&buffer[..size as usize]).to_lowercase();
                    }
                    CloseHandle(process);
                }
                // The Claude Code CLI is also claude.exe, under .local\bin or a node folder.
                if !path.contains(r"\.local\bin\") && !path.contains(r"\npm\") {
                    running = true;
                    break;
                }
            }
            ok = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        running
    }
}

#[cfg(not(windows))]
pub fn claude_desktop_running() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_only_inside_the_fake_profile() {
        let root = crate::testutil::scratch("detect");
        let dirs = UserDirs::under(&root);
        assert!(detect_all(&dirs).iter().all(|d| !d.found));
        std::fs::create_dir_all(dirs.home.join(".cursor")).unwrap();
        std::fs::create_dir_all(dirs.home.join(".codex")).unwrap();
        let found: Vec<String> = detect_all(&dirs)
            .into_iter()
            .filter(|d| d.found)
            .map(|d| d.id)
            .collect();
        assert_eq!(found, vec!["codex".to_string(), "cursor".to_string()]);
        for detected in detect_all(&dirs) {
            if let Some(config) = detected.config {
                assert!(config.starts_with(&root.display().to_string()), "{config}");
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn prefers_the_msix_claude_config_when_the_package_exists() {
        let root = crate::testutil::scratch("msix");
        let dirs = UserDirs::under(&root);
        assert_eq!(
            claude_desktop_config(&dirs),
            dirs.appdata
                .join("Claude")
                .join("claude_desktop_config.json")
        );
        let package = dirs
            .localappdata
            .join("Packages")
            .join("Claude_pzs8sxrjxfjjc");
        std::fs::create_dir_all(package.join("LocalCache").join("Roaming").join("Claude")).unwrap();
        assert_eq!(
            claude_desktop_config(&dirs),
            package
                .join("LocalCache")
                .join("Roaming")
                .join("Claude")
                .join("claude_desktop_config.json")
        );
        assert!(found(ClientId::ClaudeDesktop, &dirs));
        let mut codex = dirs.clone();
        codex.codex_home = Some(root.join("codex-home"));
        assert_eq!(
            config_path(ClientId::Codex, &codex),
            Some(root.join("codex-home").join("config.toml"))
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
