//! Serves the desktop MCP server (`mutescroll-library`, "MuteScroll Desktop") on the per-user
//! named pipe from the app process, where the engine lives (lane L4).
//!
//! Startup contract (lane L5 calls these from `setup.rs`): [`start`] and [`stop`].
//! Consent is enforced here, not only in the UI: the "Allow assistants" switch and the per-client
//! answers are persisted in the catalog settings; the Connections log keeps the query length
//! only (D22).

use std::sync::{Arc, Mutex, OnceLock};

use msd_mcp::backend::{AskCitation, AskOutcome, AskRequest, BackendError, ChatbotInfo, Passage};
use msd_mcp::engine_backend::{EngineBackend, EngineHandle, DEFAULT_LIBRARY_ID};
use msd_mcp::pipe::SessionHook;
use msd_mcp::{DesktopServer, LogEntry, PipeHost, PolicyState, SharedPolicy};
use msd_types::api::{AnswerSource, ChatDone};

/// Catalog setting that stores [`PolicyState`] as JSON.
pub const POLICY_SETTING: &str = "assistants.policy";
/// Tauri event sent when an assistant the user has not answered for calls a tool.
pub const PENDING_EVENT: &str = "assistants://pending";

static HOST: Mutex<Option<PipeHost>> = Mutex::new(None);
static POLICY: OnceLock<Arc<SharedPolicy>> = OnceLock::new();

