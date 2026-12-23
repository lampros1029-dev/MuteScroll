//! Vendor CLI snippets. The app never edits ~/.claude.json.

pub fn claude_code_add(bridge_path: &str) -> String {
    format!(
        "claude mcp add --scope user --transport stdio mutescroll-library -- \"{bridge_path}\" stdio --managed-by=mutescroll-desktop"
    )
}

pub fn codex_add(bridge_path: &str) -> String {
    format!("codex mcp add mutescroll-library -- \"{bridge_path}\" stdio --managed-by=mutescroll-desktop")
}

pub fn vscode_install_query(bridge_path: &str) -> String {
    format!(
        "vscode:mcp/install?{{\"name\":\"mutescroll-library\",\"type\":\"stdio\",\"command\":\"{bridge_path}\",\"args\":[\"stdio\",\"--managed-by=mutescroll-desktop\"]}}"
    )
}
