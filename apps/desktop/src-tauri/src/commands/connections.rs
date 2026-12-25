//! Connections log (ULTRAPLAN §5.10, D22): time, client name and version, tool, result count
//! and the query length. Query text is never stored. Rows of this session come from the
//! server's memory; every row is also appended to `catalog.sqlite` (`connections_log`).

use serde::Serialize;

/// Field names follow `ui/src/ipc/adapters.ts` (`toConnectionLog`).
#[derive(Debug, Clone, Serialize)]
pub struct ConnectionRow {
    /// Assistant id when the client name is a known one (`claude-code`, `codex`, `cursor`,
    /// `vscode`, `claude-desktop`), else the client name.
    pub client: String,
    pub client_name: String,
    pub client_version: String,
    pub tool: String,
    /// ISO 8601, UTC.
    pub at: String,
    pub allowed: bool,
    /// `allow`, `deny`, `ask`, `off` or `error`.
    pub decision: String,
    pub result_count: u32,
    pub query_len: u32,
}

#[tauri::command(async)]
pub fn connections_log() -> Result<Vec<ConnectionRow>, String> {
    Ok(crate::mcp_host::policy()
        .log()
        .into_iter()
        .map(|row| ConnectionRow {
            client: crate::mcp_host::assistant_for_client(&row.client_name)
                .map(str::to_string)
                .unwrap_or_else(|| row.client_name.clone()),
            at: msd_mcp::engine_backend::iso_utc(row.at_ms as i64),
            allowed: row.decision == "allow",
            client_name: row.client_name,
            client_version: row.client_version,
            tool: row.tool,
            decision: row.decision,
            result_count: row.result_count,
            query_len: row.query_len,
        })
        .collect())
}
