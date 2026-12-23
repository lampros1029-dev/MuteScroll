//! JSON and TOML merge helpers for MCP client configs. Existing unrelated keys stay.

use serde_json::{json, Value};
use toml_edit::{value, Array, DocumentMut, Item, Table};

pub fn cursor_entry(bridge_path: &str) -> Value {
    json!({
        "mcpServers": {
            "mutescroll-library": {
                "type": "stdio",
                "command": bridge_path,
                "args": ["stdio", "--managed-by=mutescroll-desktop"]
            }
        }
    })
}

pub fn vscode_entry(bridge_path: &str) -> Value {
    json!({
        "servers": {
            "mutescroll-library": {
                "type": "stdio",
                "command": bridge_path,
                "args": ["stdio", "--managed-by=mutescroll-desktop"]
            }
        }
    })
}

pub fn merge_vscode(existing: &Value, bridge_path: &str) -> Value {
    let mut root = existing.clone();
    if !root.is_object() {
        root = json!({});
    }
    let servers = root
        .as_object_mut()
        .unwrap()
        .entry("servers")
        .or_insert_with(|| json!({}));
    if let Some(map) = servers.as_object_mut() {
        map.insert(
            "mutescroll-library".to_string(),
            json!({
                "type": "stdio",
                "command": bridge_path,
                "args": ["stdio", "--managed-by=mutescroll-desktop"]
            }),
        );
    }
    root
}

pub fn merge_claude_desktop(existing: &Value, bridge_path: &str) -> Value {
    merge_cursor(existing, bridge_path)
}

pub fn cursor_deeplink(bridge_path: &str) -> String {
    let config = json!({
        "type": "stdio",
        "command": bridge_path,
        "args": ["stdio", "--managed-by=mutescroll-desktop"]
    });
    let encoded = config.to_string();
    format!(
        "cursor://anysphere.cursor-deeplink/mcp/install?name=mutescroll-library&config={}",
        urlencoding_lite(&encoded)
    )
}

fn urlencoding_lite(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn merge_codex(existing: &str, bridge_path: &str) -> Result<String, String> {
    let mut doc = if existing.trim().is_empty() {
        DocumentMut::new()
    } else {
        existing
            .parse::<DocumentMut>()
            .map_err(|err| err.to_string())?
    };
    let servers = doc
        .entry("mcp_servers")
        .or_insert(Item::Table(Table::new()));
    let table = servers
        .as_table_mut()
        .ok_or_else(|| "Codex mcp_servers is not a table.".to_string())?;
    let mut entry = Table::new();
    entry["command"] = value(bridge_path);
    let mut args = Array::new();
    args.push("stdio");
    args.push("--managed-by=mutescroll-desktop");
    entry["args"] = value(args);
    entry["startup_timeout_sec"] = value(20);
    entry["tool_timeout_sec"] = value(60);
    table["mutescroll-library"] = Item::Table(entry);
    Ok(doc.to_string())
}

pub fn merge_cursor(existing: &Value, bridge_path: &str) -> Value {
    let mut root = existing.clone();
    if !root.is_object() {
        root = json!({});
    }
    let servers = root
        .as_object_mut()
        .unwrap()
        .entry("mcpServers")
        .or_insert_with(|| json!({}));
    if let Some(map) = servers.as_object_mut() {
        map.insert(
            "mutescroll-library".to_string(),
            json!({
                "type": "stdio",
                "command": bridge_path,
                "args": ["stdio", "--managed-by=mutescroll-desktop"]
            }),
        );
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_other_servers() {
        let existing = json!({"mcpServers": {"other": {"command": "x"}}});
        let merged = merge_cursor(&existing, "C:/bin/mutescroll-desktop-mcp.exe");
        assert!(merged["mcpServers"]["other"].is_object());
        assert_eq!(
            merged["mcpServers"]["mutescroll-library"]["command"],
            "C:/bin/mutescroll-desktop-mcp.exe"
        );
        let vscode = merge_vscode(
            &json!({"servers": {"other": {"command": "y"}}}),
            "C:/bin/mutescroll-desktop-mcp.exe",
        );
        assert!(vscode["servers"]["other"].is_object());
        assert!(cursor_deeplink("C:/bin/mutescroll-desktop-mcp.exe").contains("mutescroll-library"));
        let toml = merge_codex(
            "[mcp_servers.other]\ncommand = \"x\"\n",
            "C:/bin/mutescroll-desktop-mcp.exe",
        )
        .unwrap();
        assert!(toml.contains("[mcp_servers.other]"));
        assert!(toml.contains("mutescroll-library"));
        assert!(toml.contains("startup_timeout_sec"));
    }
}
