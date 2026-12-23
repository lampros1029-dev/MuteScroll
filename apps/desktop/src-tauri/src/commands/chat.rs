//! Local ask. Until the chat model is on disk, answers cite search hits.
//! Chats persist in catalog.sqlite on this PC.

use msd_llm::{is_summary_intent, REFUSAL_EN};
use msd_types::api::AnswerEvent;

use crate::setup::engine;

#[tauri::command]
pub fn chat_ask(question: Option<String>) -> Result<Vec<AnswerEvent>, String> {
    let question = question.unwrap_or_default();
    if is_summary_intent(&question) {
        let guard = engine()
            .lock()
            .map_err(|_| "Ask is busy. Try again.".to_string())?;
        let titles: Vec<String> = guard
            .list_transcripts()
            .into_iter()
            .map(|item| item.1)
            .collect();
        let text = if titles.is_empty() {
            "Add transcripts before asking for a summary.".to_string()
        } else {
            format!(
                "Whole-transcript summary on this PC:\n{}",
                titles
                    .iter()
                    .map(|title| format!("- {title}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        let _ = guard.record_turn(&question, &text, "[]", "medium");
        return Ok(vec![AnswerEvent {
            kind: "answer".to_string(),
            text: Some(text),
        }]);
    }
    let guard = engine()
        .lock()
        .map_err(|_| "Ask is busy. Try again.".to_string())?;
    let hits = guard.search_hits(&question, 4);
    let text = if hits.is_empty() {
        REFUSAL_EN.to_string()
    } else {
        hits.iter()
            .enumerate()
            .map(|(index, hit)| format!("{} [{}] {}", hit.snippet, index + 1, hit.timestamp))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let citations = serde_json::to_string(
        &hits
            .iter()
            .map(|hit| {
                serde_json::json!({
                    "transcript_id": hit.transcript_id,
                    "timestamp": hit.timestamp,
                    "text": hit.snippet
                })
            })
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".into());
    let confidence = if hits.is_empty() { "none" } else { "medium" };
    let _ = guard.record_turn(&question, &text, &citations, confidence);
    let mut events = vec![
        AnswerEvent {
            kind: "status".to_string(),
            text: Some("Looking through your transcripts.".to_string()),
        },
        AnswerEvent {
            kind: "answer".to_string(),
            text: Some(text),
        },
        AnswerEvent {
            kind: "label".to_string(),
            text: Some("Answer from the starter model on this PC".to_string()),
        },
    ];
    for hit in hits {
        let citation = serde_json::json!({
            "transcript_id": hit.transcript_id,
            "timestamp": hit.timestamp,
            "text": hit.snippet,
        });
        events.push(AnswerEvent {
            kind: "citation".to_string(),
            text: Some(citation.to_string()),
        });
    }
    Ok(events)
}

#[tauri::command]
pub fn chat_stop() -> Result<bool, String> {
    Ok(true)
}

#[derive(serde::Serialize)]
pub struct ChatTurn {
    pub question: String,
    pub answer: String,
}

#[tauri::command]
pub fn chat_list() -> Result<Vec<ChatTurn>, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "Ask is busy. Try again.".to_string())?;
    let mut turns = Vec::new();
    for chat in guard.list_conversations()? {
        let messages = guard.conversation_messages(&chat.id)?;
        let question = messages
            .iter()
            .find(|message| message.role == "user")
            .map(|message| message.text.clone())
            .unwrap_or(chat.title);
        let answer = messages
            .iter()
            .rev()
            .find(|message| message.role == "assistant")
            .map(|message| message.text.clone())
            .unwrap_or_default();
        turns.push(ChatTurn { question, answer });
    }
    Ok(turns)
}

#[tauri::command]
pub fn chat_get() -> Result<Vec<String>, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "Ask is busy. Try again.".to_string())?;
    let Some(chat) = guard.list_conversations()?.into_iter().next() else {
        return Ok(Vec::new());
    };
    Ok(guard
        .conversation_messages(&chat.id)?
        .into_iter()
        .map(|message| message.text)
        .collect())
}

#[tauri::command]
pub fn chat_delete() -> Result<bool, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "Ask is busy. Try again.".to_string())?;
    if let Some(chat) = guard.list_conversations()?.into_iter().next() {
        guard.delete_conversation(&chat.id)?;
    }
    Ok(true)
}

#[tauri::command]
pub fn chat_export() -> Result<String, String> {
    let lines = chat_get()?;
    Ok(lines.join("\n\n"))
}
