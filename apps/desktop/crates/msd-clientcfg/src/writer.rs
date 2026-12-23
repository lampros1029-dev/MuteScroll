//! Client config writer stubs. Plans describe what Connect would change.
//! Tests write only under a caller-supplied directory, never the operator's real configs.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::cli::{claude_code_add, codex_add};
use crate::merge::{merge_claude_desktop, merge_cursor, merge_vscode};

pub const SERVER_KEY: &str = "mutescroll-library";
pub const MANAGED_BY: &str = "mutescroll-desktop";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientId {
    ClaudeCode,
    Codex,
    Cursor,
    VsCode,
    ClaudeDesktop,
}

impl ClientId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::VsCode => "vscode",
            Self::ClaudeDesktop => "claude-desktop",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteKind {
    Cli,
    Deeplink,
    JsonMerge,
    Bundle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritePlan {
    pub client: ClientId,
    pub kind: WriteKind,
    pub preview: String,
    pub relative_config: Option<&'static str>,
}

pub fn stdio_entry(bridge_path: &str) -> Value {
    json!({
        "type": "stdio",
        "command": bridge_path,
        "args": ["stdio", format!("--managed-by={MANAGED_BY}")]
    })
}

pub fn plan(client: ClientId, bridge_path: &str) -> WritePlan {
    match client {
        ClientId::ClaudeCode => WritePlan {
            client,
            kind: WriteKind::Cli,
            preview: claude_code_add(bridge_path),
            relative_config: None,
        },
        ClientId::Codex => WritePlan {
            client,
            kind: WriteKind::Cli,
            preview: format!(
                "{}\n# startup_timeout_sec = 20\n# tool_timeout_sec = 60\n",
                codex_add(bridge_path)
            ),
            relative_config: Some(".codex/config.toml"),
        },
        ClientId::Cursor => WritePlan {
            client,
            kind: WriteKind::Deeplink,
            preview: cursor_deeplink(bridge_path),
            relative_config: Some(".cursor/mcp.json"),
        },
        ClientId::VsCode => WritePlan {
            client,
            kind: WriteKind::Deeplink,
            preview: vscode_deeplink(bridge_path),
            relative_config: Some("Code/User/mcp.json"),
        },
        ClientId::ClaudeDesktop => WritePlan {
            client,
            kind: WriteKind::Bundle,
            preview: "mutescroll-desktop.mcpb".to_string(),
            relative_config: Some("Claude/claude_desktop_config.json"),
        },
    }
}

pub fn merge_for(client: ClientId, existing: &Value, bridge_path: &str) -> Value {
    match client {
        ClientId::Cursor => merge_cursor(existing, bridge_path),
        ClientId::VsCode => merge_vscode(existing, bridge_path),
        ClientId::ClaudeDesktop => merge_claude_desktop(existing, bridge_path),
        ClientId::ClaudeCode | ClientId::Codex => existing.clone(),
    }
}

pub fn merge_named_server(existing: &Value, bridge_path: &str) -> Value {
    merge_cursor(existing, bridge_path)
}

pub fn cursor_deeplink(bridge_path: &str) -> String {
    let config = json!({
        "type": "stdio",
        "command": bridge_path,
        "args": ["stdio", format!("--managed-by={MANAGED_BY}")]
    });
    let encoded = urlencoding_base64(&config.to_string());
    format!("cursor://anysphere.cursor-deeplink/mcp/install?name={SERVER_KEY}&config={encoded}")
}

pub fn vscode_deeplink(bridge_path: &str) -> String {
    let payload = json!({
        "name": SERVER_KEY,
        "type": "stdio",
        "command": bridge_path,
        "args": ["stdio", format!("--managed-by={MANAGED_BY}")]
    });
    format!("vscode:mcp/install?{}", urlencoding(&payload.to_string()))
}

/// Writes a plan into `root`. `root` must be a test or staging directory.
/// This function never resolves `%USERPROFILE%` or `%APPDATA%`.
pub fn write_plan_to_dir(
    root: &Path,
    plan: &WritePlan,
    bridge_path: &str,
) -> Result<PathBuf, String> {
    fs::create_dir_all(root).map_err(|err| err.to_string())?;
    match plan.kind {
        WriteKind::Cli | WriteKind::Deeplink | WriteKind::Bundle => {
            let path = root.join(format!("{}.txt", plan.client.as_str()));
            fs::write(&path, &plan.preview).map_err(|err| err.to_string())?;
            Ok(path)
        }
        WriteKind::JsonMerge => {
            let relative = plan.relative_config.unwrap_or("mcp.json");
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|err| err.to_string())?;
            }
            let existing = if path.exists() {
                let raw = fs::read_to_string(&path).map_err(|err| err.to_string())?;
                serde_json::from_str(&raw).unwrap_or_else(|_| json!({}))
            } else {
                json!({})
            };
            let merged = merge_for(plan.client, &existing, bridge_path);
            fs::write(
                &path,
                serde_json::to_vec_pretty(&merged).map_err(|err| err.to_string())?,
            )
            .map_err(|err| err.to_string())?;
            Ok(path)
        }
    }
}

