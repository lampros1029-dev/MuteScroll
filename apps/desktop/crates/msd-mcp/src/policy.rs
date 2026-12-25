//! Consent is enforced by the server, not only by the UI (ULTRAPLAN §5.10).
//!
//! - A global "Allow assistants" switch stays off until the first in-app Connect. While it is
//!   off every tool returns `isError`.
//! - Each `clientInfo.name` must be approved. A name the app has not seen is recorded as
//!   pending; the app asks "Allow «X» to search your libraries?" and calls from that client
//!   return `isError` until the user answers.
//! - The Connections log keeps time, client name and version, tool, result count and the
//!   query **length** only (D22). Query text is never passed to the policy.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClientDecision {
    Allow,
    Deny,
    /// Not answered yet; the app shows the question.
    Ask,
}

impl ClientDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Ask => "ask",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub at_ms: u64,
    pub client_name: String,
    pub client_version: String,
    pub tool: String,
    pub result_count: u32,
    /// Length of the query or question in characters. Never the text (D22).
    pub query_len: u32,
    /// "allow" | "deny" | "ask" | "off" | "error"
    pub decision: String,
}

pub trait AccessPolicy: Send + Sync + 'static {
    /// The global "Allow assistants" switch.
    fn assistants_allowed(&self) -> bool;
    /// Decision for a client name as the assistant sent it (the policy compares names trimmed
    /// and lower-cased, and keeps the sent spelling for the question it shows). Returning
    /// [`ClientDecision::Ask`] must also record the name as pending so the app can ask the user.
    fn client_decision(&self, client_name: &str) -> ClientDecision;
    /// Appends one Connections log row.
    fn record(&self, entry: LogEntry);
}

/// Persistent part of the policy (the app stores it in the catalog settings).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PolicyState {
    pub assistants_allowed: bool,
    /// Client name → allowed.
    pub clients: BTreeMap<String, bool>,
    /// Names waiting for the user's answer.
    pub pending: BTreeSet<String>,
    /// Compared name → the name as the assistant sent it (cleaned), for the question the app
    /// shows ("Allow «Claude Desktop»…", not «claude desktop»). Older saved states have none.
    #[serde(default)]
    pub names: BTreeMap<String, String>,
}

impl PolicyState {
    /// The name to show for a compared (lower-cased) client name.
    pub fn display_name(&self, key: &str) -> String {
        self.names
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_string())
    }
}

type SaveHook = Box<dyn Fn(&PolicyState) + Send + Sync>;
type LogHook = Box<dyn Fn(&LogEntry) + Send + Sync>;
type PendingHook = Box<dyn Fn(&str) + Send + Sync>;

/// Thread-safe policy kept in memory, with optional hooks that persist state and log rows.
pub struct SharedPolicy {
    state: Mutex<PolicyState>,
    log: Mutex<Vec<LogEntry>>,
    save: Option<SaveHook>,
    log_hook: Option<LogHook>,
    pending_hook: Option<PendingHook>,
}

impl Default for SharedPolicy {
    fn default() -> Self {
        Self::new(PolicyState::default())
    }
}

/// Rows kept in memory (the app also writes each row to the catalog through the log hook).
const MEMORY_LOG_ROWS: usize = 500;

impl SharedPolicy {
    pub fn new(state: PolicyState) -> Self {
        Self {
            state: Mutex::new(state),
            log: Mutex::new(Vec::new()),
            save: None,
            log_hook: None,
            pending_hook: None,
        }
    }

    /// Runs once for each client name that starts waiting for the user's answer (the app shows
    /// "Allow «X» to search your libraries?").
    pub fn with_pending_hook(mut self, hook: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.pending_hook = Some(Box::new(hook));
        self
    }

    pub fn with_save_hook(mut self, hook: impl Fn(&PolicyState) + Send + Sync + 'static) -> Self {
        self.save = Some(Box::new(hook));
        self
    }

    pub fn with_log_hook(mut self, hook: impl Fn(&LogEntry) + Send + Sync + 'static) -> Self {
        self.log_hook = Some(Box::new(hook));
        self
    }

    pub fn into_arc(self) -> Arc<Self> {
        Arc::new(self)
    }

    pub fn state(&self) -> PolicyState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn update(&self, change: impl FnOnce(&mut PolicyState)) -> PolicyState {
        let snapshot = match self.state.lock() {
            Ok(mut state) => {
                change(&mut state);
                state.clone()
            }
            Err(_) => return PolicyState::default(),
        };
        if let Some(save) = &self.save {
            save(&snapshot);
        }
        snapshot
    }

    pub fn set_assistants_allowed(&self, allowed: bool) {
        self.update(|state| state.assistants_allowed = allowed);
    }

    /// Records the user's answer for a client name and clears it from pending.
    pub fn decide(&self, client_name: &str, allow: bool) {
        let name = normalize_name(client_name);
        self.update(|state| {
            state.pending.remove(&name);
            state.clients.insert(name, allow);
        });
    }

    /// Approves names in advance (the in-app Connect knows which names its assistant uses).
    pub fn preapprove(&self, client_names: &[&str]) {
        self.update(|state| {
            for name in client_names {
                let name = normalize_name(name);
                state.pending.remove(&name);
                state.clients.insert(name, true);
            }
        });
    }

    /// Forgets a client's answer (used when an assistant is disconnected).
    pub fn forget(&self, client_name: &str) {
        let name = normalize_name(client_name);
        self.update(|state| {
            state.pending.remove(&name);
            state.clients.remove(&name);
        });
    }

    pub fn pending(&self) -> Vec<String> {
        self.state().pending.into_iter().collect()
    }

