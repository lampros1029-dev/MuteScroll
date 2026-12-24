//! Per-assistant connect, undo and uninstall cleanup.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cli::{
    claude_add_args, claude_add_display, claude_get_args, claude_remove_args, codex_add_args,
    codex_add_display, codex_remove_args, find_claude, find_codex, CommandRunner, SystemRunner,
};
use crate::detect::{claude_desktop_running, config_path};
use crate::fileio::{backup, encode, read_config, replace_atomically, sha256_hex, Retry};
use crate::journal::{clients_dir, Journal, JournalEntry};
use crate::{jsonedit, tomledit, CfgError, UserDirs, MARKER_ARG, SERVER_KEY};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClientId {
    ClaudeCode,
    Codex,
    Cursor,
    #[serde(rename = "vscode")]
    VsCode,
    ClaudeDesktop,
}

impl ClientId {
    pub const ALL: [ClientId; 5] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::Cursor,
        Self::VsCode,
        Self::ClaudeDesktop,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::VsCode => "vscode",
            Self::ClaudeDesktop => "claude-desktop",
        }
    }

    /// Accepts the ids above, plus `claude` (the UI's Claude card is Claude Code).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_lowercase().as_str() {
            "claude-code" | "claude" | "claudecode" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            "cursor" => Some(Self::Cursor),
            "vscode" | "vs-code" | "code" => Some(Self::VsCode),
            "claude-desktop" | "claudedesktop" => Some(Self::ClaudeDesktop),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::VsCode => "VS Code",
            Self::ClaudeDesktop => "Claude Desktop",
        }
    }

    /// `clientInfo.name` values this assistant sends, approved when the user connects it in
    /// the app (other names still get the "Allow «X»?" question).
    pub fn client_info_names(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode => &["claude-code"],
            Self::Codex => &["codex-mcp-client", "codex"],
            Self::Cursor => &["cursor-vscode", "cursor"],
            Self::VsCode => &["visual studio code", "vscode"],
            Self::ClaudeDesktop => &["claude-ai", "claude desktop"],
        }
    }

    fn json_parents(self) -> &'static [&'static str] {
        match self {
            Self::VsCode => &["servers"],
            _ => &["mcpServers"],
        }
    }

    /// VS Code's `mcp.json` is JSONC; the others are strict JSON.
    fn allows_comments(self) -> bool {
        matches!(self, Self::VsCode)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// The vendor CLI adds the entry (Claude Code; Codex when its CLI is on PATH).
    Cli,
    /// We merge our entry into the config file (Codex without its CLI).
    FileMerge,
    /// The vendor's install link shows its own consent (Cursor, VS Code).
    Deeplink,
    /// The vendor opens our `.mcpb` bundle (Claude Desktop).
    Bundle,
}

/// What Connect would do, for "Show what will change".
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    pub client: String,
    pub label: String,
    pub method: Method,
    /// Exact entry, block or command line that will be added.
    pub entry: String,
    /// Config file edited (or the fallback file for deeplinks and bundles).
    pub target: Option<String>,
    /// Install link (Cursor, VS Code).
    pub url: Option<String>,
    /// Command line (Claude Code).
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Applied {
    pub client: String,
    pub path: Option<String>,
    pub backup: Option<String>,
    /// False when the entry was already exactly right.
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UndoOutcome {
    pub client: String,
    pub restored_backup: bool,
    pub removed_entry: bool,
    pub deleted_file: bool,
}

pub struct ApplyOptions {
    /// Replace an entry named `mutescroll-library` that lacks our marker (after the user agreed).
    pub replace_foreign: bool,
    pub retry: Retry,
    /// Claude Desktop must be fully closed before its file is edited.
    pub claude_running: fn() -> bool,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self {
            replace_foreign: false,
            retry: Retry::default(),
            claude_running: claude_desktop_running,
        }
    }
}

const ORDER: &[&str] = &["type", "command", "args"];

