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
    if let Some(package) = claude_msix_package(&dirs.localappdata, &dirs.packages) {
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

/// Package families Claude Desktop is known to ship under (`Packages\<family>`).
pub const CLAUDE_FAMILIES: &[&str] = &["Claude_pzs8sxrjxfjjc"];

fn is_claude_family(name: &str) -> bool {
    let name = name.to_lowercase();
    name.starts_with("claude_") || name.starts_with("anthropicpbc.claude_")
}

/// Where the MSIX package of Claude Desktop is looked up (ULTRAPLAN §5.8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packages {
    /// Windows' packaging API (`GetPackagesByPackageFamily`); when it cannot answer, a package
    /// folder Claude has written to counts as installed.
    System,
    /// Tests: exactly these families are installed for this user.
    Installed(Vec<String>),
    /// The packaging API is not available: only the folder scan.
    FoldersOnly,
}

impl Packages {
    /// `Some(true)` installed, `Some(false)` not installed, `None` when nobody can tell.
    pub fn installed(&self, family: &str) -> Option<bool> {
        match self {
            Self::System => system_package_installed(family),
            Self::Installed(families) => {
                Some(families.iter().any(|f| f.eq_ignore_ascii_case(family)))
            }
            Self::FoldersOnly => None,
        }
    }
}

/// Asks Windows whether any package of `family` is installed for the current user.
#[cfg(windows)]
pub fn system_package_installed(family: &str) -> Option<bool> {
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
    use windows_sys::Win32::Storage::Packaging::Appx::GetPackagesByPackageFamily;
    let wide: Vec<u16> = family.encode_utf16().chain(Some(0)).collect();
    let mut count = 0u32;
    let mut length = 0u32;
    // SAFETY: a NUL-terminated name and zero-sized buffers: the call only reports how many
    // packages there are (ERROR_INSUFFICIENT_BUFFER when there is at least one).
    let status = unsafe {
        GetPackagesByPackageFamily(
            wide.as_ptr(),
            &mut count,
            std::ptr::null_mut(),
            &mut length,
            std::ptr::null_mut(),
        )
    };
    match status {
        ERROR_SUCCESS => Some(count > 0),
        ERROR_INSUFFICIENT_BUFFER => Some(true),
        _ => None,
    }
}

#[cfg(not(windows))]
pub fn system_package_installed(_family: &str) -> Option<bool> {
    None
}

/// `%LOCALAPPDATA%\Packages\<family>` for Claude Desktop. Candidates are the known families
/// and the package folders named `Claude_<publisher>` or `AnthropicPBC.Claude_<publisher>`; the
/// packaging API says which one is installed. When it cannot answer, the folder scan decides:
/// the first candidate whose `LocalCache\Roaming\Claude` folder exists.
pub fn claude_msix_package(localappdata: &Path, packages: &Packages) -> Option<PathBuf> {
    let root = localappdata.join("Packages");
    let mut families: Vec<String> = CLAUDE_FAMILIES.iter().map(|f| f.to_string()).collect();
    if let Ok(entries) = std::fs::read_dir(&root) {
        let mut scanned: Vec<String> = entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_dir())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| is_claude_family(name))
            .collect();
        scanned.sort();
        for name in scanned {
            match families.iter().position(|f| f.eq_ignore_ascii_case(&name)) {
                // Keep the folder's own spelling.
                Some(at) => families[at] = name,
                None => families.push(name),
            }
        }
    }
    families.into_iter().find_map(|family| {
        let folder = root.join(&family);
        match packages.installed(&family) {
            Some(true) => Some(folder),
            Some(false) => None,
            None => folder
                .join("LocalCache")
                .join("Roaming")
                .join("Claude")
                .is_dir()
                .then_some(folder),
        }
    })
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
                || claude_msix_package(&dirs.localappdata, &dirs.packages).is_some()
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

    fn msix_config(package: &Path) -> PathBuf {
        package
            .join("LocalCache")
            .join("Roaming")
            .join("Claude")
            .join("claude_desktop_config.json")
    }

    #[test]
    fn the_packaging_api_decides_which_claude_package_is_installed() {
        let root = crate::testutil::scratch("msix-api");
        let mut dirs = UserDirs::under(&root);
        let packages = dirs.localappdata.join("Packages");
        let classic = dirs
            .appdata
            .join("Claude")
            .join("claude_desktop_config.json");
        // A leftover folder of an uninstalled package, with Claude's data still in it.
        let stale = packages.join("AnthropicPBC.Claude_oldoldold0000");
        std::fs::create_dir_all(stale.join("LocalCache").join("Roaming").join("Claude")).unwrap();
        // The installed package has not been started yet, so it has no Claude folder yet.
        let fresh = packages.join("Claude_pzs8sxrjxfjjc");
        std::fs::create_dir_all(&fresh).unwrap();

        // The API says the known family is installed: its folder, never the stale one.
        dirs.packages = Packages::Installed(vec!["claude_PZS8SXRJXFJJC".into()]);
        assert_eq!(claude_desktop_config(&dirs), msix_config(&fresh));
        assert!(found(ClientId::ClaudeDesktop, &dirs));

        // A family only the folder scan knows, confirmed by the API.
        dirs.packages = Packages::Installed(vec!["AnthropicPBC.Claude_oldoldold0000".into()]);
        assert_eq!(claude_desktop_config(&dirs), msix_config(&stale));

        // Nothing installed: the stale folder does not count, the classic path is used.
        dirs.packages = Packages::Installed(Vec::new());
        assert_eq!(claude_desktop_config(&dirs), classic);
        assert!(!found(ClientId::ClaudeDesktop, &dirs));

        // The API cannot answer: the folder scan picks the folder Claude wrote to.
        dirs.packages = Packages::FoldersOnly;
        assert_eq!(claude_desktop_config(&dirs), msix_config(&stale));
        let _ = std::fs::remove_dir_all(root);
    }

    /// The real packaging API on this PC: a family that cannot exist is "not installed", and at
    /// least one of this user's own package folders is "installed". Reads folder names only.
    #[cfg(windows)]
    #[test]
    fn the_real_packaging_api_answers() {
        assert_eq!(
            system_package_installed("MuteScroll.NotAPackage_0000000000000"),
            Some(false)
        );
        let Some(local) = std::env::var_os("LOCALAPPDATA") else {
            return;
        };
        let families: Vec<String> = std::fs::read_dir(PathBuf::from(local).join("Packages"))
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .filter(|name| name.contains('_') && !name.contains(' '))
                    .take(40)
                    .collect()
            })
            .unwrap_or_default();
        if families.is_empty() {
            eprintln!("skipped: this user has no package folders");
            return;
        }
        assert!(
            families
                .iter()
                .any(|family| system_package_installed(family) == Some(true)),
            "none of {families:?} is reported installed"
        );
    }
}