fn load_state() -> PolicyState {
    crate::setup::catalog()
        .and_then(|store| {
            store
                .lock()
                .ok()
                .and_then(|g| g.setting(POLICY_SETTING).ok().flatten())
        })
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

fn save_state(state: &PolicyState) {
    let Some(store) = crate::setup::catalog() else {
        return;
    };
    if let (Ok(guard), Ok(json)) = (store.lock(), serde_json::to_string(state)) {
        if let Err(err) = guard.set_setting(POLICY_SETTING, &json) {
            tracing::warn!("assistant settings not saved: {err}");
        }
    }
}

fn log_row(entry: &LogEntry) {
    crate::headless::touch();
    let Some(store) = crate::setup::catalog() else {
        return;
    };
    if let Ok(guard) = store.lock() {
        let _ = guard.append_connection(
            &entry.client_name,
            &entry.tool,
            i64::from(entry.result_count),
            i64::from(entry.query_len),
            &entry.decision,
        );
    }
}

fn announce_pending(client: &str) {
    use tauri::Emitter;
    tracing::info!(client, "assistant waits for the user's answer");
    if let Some(app) = crate::setup::app_handle() {
        let _ = app.emit(PENDING_EVENT, client.to_string());
        // Tray or headless: nobody sees the page's question, so a notification asks.
        crate::setup::approval_requested(app, client);
    }
}

/// The process-wide consent policy (shared by the pipe server and the Connect commands).
pub fn policy() -> Arc<SharedPolicy> {
    POLICY
        .get_or_init(|| {
            Arc::new(
                SharedPolicy::new(load_state())
                    .with_save_hook(save_state)
                    .with_log_hook(log_row)
                    .with_pending_hook(announce_pending),
            )
        })
        .clone()
}

fn passage_of(source: &AnswerSource) -> Passage {
    Passage {
        id: source.chunk_id.clone(),
        transcript_id: source.transcript_id.clone(),
        start_ms: source.start_ms,
        end_ms: source.end_ms,
        seg_from: 0,
        speaker: source.speakers.first().cloned(),
        snippet: source.quote.clone(),
        uncertain_words: source.uncertain_words.clone(),
        score: source.score,
        link: source
            .source_url
            .clone()
            .or_else(|| (!source.open_url.is_empty()).then(|| source.open_url.clone())),
    }
}

/// Maps lane L3's answer to the MCP `ask` result.
pub fn outcome_of(done: ChatDone) -> Result<AskOutcome, BackendError> {
    match done.status.as_str() {
        "no_model" if !crate::commands::components::answers_possible() => {
            return Err(BackendError::AnswersNotPossible)
        }
        "no_model" => return Err(BackendError::ModelUnavailable),
        "failed" | "timeout" => {
            let reason = done
                .error
                .clone()
                .filter(|e| !e.trim().is_empty())
                .unwrap_or(done.text);
            return Err(BackendError::Unavailable(format!(
                "MuteScroll Desktop could not answer: {reason}"
            )));
        }
        "stopped" => {
            return Err(BackendError::Unavailable(
                "The answer was stopped in MuteScroll Desktop. Ask again.".into(),
            ))
        }
        _ => {}
    }
    let answered = done.status == "answered";
    let citations = if answered {
        done.citations
            .iter()
            .map(|source| AskCitation {
                n: source.n,
                passage: passage_of(source),
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut notes: Vec<String> = done.flags.clone();
    if done.low_confidence {
        notes.push("The passages only partly match the question.".into());
    }
    Ok(AskOutcome {
        answer: done.text,
        citations,
        confidence: if answered {
            done.confidence
        } else {
            "none".into()
        },
        model: done
            .model
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| "the local model".into()),
        note: (!notes.is_empty()).then(|| notes.join(" ")),
    })
}

fn ask_hook(request: &AskRequest) -> Result<AskOutcome, BackendError> {
    use crate::commands::chat::{new_request_id, run_ask, AskArgs, AskEnv, NoSink};
    let env = AskEnv {
        engine: crate::setup::engine(),
        catalog: crate::setup::catalog(),
        model: msd_types::models().chat(),
        coming: Some(&crate::commands::chat::model_for_assistant),
        gate: msd_llm::GenerationGate::global(),
        limits: None,
    };
    let library = match request.libraries.as_slice() {
        [one] if one != DEFAULT_LIBRARY_ID => Some(one.clone()),
        _ => None,
    };
    let _busy = crate::headless::begin("answer");
    let done = run_ask(
        &env,
        AskArgs {
            question: request.question.clone(),
            chatbot: request.chatbot.as_ref().map(|bot| bot.id.clone()),
            library,
            transcript_id: request.transcript_id.clone(),
            request_id: new_request_id(),
            shared_only: true,
            persist: false,
            ..AskArgs::default()
        },
        &NoSink,
    );
    outcome_of(done)
}

fn chatbot_hook(wanted: &str) -> Result<Option<ChatbotInfo>, BackendError> {
    let Some(store) = crate::setup::catalog() else {
        return Ok(None);
    };
    let guard = store
        .lock()
        .map_err(|_| BackendError::Unavailable("Chatbots are busy. Try again.".into()))?;
    let profiles =
        crate::commands::chatbot::list_profiles(&guard).map_err(BackendError::Unavailable)?;
    let folded = wanted.trim().to_lowercase();
    Ok(profiles
        .into_iter()
        .find(|p| p.id.to_lowercase() == folded || p.name.trim().to_lowercase() == folded)
        .map(|p| ChatbotInfo {
            libraries: (!p.library_ids.is_empty()).then(|| p.library_ids.clone()),
            id: p.id,
            name: p.name,
            instructions: p.instructions,
        }))
}

fn server() -> DesktopServer {
    let backend = EngineBackend::new(EngineHandle::Lazy(crate::setup::engine))
        .with_ask(Arc::new(ask_hook))
        .with_chatbots(Arc::new(chatbot_hook));
    DesktopServer::new(Arc::new(backend), policy(), env!("CARGO_PKG_VERSION"))
}

/// Serves the pipe from this process. Returns quickly; connections are handled on the host's
/// own thread. A second app process (or a program squatting the name) makes this fail.
pub fn start() -> Result<(), String> {
    let mut host = HOST
        .lock()
        .map_err(|_| "The assistant pipe is busy.".to_string())?;
    if host.is_some() {
        return Ok(());
    }
    let name = msd_mcp::default_pipe_name()?;
    let session: SessionHook =
        Arc::new(|| Box::new(crate::headless::begin("mcp_client")) as Box<dyn Send>);
    *host = Some(PipeHost::start_with(name.clone(), server(), Some(session))?);
    drop(host);
    // The pipe name ends in the account SID: log it masked (diagnostics bundles carry the log).
    tracing::info!(pipe = %masked_pipe_name(&name), "assistant pipe listening");
    std::thread::Builder::new()
        .name("msd-bridge-install".into())
        .spawn(crate::bridge_update::install_quietly)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Stops accepting assistant connections and ends open sessions.
pub fn stop() {
    let host = HOST.lock().ok().and_then(|mut host| host.take());
    if let Some(host) = host {
        host.stop();
        tracing::info!("assistant pipe stopped");
    }
}

/// Assistant id for a `clientInfo.name` (`claude-code`, `codex`, `cursor`, `vscode`,
/// `claude-desktop`), so the Connect screen can match its own ids.
pub fn assistant_for_client(client_name: &str) -> Option<&'static str> {
    let folded = client_name.trim().to_lowercase();
    msd_clientcfg::ClientId::ALL
        .into_iter()
        .find(|id| id.client_info_names().iter().any(|n| *n == folded))
        .map(|id| id.as_str())
}

/// The pipe name with the account SID replaced, for logs.
pub fn masked_pipe_name(name: &str) -> String {
    match name.find("-S-1-") {
        Some(at) => format!("{}-<user SID>", &name[..at]),
        None => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logged_pipe_name_hides_the_account_sid() {
        let name = r"\\.\pipe\mutescroll-library-S-1-5-21-1-2-3-1001";
        assert_eq!(
            masked_pipe_name(name),
            r"\\.\pipe\mutescroll-library-<user SID>"
        );
        assert_eq!(masked_pipe_name("plain"), "plain");
    }

    fn source(n: u32) -> AnswerSource {
        AnswerSource {
            n,
            chunk_id: format!("c{n}"),
            transcript_id: "t1".into(),
            title: "Talk".into(),
            start_ms: Some(72_000),
            timestamp: "[01:12]".into(),
            text: "[01:12] Speaker 1: costs 1,000 euros".into(),
            quote: "costs 1,000 euros".into(),
            open_url: "mutescroll-desktop://open?transcript=t1&t=72".into(),
            ..AnswerSource::default()
        }
    }

    #[test]
    fn maps_answers_refusals_and_missing_models() {
        let done = ChatDone {
            status: "answered".into(),
            text: "It costs 1,000 euros [1].".into(),
            sources: vec![source(1), source(2)],
            cited: vec![1],
            model: Some("Qwen3.5-2B".into()),
            confidence: "high".into(),
            ..ChatDone::default()
        }
        .finish_fields();
        let outcome = outcome_of(done).unwrap();
        assert_eq!(outcome.citations.len(), 1);
        assert_eq!(outcome.citations[0].passage.id, "c1");
        assert_eq!(
            outcome.citations[0].passage.link.as_deref(),
            Some("mutescroll-desktop://open?transcript=t1&t=72")
        );
        assert_eq!(outcome.model, "Qwen3.5-2B");
        let refused = outcome_of(
            ChatDone {
                status: "refused".into(),
                text: "Your transcripts don't cover this.".into(),
                ..ChatDone::default()
            }
            .finish_fields(),
        )
        .unwrap();
        assert!(refused.citations.is_empty());
        assert_eq!(refused.confidence, "none");
        let missing = outcome_of(ChatDone {
            status: "no_model".into(),
            ..ChatDone::default()
        });
        assert_eq!(missing.unwrap_err(), BackendError::ModelUnavailable);
    }

    #[test]
    fn maps_client_names_to_assistant_ids() {
        assert_eq!(assistant_for_client("claude-code"), Some("claude-code"));
        assert_eq!(assistant_for_client("Visual Studio Code"), Some("vscode"));
        assert_eq!(assistant_for_client("codex-mcp-client"), Some("codex"));
        assert_eq!(assistant_for_client("something-else"), None);
    }
}
