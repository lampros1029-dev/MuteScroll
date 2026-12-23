//! Assistant detection by well-known folders. No PowerShell at runtime.

use std::path::{Path, PathBuf};

pub fn cursor_config_hint() -> &'static str {
    ".cursor/mcp.json"
}

pub fn vscode_config_hint() -> &'static str {
    "Code/User/mcp.json"
}

pub fn codex_config_hint() -> &'static str {
    ".codex/config.toml"
}

pub fn claude_desktop_config_hint() -> &'static str {
    "Claude/claude_desktop_config.json"
}

pub fn claude_code_cli_hint() -> &'static str {
    ".local/bin/claude.exe"
}

fn user_profile() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

fn appdata() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

fn exists(path: impl AsRef<Path>) -> bool {
    path.as_ref().exists()
}

pub fn claude_found() -> bool {
    appdata()
        .map(|root| exists(root.join("Claude")))
        .unwrap_or(false)
        || user_profile()
            .map(|root| exists(root.join(claude_code_cli_hint())))
            .unwrap_or(false)
}

pub fn codex_found() -> bool {
    user_profile()
        .map(|root| exists(root.join(".codex")))
        .unwrap_or(false)
}

pub fn cursor_found() -> bool {
    user_profile()
        .map(|root| exists(root.join(".cursor")))
        .unwrap_or(false)
}

pub fn vscode_found() -> bool {
    appdata()
        .map(|root| exists(root.join("Code")))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_stay_under_the_user_profile() {
        assert!(cursor_config_hint().starts_with(".cursor"));
        assert!(codex_config_hint().starts_with(".codex"));
        assert!(claude_desktop_config_hint().contains("Claude"));
        assert!(!claude_code_cli_hint().contains("PowerShell"));
    }
}
