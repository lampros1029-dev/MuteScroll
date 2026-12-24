//! Connects assistants on this PC to MuteScroll Desktop (ULTRAPLAN §5.8).
//!
//! Preference order: the vendor's own one-click flow (Cursor and VS Code install links, the
//! Claude Desktop `.mcpb` bundle), then the vendor CLI (Claude Code), then a careful file merge
//! (Codex `config.toml`, Cursor `mcp.json`, VS Code `mcp.json`, Claude Desktop config). Every
//! file write backs up, journals, replaces atomically, touches only the `mutescroll-library`
//! key, and can be undone. The exact entry is always shown before anything is written.
//! The app never edits `~/.claude.json`. Hosted MCP stays frozen; this is the desktop server.

pub mod catalog;
pub mod cli;
pub mod detect;
pub mod fileio;
pub mod journal;
pub mod jsonedit;
pub mod mcpb;
pub mod tomledit;
pub mod writer;

#[doc(hidden)]
pub mod testutil;

use std::path::PathBuf;

pub use cli::{find_claude, CommandRunner, RunOutput, SystemRunner};
pub use detect::{detect_all, Detected};
pub use journal::{Journal, JournalEntry};
pub use writer::{
    apply_claude_code, apply_merge, plan, undo, unregister_all, Applied, ApplyOptions, ClientId,
    Method, Plan, UndoOutcome, UnregisterReport,
};

pub const SERVER_KEY: &str = "mutescroll-library";
pub const MANAGED_BY: &str = "mutescroll-desktop";
pub const MARKER_ARG: &str = "--managed-by=mutescroll-desktop";
pub const BRIDGE_FILE_NAME: &str = "mutescroll-desktop-mcp.exe";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CfgError {
    Io(String),
    /// The file format is not one we edit (UTF-16, too large, not UTF-8, inline tables).
    Unsupported(String),
    /// The file does not parse; nothing was written.
    Parse(String),
    ReadOnly(String),
    /// The file changed while we were writing; nothing was written.
    Changed,
    /// An entry with our key exists without our marker; the user must confirm replacing it.
    ForeignEntry(String),
    /// The assistant is running and must be closed first (Claude Desktop file fallback).
    ClientRunning(String),
    /// The assistant or its CLI was not found.
    NotFound(String),
    /// The vendor CLI failed.
    Cli(String),
}

impl CfgError {
    /// Text the app shows. Every message says what to do next.
    pub fn message(&self) -> String {
        match self {
            Self::Io(reason) => format!("The file could not be changed: {reason}"),
            Self::Unsupported(reason) => format!("{reason} Copy the entry and add it yourself."),
            Self::Parse(reason) => format!(
                "The file has an error ({reason}), so nothing was changed. Open the file, fix it or copy the entry in yourself."
            ),
            Self::ReadOnly(path) => format!(
                "{path} is read-only, so nothing was changed. Copy the entry and add it yourself."
            ),
            Self::Changed => "The file changed while MuteScroll Desktop was writing it, so nothing was changed. Try again.".to_string(),
            Self::ForeignEntry(path) => format!(
                "{path} already has an entry named mutescroll-library that MuteScroll Desktop did not write. Confirm to replace it."
            ),
            Self::ClientRunning(name) => format!("Quit {name} completely, then try again."),
            Self::NotFound(what) => format!("{what} was not found on this PC."),
            Self::Cli(reason) => format!("The assistant's command failed: {reason}"),
        }
    }
}

/// The user folders config paths are resolved against. Tests point these at a temp folder,
/// so no test ever touches a real assistant config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDirs {
    /// `%USERPROFILE%`
    pub home: PathBuf,
    /// `%APPDATA%` (Roaming)
    pub appdata: PathBuf,
    /// `%LOCALAPPDATA%`
    pub localappdata: PathBuf,
    /// `CODEX_HOME`, when set (else `home\.codex`).
    pub codex_home: Option<PathBuf>,
    /// `PATH` entries searched for vendor CLIs.
    pub path: Vec<PathBuf>,
}

impl UserDirs {
    pub fn from_system() -> Self {
        let var = |key: &str| std::env::var_os(key).map(PathBuf::from).unwrap_or_default();
        Self {
            home: var("USERPROFILE"),
            appdata: var("APPDATA"),
            localappdata: var("LOCALAPPDATA"),
            codex_home: std::env::var_os("CODEX_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            path: std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default(),
        }
    }

    /// A fake profile under `root` (tests).
    pub fn under(root: &std::path::Path) -> Self {
        Self {
            home: root.join("home"),
            appdata: root.join("home").join("AppData").join("Roaming"),
            localappdata: root.join("home").join("AppData").join("Local"),
            codex_home: None,
            path: Vec::new(),
        }
    }
}