pub fn stage_json_merge(
    root: &Path,
    client: ClientId,
    bridge_path: &str,
) -> Result<PathBuf, String> {
    let mut plan = plan(client, bridge_path);
    plan.kind = WriteKind::JsonMerge;
    write_plan_to_dir(root, &plan, bridge_path)
}

fn urlencoding(input: &str) -> String {
    let mut out = String::new();
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn urlencoding_base64(input: &str) -> String {
    urlencoding(&base64_encode(input.as_bytes()))
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    let mut index = 0;
    while index < bytes.len() {
        let b0 = bytes[index];
        let b1 = if index + 1 < bytes.len() {
            bytes[index + 1]
        } else {
            0
        };
        let b2 = if index + 2 < bytes.len() {
            bytes[index + 2]
        } else {
            0
        };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if index + 1 < bytes.len() {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if index + 2 < bytes.len() {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        index += 3;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "msd-clientcfg-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn plans_cover_five_assistants() {
        let bridge = r"C:\bin\mutescroll-desktop-mcp.exe";
        let clients = [
            ClientId::ClaudeCode,
            ClientId::Codex,
            ClientId::Cursor,
            ClientId::VsCode,
            ClientId::ClaudeDesktop,
        ];
        for client in clients {
            let planned = plan(client, bridge);
            assert_eq!(planned.client, client);
            assert!(!planned.preview.is_empty());
            assert!(planned.preview.contains(SERVER_KEY) || planned.preview.contains("mcpb"));
        }
        assert!(plan(ClientId::ClaudeCode, bridge)
            .preview
            .contains("claude mcp add"));
        assert!(!plan(ClientId::ClaudeCode, bridge)
            .preview
            .contains(".claude.json"));
    }

    #[test]
    fn writes_only_under_the_supplied_directory() {
        let root = temp_root();
        let bridge = r"C:\bin\mutescroll-desktop-mcp.exe";
        let cursor = stage_json_merge(&root, ClientId::Cursor, bridge).unwrap();
        assert!(cursor.starts_with(&root));
        let raw = fs::read_to_string(&cursor).unwrap();
        assert!(raw.contains(SERVER_KEY));
        assert!(raw.contains(bridge));
        let vscode = stage_json_merge(&root, ClientId::VsCode, bridge).unwrap();
        assert!(vscode.starts_with(&root));
        let desktop = stage_json_merge(&root, ClientId::ClaudeDesktop, bridge).unwrap();
        assert!(desktop.starts_with(&root));
        let cli = write_plan_to_dir(&root, &plan(ClientId::ClaudeCode, bridge), bridge).unwrap();
        assert!(cli.starts_with(&root));
        let _ = fs::remove_dir_all(root);
    }
}