    /// Most recent rows first.
    pub fn log(&self) -> Vec<LogEntry> {
        let mut rows = self.log.lock().map(|rows| rows.clone()).unwrap_or_default();
        rows.reverse();
        rows
    }

    pub fn clear_log(&self) {
        if let Ok(mut rows) = self.log.lock() {
            rows.clear();
        }
    }
}

impl AccessPolicy for SharedPolicy {
    fn assistants_allowed(&self) -> bool {
        self.state
            .lock()
            .map(|s| s.assistants_allowed)
            .unwrap_or(false)
    }

    fn client_decision(&self, client_name: &str) -> ClientDecision {
        let name = normalize_name(client_name);
        let known = self
            .state
            .lock()
            .ok()
            .and_then(|state| state.clients.get(&name).copied());
        match known {
            Some(true) => ClientDecision::Allow,
            Some(false) => ClientDecision::Deny,
            None => {
                let already = self
                    .state
                    .lock()
                    .map(|s| s.pending.contains(&name))
                    .unwrap_or(false);
                if !already {
                    let shown = display_name(client_name, &name);
                    self.update(|state| {
                        state.pending.insert(name.clone());
                        state.names.insert(name.clone(), shown.clone());
                    });
                    if let Some(hook) = &self.pending_hook {
                        hook(&shown);
                    }
                }
                ClientDecision::Ask
            }
        }
    }

    fn record(&self, entry: LogEntry) {
        if let Some(hook) = &self.log_hook {
            hook(&entry);
        }
        if let Ok(mut rows) = self.log.lock() {
            rows.push(entry);
            let overflow = rows.len().saturating_sub(MEMORY_LOG_ROWS);
            if overflow > 0 {
                rows.drain(..overflow);
            }
        }
    }
}

/// The cleaned name as the assistant sent it, or the compared name when nothing is left.
fn display_name(raw: &str, key: &str) -> String {
    let cleaned = crate::text::sanitize_line(raw, 100);
    if cleaned.is_empty() {
        key.to_string()
    } else {
        cleaned
    }
}

/// Client names are compared trimmed and lower-cased, capped at 100 characters.
pub fn normalize_name(name: &str) -> String {
    let cleaned = crate::text::sanitize_line(name, 100).to_lowercase();
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn unknown_clients_wait_for_an_answer() {
        let saves = Arc::new(AtomicUsize::new(0));
        let counter = saves.clone();
        let policy = SharedPolicy::default().with_save_hook(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        assert!(!policy.assistants_allowed());
        policy.set_assistants_allowed(true);
        assert_eq!(policy.client_decision("Claude Code"), ClientDecision::Ask);
        assert_eq!(policy.client_decision("claude code"), ClientDecision::Ask);
        assert_eq!(policy.pending(), vec!["claude code".to_string()]);
        policy.decide("Claude Code", true);
        assert_eq!(policy.client_decision("CLAUDE CODE"), ClientDecision::Allow);
        assert!(policy.pending().is_empty());
        policy.decide("other", false);
        assert_eq!(policy.client_decision("other"), ClientDecision::Deny);
        policy.preapprove(&["cursor-vscode"]);
        assert_eq!(
            policy.client_decision("cursor-vscode"),
            ClientDecision::Allow
        );
        policy.forget("cursor-vscode");
        assert_eq!(policy.client_decision("cursor-vscode"), ClientDecision::Ask);
        assert!(saves.load(Ordering::SeqCst) >= 5);
    }

    #[test]
    fn the_question_shows_the_name_the_assistant_sent() {
        let announced = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = announced.clone();
        let policy = SharedPolicy::default().with_pending_hook(move |name| {
            seen.lock().unwrap().push(name.to_string());
        });
        policy.set_assistants_allowed(true);
        assert_eq!(
            policy.client_decision("  Claude\u{200B} Desktop "),
            ClientDecision::Ask
        );
        assert_eq!(
            policy.client_decision("claude desktop"),
            ClientDecision::Ask
        );
        // One question, in the assistant's own spelling, with hidden characters removed.
        assert_eq!(
            *announced.lock().unwrap(),
            vec!["Claude Desktop".to_string()]
        );
        let state = policy.state();
        assert_eq!(state.pending.iter().next().unwrap(), "claude desktop");
        assert_eq!(state.display_name("claude desktop"), "Claude Desktop");
        assert_eq!(state.display_name("never seen"), "never seen");
        // Answering with the shown name still matches.
        policy.decide("Claude Desktop", true);
        assert_eq!(
            policy.client_decision("CLAUDE DESKTOP"),
            ClientDecision::Allow
        );
        assert_eq!(
            policy.state().display_name("claude desktop"),
            "Claude Desktop"
        );
    }

    #[test]
    fn states_saved_before_display_names_still_load() {
        let old = r#"{"assistants_allowed":true,"clients":{"codex":true},"pending":["x"]}"#;
        let state: PolicyState = serde_json::from_str(old).unwrap();
        assert!(state.assistants_allowed);
        assert!(state.names.is_empty());
        assert_eq!(state.display_name("x"), "x");
    }

    #[test]
    fn log_keeps_lengths_newest_first() {
        let policy = SharedPolicy::default();
        for (index, tool) in ["search", "fetch"].iter().enumerate() {
            policy.record(LogEntry {
                at_ms: index as u64,
                client_name: "x".into(),
                client_version: "1".into(),
                tool: tool.to_string(),
                result_count: 3,
                query_len: 12,
                decision: "allow".into(),
            });
        }
        let rows = policy.log();
        assert_eq!(rows[0].tool, "fetch");
        assert_eq!(rows[1].query_len, 12);
        policy.clear_log();
        assert!(policy.log().is_empty());
    }
}