pub fn stdio_entry(client: ClientId, bridge: &str) -> Value {
    let args = json!(["stdio", MARKER_ARG]);
    match client {
        ClientId::ClaudeDesktop => json!({"command": bridge, "args": args}),
        _ => json!({"type": "stdio", "command": bridge, "args": args}),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn pretty_entry(client: ClientId, bridge: &str) -> String {
    jsonedit::set_member(
        "{}",
        false,
        client.json_parents(),
        SERVER_KEY,
        &stdio_entry(client, bridge),
        ORDER,
    )
    .unwrap_or_default()
}

fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// `cursor://anysphere.cursor-deeplink/mcp/install?name=…&config=<base64 JSON>`.
pub fn cursor_deeplink(bridge: &str) -> String {
    let config = format!(
        "{{\"type\":\"stdio\",\"command\":{},\"args\":[\"stdio\",\"{MARKER_ARG}\"]}}",
        Value::String(bridge.to_string())
    );
    format!(
        "cursor://anysphere.cursor-deeplink/mcp/install?name={SERVER_KEY}&config={}",
        encode_component(&base64(config.as_bytes()))
    )
}

/// `vscode:mcp/install?<url-encoded JSON>` opens VS Code's own review page.
pub fn vscode_install_url(bridge: &str) -> String {
    let config = format!(
        "{{\"name\":\"{SERVER_KEY}\",\"type\":\"stdio\",\"command\":{},\"args\":[\"stdio\",\"{MARKER_ARG}\"]}}",
        Value::String(bridge.to_string())
    );
    format!("vscode:mcp/install?{}", encode_component(&config))
}

pub fn plan(client: ClientId, bridge: &str, dirs: &UserDirs) -> Plan {
    let target = config_path(client, dirs).map(|p| p.display().to_string());
    let base = Plan {
        client: client.as_str().to_string(),
        label: client.label().to_string(),
        method: Method::FileMerge,
        entry: String::new(),
        target,
        url: None,
        command: None,
    };
    match client {
        ClientId::ClaudeCode => {
            let command = claude_add_display(bridge);
            Plan {
                method: Method::Cli,
                entry: command.clone(),
                command: Some(command),
                ..base
            }
        }
        ClientId::Codex if find_codex(dirs).is_some() => {
            let command = codex_add_display(bridge);
            Plan {
                method: Method::Cli,
                entry: command.clone(),
                command: Some(command),
                ..base
            }
        }
        ClientId::Codex => Plan {
            entry: tomledit::entry_preview(bridge),
            ..base
        },
        ClientId::Cursor => Plan {
            method: Method::Deeplink,
            entry: pretty_entry(client, bridge),
            url: Some(cursor_deeplink(bridge)),
            ..base
        },
        ClientId::VsCode => Plan {
            method: Method::Deeplink,
            entry: pretty_entry(client, bridge),
            url: Some(vscode_install_url(bridge)),
            ..base
        },
        ClientId::ClaudeDesktop => Plan {
            method: Method::Bundle,
            entry: pretty_entry(client, bridge),
            ..base
        },
    }
}

fn has_marker(entry: &Value) -> bool {
    entry
        .get("args")
        .and_then(Value::as_array)
        .map(|args| args.iter().any(|a| a.as_str() == Some(MARKER_ARG)))
        .unwrap_or(false)
}

/// The file text with our entry set. Errors when the file cannot be edited safely.
pub fn merged_text(
    client: ClientId,
    text: &str,
    bridge: &str,
    replace_foreign: bool,
) -> Result<String, CfgError> {
    match client {
        ClientId::ClaudeCode => Err(CfgError::Unsupported(
            "Claude Code is connected with its own command.".into(),
        )),
        ClientId::Codex => tomledit::set_entry(text, bridge, replace_foreign),
        _ => {
            let comments = client.allows_comments();
            let parsed = jsonedit::parse(text, comments).map_err(|e| CfgError::Parse(e.0))?;
            if let Some(existing) = jsonedit::get_member(&parsed, client.json_parents(), SERVER_KEY)
            {
                if !has_marker(existing) && !replace_foreign {
                    return Err(CfgError::ForeignEntry(client.label().to_string()));
                }
            }
            jsonedit::set_member(
                text,
                comments,
                client.json_parents(),
                SERVER_KEY,
                &stdio_entry(client, bridge),
                ORDER,
            )
            .map_err(|e| CfgError::Parse(e.0))
        }
    }
}

/// The file text without our entry, or `None` when our entry (with our marker) is not there.
pub fn removed_text(client: ClientId, text: &str) -> Result<Option<String>, CfgError> {
    match client {
        ClientId::ClaudeCode => Ok(None),
        ClientId::Codex => match tomledit::current_entry(text)? {
            Some((_, true)) => tomledit::remove_entry(text),
            _ => Ok(None),
        },
        _ => {
            let comments = client.allows_comments();
            let parsed = jsonedit::parse(text, comments).map_err(|e| CfgError::Parse(e.0))?;
            match jsonedit::get_member(&parsed, client.json_parents(), SERVER_KEY) {
                Some(entry) if has_marker(entry) => {
                    jsonedit::remove_member(text, comments, client.json_parents(), SERVER_KEY)
                        .map_err(|e| CfgError::Parse(e.0))
                }
                _ => Ok(None),
            }
        }
    }
}

/// What the file looks like before and after Connect, without writing.
pub fn preview_change(
    client: ClientId,
    bridge: &str,
    dirs: &UserDirs,
) -> Result<(String, String), CfgError> {
    let path = config_path(client, dirs)
        .ok_or_else(|| CfgError::Unsupported("This assistant has no config file.".into()))?;
    let decoded = read_config(&path)?;
    let after = merged_text(client, &decoded.text, bridge, true)?;
    Ok((decoded.text, after))
}

/// Merges our entry into the assistant's config file (Codex; the fallback for Cursor, VS Code
/// and Claude Desktop). Backs up, journals, writes atomically, and re-reads the result.
pub fn apply_merge(
    client: ClientId,
    bridge: &str,
    dirs: &UserDirs,
    data_root: &Path,
    options: &ApplyOptions,
) -> Result<Applied, CfgError> {
    let path = config_path(client, dirs).ok_or_else(|| {
        CfgError::Unsupported("Claude Code is connected with its own command.".into())
    })?;
    if client == ClientId::ClaudeDesktop && (options.claude_running)() {
        return Err(CfgError::ClientRunning("Claude".into()));
    }
    let mut attempt = 0;
    // `before`: sha256 of the file as it was just before this Connect (None when absent).
    let (written, backup_path, created, changed, before) = loop {
        attempt += 1;
        let decoded = read_config(&path)?;
        let before = decoded.existed.then(|| sha256_hex(&decoded.original));
        if decoded.existed && entry_is_current(client, &decoded.text, bridge)? {
            break (decoded.original.clone(), None, false, false, before);
        }
        let next = merged_text(client, &decoded.text, bridge, options.replace_foreign)?;
        let backup_path = if decoded.existed {
            Some(backup(
                &clients_dir(data_root).join(client.as_str()),
                &decoded.original,
            )?)
        } else {
            None
        };
        let bytes = encode(&next, decoded.bom);
        match replace_atomically(&path, &bytes, before.as_deref(), options.retry) {
            Ok(()) => break (bytes, backup_path, !decoded.existed, true, before),
            Err(CfgError::Changed) if attempt < 3 => {
                if let Some(path) = backup_path {
                    let _ = fs::remove_file(path);
                }
                continue;
            }
            Err(error) => return Err(error),
        }
    };
    // Re-read: the file must parse and carry our entry.
    let check = read_config(&path)?;
    if !entry_is_current(client, &check.text, bridge)? {
        return Err(CfgError::Io(
            "The written file did not keep the entry.".into(),
        ));
    }
    let mut journal = Journal::load(data_root);
    let previous = journal
        .for_client(client.as_str())
        .into_iter()
        .find(|e| e.path == path.display().to_string());
    journal.record(journal_entry_for(
        client,
        &path,
        bridge,
        previous.as_ref(),
        Connect {
            before: before.as_deref(),
            written: changed.then(|| sha256_hex(&written)),
            backup: backup_path.as_ref().map(|p| p.display().to_string()),
            created,
        },
    ));
    journal.save(data_root)?;
    Ok(Applied {
        client: client.as_str().to_string(),
        path: Some(path.display().to_string()),
        backup: backup_path.map(|p| p.display().to_string()),
        changed,
    })
}

/// What one Connect did to a config file.
struct Connect<'a> {
    /// sha256 of the file just before this Connect, `None` when it did not exist.
    before: Option<&'a str>,
    /// sha256 of what this Connect wrote, `None` when it wrote nothing.
    written: Option<String>,
    /// Backup this Connect made of the file before writing.
    backup: Option<String>,
    /// This Connect created the file.
    created: bool,
}

/// The journal entry after a Connect. Undo deletes or restores a file only when it still holds
/// exactly the bytes we wrote, so `written_sha256` names only bytes this app wrote, and the first
/// Connect's `created` flag and backup carry over only while the file has not changed since our
/// last write. If the user (or the assistant's own CLI) edited the file in between, Undo falls
/// back to removing just our marked entry and keeps everything else.
fn journal_entry_for(
    client: ClientId,
    path: &Path,
    bridge: &str,
    previous: Option<&JournalEntry>,
    now: Connect<'_>,
) -> JournalEntry {
    let still_ours = previous.and_then(|p| {
        let unchanged = p.written_sha256.is_some() && p.written_sha256.as_deref() == now.before;
        unchanged.then_some(p)
    });
    let (created, backup, written) = match (previous, still_ours) {
        // First Connect for this file.
        (None, _) => (now.created, now.backup, now.written),
        // The file is still what we last wrote: Undo can still return to the state before our
        // first write.
        (Some(_), Some(p)) => (
            p.created,
            p.backup.clone(),
            now.written.or_else(|| p.written_sha256.clone()),
        ),
        // Someone else changed the file since our last write.
        (Some(_), None) => (false, None, now.written),
    };
    JournalEntry {
        client: client.as_str().to_string(),
        method: "file".into(),
        path: path.display().to_string(),
        written_sha256: written,
        backup,
        created,
        bridge: bridge.to_string(),
        at_ms: now_ms(),
    }
}

/// Connects Claude Code with `claude mcp add --scope user …`.
pub fn apply_claude_code(
    bridge: &str,
    claude: &Path,
    data_root: &Path,
    runner: &dyn CommandRunner,
    replace_foreign: bool,
) -> Result<Applied, CfgError> {
    let existing = runner
        .run(claude, &claude_get_args())
        .map_err(CfgError::Cli)?;
    if existing.success {
        let ours = existing.stdout.contains(MARKER_ARG);
        if !ours && !replace_foreign {
            return Err(CfgError::ForeignEntry("Claude Code".into()));
        }
        let removed = runner
            .run(claude, &claude_remove_args())
            .map_err(CfgError::Cli)?;
        if !removed.success {
            return Err(CfgError::Cli(first_line(&removed.stderr, &removed.stdout)));
        }
    }
    let added = runner
        .run(claude, &claude_add_args(bridge))
        .map_err(CfgError::Cli)?;
    if !added.success {
        return Err(CfgError::Cli(first_line(&added.stderr, &added.stdout)));
    }
    let mut journal = Journal::load(data_root);
    journal.record(JournalEntry {
        client: ClientId::ClaudeCode.as_str().to_string(),
        method: "cli".into(),
        path: claude.display().to_string(),
        written_sha256: None,
        backup: None,
        created: !existing.success,
        bridge: bridge.to_string(),
        at_ms: now_ms(),
    });
    journal.save(data_root)?;
    Ok(Applied {
        client: ClientId::ClaudeCode.as_str().to_string(),
        path: None,
        backup: None,
        changed: true,
    })
}

/// Journal method of a Codex connect made by `codex mcp add`. Undo treats it like a file merge:
/// the backup comes back (or the file it created goes) while the file still holds the bytes the
/// CLI wrote; otherwise only our marked entry is removed.
pub const CODEX_CLI_METHOD: &str = "codex-cli";

/// Connects Codex with its own `codex mcp add` when the Codex CLI is on PATH, else with the
/// comment-preserving merge of `config.toml`. A CLI that fails (an older Codex without
/// `mcp add`) or does not leave our entry in the file also falls back to the merge.
///
/// The program gets each argument as its own value; no shell builds a command line from
/// them. `codex.cmd` (npm's shim) is run the way Rust's standard library runs batch files: it
/// quotes every argument for `cmd.exe`, keeps `%` from expanding, and refuses an argument it
/// cannot pass safely.
pub fn apply_codex(
    bridge: &str,
    dirs: &UserDirs,
    data_root: &Path,
    runner: &dyn CommandRunner,
    options: &ApplyOptions,
) -> Result<Applied, CfgError> {
    let Some(codex) = find_codex(dirs) else {
        return apply_merge(ClientId::Codex, bridge, dirs, data_root, options);
    };
    match apply_codex_cli(&codex, bridge, dirs, data_root, runner, options) {
        Err(CfgError::Cli(_)) => apply_merge(ClientId::Codex, bridge, dirs, data_root, options),
        other => other,
    }
}

fn apply_codex_cli(
    codex: &Path,
    bridge: &str,
    dirs: &UserDirs,
    data_root: &Path,
    runner: &dyn CommandRunner,
    options: &ApplyOptions,
) -> Result<Applied, CfgError> {
    let client = ClientId::Codex;
    let path = config_path(client, dirs)
        .ok_or_else(|| CfgError::Unsupported("Codex has no config file.".into()))?;
    let decoded = read_config(&path)?;
    let before = decoded.existed.then(|| sha256_hex(&decoded.original));
    let mut journal = Journal::load(data_root);
    let previous = journal
        .for_client(client.as_str())
        .into_iter()
        .find(|e| e.path == path.display().to_string());
    let record = |journal: &mut Journal, connect: Connect<'_>| -> Result<(), CfgError> {
        let mut entry = journal_entry_for(client, &path, bridge, previous.as_ref(), connect);
        entry.method = CODEX_CLI_METHOD.into();
        journal.record(entry);
        journal.save(data_root)
    };
    if decoded.existed && entry_is_current(client, &decoded.text, bridge)? {
        record(
            &mut journal,
            Connect {
                before: before.as_deref(),
                written: None,
                backup: None,
                created: false,
            },
        )?;
        return Ok(Applied {
            client: client.as_str().to_string(),
            path: Some(path.display().to_string()),
            backup: None,
            changed: false,
        });
    }
    let existing = if decoded.existed {
        tomledit::current_entry(&decoded.text)?
    } else {
        None
    };
    if matches!(existing, Some((_, false))) && !options.replace_foreign {
        return Err(CfgError::ForeignEntry(client.label().to_string()));
    }
    let backup_path = if decoded.existed {
        Some(backup(
            &clients_dir(data_root).join(client.as_str()),
            &decoded.original,
        )?)
    } else {
        None
    };
    // On failure the backup is dropped only while the file is still as it was.
    let fail = |error: CfgError| -> CfgError {
        let unchanged = fs::read(&path).ok().map(|bytes| sha256_hex(&bytes)) == before;
        if unchanged {
            if let Some(backup) = &backup_path {
                let _ = fs::remove_file(backup);
            }
        }
        error
    };
    let run = |args: &[String]| -> Result<(), CfgError> {
        let output = runner.run(codex, args).map_err(CfgError::Cli)?;
        if output.success {
            Ok(())
        } else {
            Err(CfgError::Cli(first_line(&output.stderr, &output.stdout)))
        }
    };
    if existing.is_some() {
        run(&codex_remove_args()).map_err(fail)?;
    }
    run(&codex_add_args(bridge)).map_err(fail)?;
    let check = read_config(&path).map_err(fail)?;
    if !check.existed || !entry_is_current(client, &check.text, bridge).map_err(fail)? {
        return Err(fail(CfgError::Cli(
            "codex mcp add did not keep the entry in config.toml.".into(),
        )));
    }
    record(
        &mut journal,
        Connect {
            before: before.as_deref(),
            written: Some(sha256_hex(&check.original)),
            backup: backup_path.as_ref().map(|p| p.display().to_string()),
            created: !decoded.existed,
        },
    )?;
    Ok(Applied {
        client: client.as_str().to_string(),
        path: Some(path.display().to_string()),
        backup: backup_path.map(|p| p.display().to_string()),
        changed: true,
    })
}

