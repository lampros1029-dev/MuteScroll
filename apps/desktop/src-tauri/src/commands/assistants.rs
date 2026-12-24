//! "Allow assistants" switch and per-client answers. Enforced by the MCP server itself: while the
//! switch is off every tool returns `isError`, and a client name the user has not answered for
//! gets "MuteScroll Desktop is asking whether «X» may search your libraries" until they answer.

use std::collections::BTreeMap;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct AssistantsState {
    pub allowed: bool,
    /// Client names waiting for "Allow «X» to search your libraries?".
    pub pending: Vec<String>,
    /// Client name → allowed.
    pub clients: BTreeMap<String, bool>,
}

fn state() -> AssistantsState {
    let snapshot = crate::mcp_host::policy().state();
    AssistantsState {
        allowed: snapshot.assistants_allowed,
        pending: snapshot.pending.into_iter().collect(),
        clients: snapshot.clients,
    }
}

/// Turns the switch on or off; with no argument it only reads it. Returns the switch.
#[tauri::command]
pub fn assistants_set_allowed(allowed: Option<bool>) -> Result<bool, String> {
    let policy = crate::mcp_host::policy();
    if let Some(allowed) = allowed {
        policy.set_assistants_allowed(allowed);
    }
    Ok(policy.state().assistants_allowed)
}

/// Answers "Allow «client» to search your libraries?" when `client` and `allow` are given.
/// Always returns the current state (`allowed`, `pending`, `clients`).
#[tauri::command]
pub fn assistants_decide_client(
    client: Option<String>,
    allow: Option<bool>,
) -> Result<AssistantsState, String> {
    if let (Some(client), Some(allow)) = (client, allow) {
        if client.trim().is_empty() {
            return Err("Name the assistant to answer for.".into());
        }
        crate::mcp_host::policy().decide(&client, allow);
    }
    Ok(state())
}
