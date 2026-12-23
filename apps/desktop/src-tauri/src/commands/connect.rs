//! Connect stays local. Detection lists the four starter assistants.
//! Preview uses the client config planner. Apply stages a preview on this PC
//! and does not write the assistant's real config until the Tauri window can run.

use std::fs;
use std::path::PathBuf;

use msd_clientcfg::{claude_found, codex_found, cursor_found, plan, vscode_found, ClientId};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct DetectedClient {
    pub id: String,
    pub found: bool,
}

fn client_id(raw: &str) -> ClientId {
    match raw {
        "codex" => ClientId::Codex,
        "cursor" => ClientId::Cursor,
        "vscode" => ClientId::VsCode,
        "claude-code" => ClientId::ClaudeCode,
        _ => ClientId::ClaudeDesktop,
    }
}

fn bridge_path() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.parent()
                .map(|dir| dir.join("mutescroll-desktop-mcp.exe"))
        })
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mutescroll-desktop-mcp.exe".into())
}

fn stage_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(base)
            .join("MuteScrollDesktop")
            .join("connect"),
    )
}

#[tauri::command]
pub fn connect_detect() -> Result<Vec<DetectedClient>, String> {
    Ok(vec![
        DetectedClient {
            id: "claude".into(),
            found: claude_found(),
        },
        DetectedClient {
            id: "codex".into(),
            found: codex_found(),
        },
        DetectedClient {
            id: "cursor".into(),
            found: cursor_found(),
        },
        DetectedClient {
            id: "vscode".into(),
            found: vscode_found(),
        },
    ])
}

#[tauri::command]
pub fn connect_preview(client: Option<String>) -> Result<String, String> {
    let id = client.unwrap_or_else(|| "claude".into());
    Ok(plan(client_id(&id), &bridge_path()).preview)
}

#[tauri::command]
pub fn connect_apply(client: Option<String>) -> Result<bool, String> {
    let id = client.unwrap_or_else(|| "claude".into());
    let preview = connect_preview(Some(id.clone()))?;
    if let Some(dir) = stage_dir() {
        fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        fs::write(dir.join(format!("{id}.txt")), preview).map_err(|err| err.to_string())?;
    }
    Ok(true)
}

#[tauri::command]
pub fn connect_remove(client: Option<String>) -> Result<bool, String> {
    let id = client.unwrap_or_else(|| "claude".into());
    if let Some(dir) = stage_dir() {
        let path = dir.join(format!("{id}.txt"));
        if path.exists() {
            fs::remove_file(path).map_err(|err| err.to_string())?;
        }
    }
    Ok(true)
}

#[tauri::command]
pub fn connect_selftest() -> Result<bool, String> {
    Ok(crate::mcp_host::helpers_pass())
}
