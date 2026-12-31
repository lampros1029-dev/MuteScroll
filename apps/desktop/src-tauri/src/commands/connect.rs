//! Connect an assistant (ULTRAPLAN §1.4, §5.8). One assistant at a time; "Show what will
//! change" is `connect_preview`; Connect is `connect_apply`; Undo is `connect_remove`.
//!
//! Methods: Claude Code through its own `claude mcp add --scope user` (never `~/.claude.json`);
//! Codex through a comment-preserving merge of `config.toml`; Cursor and VS Code through their
//! own install links (they show their own consent), with a file merge when the caller asks for
//! `method: "file"`; Claude Desktop through the `.mcpb` bundle (Claude shows its install
//! screen), with a file merge after Claude has quit. Every file write is backed up, journaled
//! and can be undone. Connecting turns on "Allow assistants" and approves that assistant's
//! client names.

use std::path::PathBuf;

use msd_clientcfg::writer::preview_change;
use msd_clientcfg::{
    apply_claude_code, apply_codex, apply_merge, find_claude, plan, undo, ApplyOptions, CfgError,
    ClientId, Method, SystemRunner, UserDirs,
};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DetectedClient {
    pub id: String,
    pub label: String,
    pub found: bool,
    /// Our entry is recorded in the journal (connected from this app).
    pub connected: bool,
    /// The entry points at a bridge that is no longer on disk ("Needs repair"; Connect again
    /// fixes it).
    pub needs_repair: bool,
    pub config: Option<String>,
}

/// "Show what will change". Field names follow `ui/src/ipc/adapters.ts` (`toPreview`).
#[derive(Debug, Clone, Serialize)]
pub struct ConnectPreview {
    pub client: String,
    pub label: String,
    pub summary: String,
    /// The exact entry, block or command that will be added.
    pub snippet: String,
    /// The file that changes (or the fallback file for links and bundles).
    pub path: Option<String>,
    /// `cli`, `file_merge`, `deeplink` or `bundle`.
    pub method: String,
    pub url: Option<String>,
    pub command: Option<String>,
    /// The config file before and after a file merge (when the file can be read).
    pub before: Option<String>,
    pub after: Option<String>,
    /// Libraries the assistant will see (for the first-connect consent dialog).
    pub libraries: Vec<String>,
}

/// Result of Connect or Undo. Field names follow `toConnectResult`.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectOutcome {
    pub ok: bool,
    pub client: String,
    /// English text (logs, older pages). The UI shows `k_connect_<message_kind>` instead.
    pub message: Option<String>,
    /// What happened, as a stable id: one of [`CONNECT_KINDS`] (R3-M3).
    pub message_kind: Option<String>,
    /// The file the message names (`{path}`), for `read_only` and `foreign_entry`.
    pub message_path: Option<String>,
    /// Entry to add by hand when the app could not write it.
    pub snippet: Option<String>,
    pub needs_restart: bool,
    /// An entry named `mutescroll-library` exists that this app did not write; call again with
    /// `replace_existing: true` after the user agrees.
    pub needs_confirm: bool,
    pub path: Option<String>,
    pub backup: Option<String>,
    /// Link or file the app opened for the assistant's own install flow.
    pub opened: Option<String>,
}

/// Every `ConnectOutcome.message_kind`: the outcomes, then [`msd_clientcfg::CFG_ERROR_KINDS`].
pub const CONNECT_OUTCOME_KINDS: &[&str] = &["restart", "confirm", "removed", "not_connected"];

pub fn connect_kinds() -> Vec<&'static str> {
    CONNECT_OUTCOME_KINDS
        .iter()
        .chain(msd_clientcfg::CFG_ERROR_KINDS)
        .copied()
        .collect()
}