fn first_line(stderr: &str, stdout: &str) -> String {
    let text = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    text.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no output")
        .trim()
        .chars()
        .take(300)
        .collect()
}

fn remove_key_in_file(client: ClientId, path: &Path, data_root: &Path) -> Result<bool, CfgError> {
    let decoded = read_config(path)?;
    if !decoded.existed {
        return Ok(false);
    }
    let Some(next) = removed_text(client, &decoded.text)? else {
        return Ok(false);
    };
    backup(
        &clients_dir(data_root).join(client.as_str()),
        &decoded.original,
    )?;
    replace_atomically(
        path,
        &encode(&next, decoded.bom),
        Some(&sha256_hex(&decoded.original)),
        Retry::default(),
    )?;
    Ok(true)
}

/// Undoes Connect for one assistant. A file is restored from its backup only if it still
/// hashes to what we wrote; otherwise only our key is removed.
pub fn undo(
    client: ClientId,
    dirs: &UserDirs,
    data_root: &Path,
    runner: &dyn CommandRunner,
) -> Result<UndoOutcome, CfgError> {
    let mut outcome = UndoOutcome {
        client: client.as_str().to_string(),
        restored_backup: false,
        removed_entry: false,
        deleted_file: false,
    };
    let mut journal = Journal::load(data_root);
    let entries = journal.for_client(client.as_str());
    for entry in &entries {
        let path = PathBuf::from(&entry.path);
        if entry.method == "link" {
            // The assistant's own install flow wrote the entry: remove it from the config file
            // when it is there and carries our marker.
            if let Some(config) = config_path(client, dirs) {
                if config.exists() {
                    outcome.removed_entry |= remove_key_in_file(client, &config, data_root)?;
                }
            }
        } else if entry.method == "cli" {
            let claude = if path.is_file() {
                path.clone()
            } else {
                find_claude(dirs).unwrap_or_else(|| path.clone())
            };
            let result = runner
                .run(&claude, &claude_remove_args())
                .map_err(|_| CfgError::NotFound("Claude Code".into()))?;
            outcome.removed_entry |= result.success;
        } else if path.exists() {
            let current = fs::read(&path).map_err(|e| CfgError::Io(e.to_string()))?;
            let untouched = entry.written_sha256.as_deref() == Some(sha256_hex(&current).as_str());
            let backup_bytes = entry.backup.as_ref().and_then(|b| fs::read(b).ok());
            if untouched && entry.created {
                fs::remove_file(&path).map_err(|e| CfgError::Io(e.to_string()))?;
                outcome.deleted_file = true;
            } else if let (true, Some(bytes)) = (untouched, backup_bytes) {
                replace_atomically(&path, &bytes, Some(&sha256_hex(&current)), Retry::default())?;
                outcome.restored_backup = true;
            } else {
                outcome.removed_entry |= remove_key_in_file(client, &path, data_root)?;
            }
        }
        journal.remove(&entry.client, &entry.path);
    }
    if entries.is_empty() {
        // Not journaled (older version, or the vendor flow wrote it): remove only an entry
        // that carries our marker.
        if let Some(path) = config_path(client, dirs) {
            if path.exists() {
                outcome.removed_entry |= remove_key_in_file(client, &path, data_root)?;
            }
        }
    }
    journal.save(data_root)?;
    Ok(outcome)
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UnregisterReport {
    pub removed: Vec<String>,
    pub failed: Vec<(String, String)>,
}

impl UnregisterReport {
    pub fn render(&self) -> String {
        let mut lines: Vec<String> = self
            .removed
            .iter()
            .map(|c| format!("removed {c}"))
            .collect();
        lines.extend(self.failed.iter().map(|(c, e)| format!("failed {c}: {e}")));
        if lines.is_empty() {
            lines.push("no MuteScroll Desktop entries found".into());
        }
        lines.join("\n")
    }
}

/// `--unregister-assistants` (the uninstaller): removes our entries from every assistant.
pub fn unregister_all(data_root: &Path, dirs: &UserDirs) -> UnregisterReport {
    unregister_all_with(data_root, dirs, &SystemRunner)
}

pub fn unregister_all_with(
    data_root: &Path,
    dirs: &UserDirs,
    runner: &dyn CommandRunner,
) -> UnregisterReport {
    let mut report = UnregisterReport::default();
    let journaled: Vec<String> = Journal::load(data_root)
        .entries
        .iter()
        .map(|e| e.client.clone())
        .collect();
    for client in ClientId::ALL {
        if client == ClientId::ClaudeCode && !journaled.iter().any(|c| c == client.as_str()) {
            continue;
        }
        match undo(client, dirs, data_root, runner) {
            Ok(outcome)
                if outcome.removed_entry || outcome.restored_backup || outcome.deleted_file =>
            {
                report.removed.push(client.as_str().to_string())
            }
            Ok(_) => {}
            Err(error) => report
                .failed
                .push((client.as_str().to_string(), error.message())),
        }
    }
    report
}

/// Records a connect that went through the assistant's own install flow (Cursor and VS Code
/// links, the Claude Desktop bundle), so the app shows it as connected and Undo and the
/// uninstaller clean up after it.
pub fn record_vendor_flow(
    client: ClientId,
    opened: &str,
    bridge: &str,
    data_root: &Path,
) -> Result<(), CfgError> {
    let mut journal = Journal::load(data_root);
    journal.record(JournalEntry {
        client: client.as_str().to_string(),
        method: "link".into(),
        path: opened.to_string(),
        written_sha256: None,
        backup: None,
        created: false,
        bridge: bridge.to_string(),
        at_ms: now_ms(),
    });
    journal.save(data_root)
}

/// Journal entries whose bridge path no longer exists ("Needs repair" at startup).
pub fn needs_repair(data_root: &Path) -> Vec<JournalEntry> {
    Journal::load(data_root)
        .entries
        .into_iter()
        .filter(|e| !e.bridge.is_empty() && !Path::new(&e.bridge).is_file())
        .collect()
}

/// True when the file already has our entry, with our marker, pointing at `bridge`.
pub fn entry_is_current(client: ClientId, text: &str, bridge: &str) -> Result<bool, CfgError> {
    match client {
        ClientId::ClaudeCode => Ok(false),
        ClientId::Codex => {
            Ok(matches!(tomledit::current_entry(text)?, Some((command, true)) if command == bridge))
        }
        _ => {
            let parsed = jsonedit::parse(text, client.allows_comments())
                .map_err(|e| CfgError::Parse(e.0))?;
            Ok(
                jsonedit::get_member(&parsed, client.json_parents(), SERVER_KEY)
                    .map(|entry| {
                        has_marker(entry)
                            && entry.get("command").and_then(Value::as_str) == Some(bridge)
                    })
                    .unwrap_or(false),
            )
        }
    }
}
