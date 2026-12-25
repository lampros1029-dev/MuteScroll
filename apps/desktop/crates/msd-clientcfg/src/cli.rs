//! Vendor CLIs. Claude Code is connected with its own `claude mcp add`; the app never edits
//! `~/.claude.json`. Commands run directly (never through PowerShell); `.cmd` shims are run
//! the way Rust's standard library runs batch files.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{UserDirs, MARKER_ARG, SERVER_KEY};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

pub trait CommandRunner {
    fn run(&self, program: &Path, args: &[String]) -> Result<RunOutput, String>;
}

/// Runs real processes without a console window.
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, program: &Path, args: &[String]) -> Result<RunOutput, String> {
        let mut command = Command::new(program);
        command.args(args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let output = command.output().map_err(|e| e.to_string())?;
        Ok(RunOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// `claude` on PATH (`claude.exe`, then `claude.cmd`), then `%USERPROFILE%\.local\bin\claude.exe`.
pub fn find_claude(dirs: &UserDirs) -> Option<PathBuf> {
    find_on_path(&dirs.path, "claude").or_else(|| {
        let local = dirs.home.join(".local").join("bin").join("claude.exe");
        local.is_file().then_some(local)
    })
}

pub fn find_on_path(path: &[PathBuf], name: &str) -> Option<PathBuf> {
    for dir in path {
        for ext in ["exe", "cmd"] {
            let candidate = dir.join(format!("{name}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn claude_add_args(bridge: &str) -> Vec<String> {
    [
        "mcp",
        "add",
        "--scope",
        "user",
        "--transport",
        "stdio",
        SERVER_KEY,
        "--",
        bridge,
        "stdio",
        MARKER_ARG,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

pub fn claude_remove_args() -> Vec<String> {
    ["mcp", "remove", "--scope", "user", SERVER_KEY]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

pub fn claude_get_args() -> Vec<String> {
    ["mcp", "get", SERVER_KEY]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// The command line shown in "Show what will change".
pub fn claude_add_display(bridge: &str) -> String {
    format!(
        "claude mcp add --scope user --transport stdio {SERVER_KEY} -- \"{bridge}\" stdio {MARKER_ARG}"
    )
}

/// `codex` on PATH: `codex.exe`, then the `codex.cmd` shim npm installs.
pub fn find_codex(dirs: &UserDirs) -> Option<PathBuf> {
    find_on_path(&dirs.path, "codex")
}

/// `codex mcp add mutescroll-library -- <bridge> stdio --managed-by=mutescroll-desktop`. Each
/// value is one argument; nothing is joined into a command line here.
pub fn codex_add_args(bridge: &str) -> Vec<String> {
    ["mcp", "add", SERVER_KEY, "--", bridge, "stdio", MARKER_ARG]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

pub fn codex_remove_args() -> Vec<String> {
    ["mcp", "remove", SERVER_KEY]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// The command line shown in "Show what will change".
pub fn codex_add_display(bridge: &str) -> String {
    format!("codex mcp add {SERVER_KEY} -- \"{bridge}\" stdio {MARKER_ARG}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_claude_on_path_or_in_local_bin() {
        let root = crate::testutil::scratch("cli");
        let mut dirs = UserDirs::under(&root);
        assert!(find_claude(&dirs).is_none());
        let bin = root.join("npm");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude.cmd"), "@echo off\r\n").unwrap();
        dirs.path = vec![root.join("missing"), bin.clone()];
        assert_eq!(find_claude(&dirs), Some(bin.join("claude.cmd")));
        dirs.path.clear();
        let local = dirs.home.join(".local").join("bin");
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(local.join("claude.exe"), b"MZ").unwrap();
        assert_eq!(find_claude(&dirs), Some(local.join("claude.exe")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn add_command_uses_user_scope_and_our_marker() {
        let args = claude_add_args(r"C:\b\mutescroll-desktop-mcp.exe");
        assert_eq!(
            args[..7],
            [
                "mcp",
                "add",
                "--scope",
                "user",
                "--transport",
                "stdio",
                "mutescroll-library"
            ]
        );
        assert_eq!(args.last().unwrap(), MARKER_ARG);
        assert!(!claude_add_display("x").contains(".claude.json"));
    }
}