/// `message_kind` for an outcome; every kind is one the UI has text for.
fn kind(kind: &'static str) -> Option<String> {
    debug_assert!(
        connect_kinds().contains(&kind),
        "{kind} is listed for the UI"
    );
    Some(kind.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct SelfTestOutcome {
    pub ok: bool,
    pub notes: Vec<String>,
}

fn parse_client(raw: Option<String>) -> Result<ClientId, String> {
    let raw = raw.unwrap_or_else(|| "claude-code".into());
    ClientId::parse(&raw).ok_or_else(|| format!("Unknown assistant \"{raw}\"."))
}

fn bridge() -> Result<String, String> {
    crate::bridge_update::config_bridge_path().map(|p| p.display().to_string())
}

fn data_root() -> PathBuf {
    crate::setup::data_root().to_path_buf()
}

fn shared_library_names() -> Vec<String> {
    let Ok(engine) = crate::setup::engine().lock() else {
        return Vec::new();
    };
    let libraries = engine.list_libraries().unwrap_or_default();
    let master = libraries.iter().any(|l| l.is_default && l.shared);
    if !master {
        return Vec::new();
    }
    libraries
        .into_iter()
        .filter(|l| l.shared)
        .map(|l| l.name)
        .collect()
}

fn summary(client: ClientId, method: Method) -> String {
    let label = client.label();
    match method {
        Method::Cli => format!("{label} adds the MuteScroll Desktop entry with its own command."),
        Method::FileMerge => format!("MuteScroll Desktop adds one entry to the {label} settings file. Nothing else in the file changes."),
        Method::Deeplink => format!("{label} opens and asks you to confirm the MuteScroll Desktop entry."),
        Method::Bundle => format!("{label} opens and shows its own install screen for MuteScroll Desktop."),
    }
}

fn method_name(method: Method) -> &'static str {
    match method {
        Method::Cli => "cli",
        Method::FileMerge => "file_merge",
        Method::Deeplink => "deeplink",
        Method::Bundle => "bundle",
    }
}

#[tauri::command(async)]
pub fn connect_detect() -> Result<Vec<DetectedClient>, String> {
    let dirs = UserDirs::from_system();
    let root = data_root();
    let journal = msd_clientcfg::Journal::load(&root);
    let broken = msd_clientcfg::writer::needs_repair(&root);
    Ok(msd_clientcfg::detect_all(&dirs)
        .into_iter()
        .map(|found| DetectedClient {
            needs_repair: broken.iter().any(|entry| entry.client == found.id),
            connected: !journal.for_client(&found.id).is_empty(),
            id: found.id,
            label: found.label,
            found: found.found,
            config: found.config,
        })
        .collect())
}

#[tauri::command(async)]
pub fn connect_preview(client: Option<String>) -> Result<ConnectPreview, String> {
    let client = parse_client(client)?;
    let bridge = bridge()?;
    let dirs = UserDirs::from_system();
    let planned = plan(client, &bridge, &dirs);
    let (before, after) = match planned.method {
        Method::Cli => (None, None),
        _ => match preview_change(client, &bridge, &dirs) {
            Ok((before, after)) => (Some(before), Some(after)),
            Err(_) => (None, None),
        },
    };
    Ok(ConnectPreview {
        client: planned.client.clone(),
        label: planned.label.clone(),
        summary: summary(client, planned.method),
        snippet: planned.entry.clone(),
        path: planned.target.clone(),
        method: method_name(planned.method).into(),
        url: planned.url.clone(),
        command: planned.command.clone(),
        before,
        after,
        libraries: shared_library_names(),
    })
}

fn failure(client: ClientId, error: &CfgError, snippet: Option<String>) -> ConnectOutcome {
    ConnectOutcome {
        ok: false,
        client: client.as_str().into(),
        message: Some(error.message()),
        message_kind: kind(error.kind()),
        message_path: error.path().map(str::to_string),
        snippet,
        needs_restart: false,
        needs_confirm: matches!(error, CfgError::ForeignEntry(_)),
        path: None,
        backup: None,
        opened: None,
    }
}

fn approve(client: ClientId) {
    let policy = crate::mcp_host::policy();
    policy.set_assistants_allowed(true);
    policy.preapprove(client.client_info_names());
}

fn apply(
    client: ClientId,
    replace_existing: bool,
    method: Option<&str>,
) -> Result<ConnectOutcome, String> {
    let bridge = bridge()?;
    let dirs = UserDirs::from_system();
    let root = data_root();
    let planned = plan(client, &bridge, &dirs);
    let file_merge = method == Some("file") || planned.method == Method::FileMerge;
    let options = ApplyOptions {
        replace_foreign: replace_existing,
        ..ApplyOptions::default()
    };
    let mut outcome = ConnectOutcome {
        ok: true,
        client: client.as_str().into(),
        message: None,
        message_kind: None,
        message_path: None,
        snippet: None,
        needs_restart: true,
        needs_confirm: false,
        path: None,
        backup: None,
        opened: None,
    };
    match planned.method {
        // Codex: its own `codex mcp add` when the CLI is on PATH (falls back to the file merge).
        _ if client == ClientId::Codex && method != Some("file") => {
            match apply_codex(&bridge, &dirs, &root, &SystemRunner, &options) {
                Ok(applied) => {
                    outcome.path = applied.path;
                    outcome.backup = applied.backup;
                }
                Err(error) => return Ok(failure(client, &error, Some(planned.entry))),
            }
        }
        Method::Cli if client == ClientId::Codex => {
            match apply_merge(client, &bridge, &dirs, &root, &options) {
                Ok(applied) => {
                    outcome.path = applied.path;
                    outcome.backup = applied.backup;
                }
                Err(error) => return Ok(failure(client, &error, Some(planned.entry))),
            }
        }
        Method::Cli => {
            let Some(claude) = find_claude(&dirs) else {
                return Ok(failure(
                    client,
                    &CfgError::NotFound("Claude Code".into()),
                    Some(planned.entry),
                ));
            };
            if let Err(error) =
                apply_claude_code(&bridge, &claude, &root, &SystemRunner, replace_existing)
            {
                return Ok(failure(client, &error, Some(planned.entry)));
            }
        }
        _ if file_merge => match apply_merge(client, &bridge, &dirs, &root, &options) {
            Ok(applied) => {
                outcome.path = applied.path;
                outcome.backup = applied.backup;
            }
            Err(error) => return Ok(failure(client, &error, Some(planned.entry))),
        },
        Method::Deeplink => {
            let url = planned.url.clone().unwrap_or_default();
            if let Err(err) = tauri_plugin_opener::open_url(&url, None::<&str>) {
                return Ok(failure(
                    client,
                    &CfgError::NotFound(format!("{} ({err})", client.label())),
                    Some(planned.entry),
                ));
            }
            outcome.opened = Some(url);
        }
        Method::Bundle => {
            let bin = msd_types::paths::bin_dir(&root);
            let built = msd_clientcfg::mcpb::build_bundle(
                std::path::Path::new(&bridge),
                &bin,
                env!("CARGO_PKG_VERSION"),
            );
            match built {
                Ok(path) => {
                    if let Err(err) = tauri_plugin_opener::open_path(&path, None::<&str>) {
                        return Ok(failure(
                            client,
                            &CfgError::NotFound(format!("{} ({err})", client.label())),
                            Some(planned.entry),
                        ));
                    }
                    outcome.opened = Some(path.display().to_string());
                }
                Err(error) => return Ok(failure(client, &error, Some(planned.entry))),
            }
        }
        Method::FileMerge => unreachable!("handled by the file-merge arm"),
    }
    if let Some(opened) = &outcome.opened {
        if let Err(error) =
            msd_clientcfg::writer::record_vendor_flow(client, opened, &bridge, &root)
        {
            tracing::warn!("connect journal not written: {}", error.message());
        }
    }
    approve(client);
    let confirm = matches!(planned.method, Method::Deeplink | Method::Bundle) && !file_merge;
    outcome.message = Some(if confirm {
        format!(
            "Confirm in {}, then try the first question.",
            client.label()
        )
    } else {
        format!(
            "Restart {} if it is open, then try the first question.",
            client.label()
        )
    });
    outcome.message_kind = kind(if confirm { "confirm" } else { "restart" });
    Ok(outcome)
}

/// Connect. `replace_existing` replaces an entry named `mutescroll-library` that this app did
/// not write (after the user agreed). `method: "file"` merges the config file instead of
/// opening the assistant's own install flow (Cursor, VS Code, Claude Desktop).
#[tauri::command(rename_all = "snake_case")]
pub async fn connect_apply(
    client: Option<String>,
    replace_existing: Option<bool>,
    method: Option<String>,
) -> Result<ConnectOutcome, String> {
    let client = parse_client(client)?;
    tauri::async_runtime::spawn_blocking(move || {
        apply(client, replace_existing.unwrap_or(false), method.as_deref())
    })
    .await
    .map_err(|err| err.to_string())?
}

/// Undo Connect: restores the backup when the file is unchanged since, else removes only our
/// entry; Claude Code runs `claude mcp remove --scope user mutescroll-library`.
#[tauri::command]
pub async fn connect_remove(client: Option<String>) -> Result<ConnectOutcome, String> {
    let client = parse_client(client)?;
    tauri::async_runtime::spawn_blocking(move || {
        let dirs = UserDirs::from_system();
        let result = undo(client, &dirs, &data_root(), &SystemRunner);
        let policy = crate::mcp_host::policy();
        for name in client.client_info_names() {
            policy.forget(name);
        }
        Ok(match result {
            Ok(done) => {
                let removed = done.removed_entry || done.restored_backup || done.deleted_file;
                ConnectOutcome {
                    ok: true,
                    client: client.as_str().into(),
                    message: Some(if removed {
                        format!("{} no longer reaches your libraries.", client.label())
                    } else {
                        format!("{} had no MuteScroll Desktop entry.", client.label())
                    }),
                    message_kind: kind(if removed { "removed" } else { "not_connected" }),
                    message_path: None,
                    snippet: None,
                    needs_restart: true,
                    needs_confirm: false,
                    path: None,
                    backup: None,
                    opened: None,
                }
            }
            Err(error) => failure(client, &error, None),
        })
    })
    .await
    .map_err(|err| err.to_string())?
}

/// Runs `mutescroll-desktop-mcp.exe --self-test` (discover, initialize and tools/list through
/// the pipe) and returns its PASS/FAIL lines.
#[tauri::command]
pub async fn connect_selftest() -> Result<SelfTestOutcome, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let bridge = crate::bridge_update::config_bridge_path()?;
        let mut command = std::process::Command::new(&bridge);
        command.arg("--self-test");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let output = command.output().map_err(|err| err.to_string())?;
        let notes: Vec<String> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        Ok(SelfTestOutcome {
            ok: output.status.success() && notes.iter().all(|n| n.starts_with("PASS")),
            notes,
        })
    })
    .await
    .map_err(|err| err.to_string())?
}
