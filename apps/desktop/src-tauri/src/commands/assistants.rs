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
    view(crate::mcp_host::policy().state())
}

/// Names as the assistants sent them ("Claude Desktop", not the compared "claude desktop"); an
/// answer sent back with that name still matches, because the policy compares lower-cased.
fn view(snapshot: msd_mcp::PolicyState) -> AssistantsState {
    AssistantsState {
        allowed: snapshot.assistants_allowed,
        pending: snapshot
            .pending
            .iter()
            .map(|key| snapshot.display_name(key))
            .collect(),
        clients: snapshot
            .clients
            .iter()
            .map(|(key, allowed)| (snapshot.display_name(key), *allowed))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_shows_the_names_the_assistants_sent() {
        let mut snapshot = msd_mcp::PolicyState {
            assistants_allowed: true,
            ..Default::default()
        };
        snapshot.pending.insert("claude desktop".into());
        snapshot
            .names
            .insert("claude desktop".into(), "Claude Desktop".into());
        snapshot.clients.insert("codex".into(), true);
        let shown = view(snapshot);
        assert_eq!(shown.pending, vec!["Claude Desktop".to_string()]);
        assert_eq!(shown.clients.get("codex"), Some(&true));
        assert!(shown.allowed);
    }
}

/// Turns the switch on or off; with no argument it only reads it. Returns the switch.
#[tauri::command(async)]
pub fn assistants_set_allowed(allowed: Option<bool>) -> Result<bool, String> {
    let policy = crate::mcp_host::policy();
    if let Some(allowed) = allowed {
        policy.set_assistants_allowed(allowed);
    }
    Ok(policy.state().assistants_allowed)
}

/// Answers "Allow «client» to search your libraries?" when `client` and `allow` are given.
/// Always returns the current state (`allowed`, `pending`, `clients`).
#[tauri::command(async)]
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
