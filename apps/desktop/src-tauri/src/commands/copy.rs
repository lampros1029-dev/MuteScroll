//! Copy for answers and passages (ULTRAPLAN §3.13, §3.14, §4.8).
//! - `copy_answer`: the answer, its `[n] Title @ [12:34]–[13:10] — <link>` lines, and the AI
//!   footer.
//! - `copy_cited_passages`: verbatim `[mm:ss] Speaker N: text` lines with title and link, from the
//!   latest answer or from a search, for pasting into a browser assistant. No AI footer: the
//!   lines are the transcript's own words.
//! - `copy_cited`: the first cited passage as a `Citation` (Phase 1 shape).

use msd_index::CatalogStore;
use msd_llm::copytext::{answer_copy, cited_passages};
use msd_llm::lang::{self, Lang};
use msd_types::api::{AnswerSource, Citation};

use crate::setup::{catalog, engine};

fn busy() -> String {
    "Copy is busy. Try again.".to_string()
}

/// The latest assistant message of a conversation: its text, cited sources, model and status.
struct LatestAnswer {
    text: String,
    cited: Vec<AnswerSource>,
    model: String,
    status: String,
}

/// The latest assistant message of a conversation (the latest conversation when no id).
fn latest_answer(
    store: &CatalogStore,
    conversation_id: Option<&str>,
) -> Result<Option<LatestAnswer>, String> {
    let id = match conversation_id.filter(|id| !id.is_empty()) {
        Some(id) => id.to_string(),
        None => match store.latest_conversation()? {
            Some(conversation) => conversation.id,
            None => return Ok(None),
        },
    };
    let views = crate::commands::chat::conversation_view(store, &id)?;
    Ok(views
        .into_iter()
        .rev()
        .find(|m| m.role == "assistant")
        .map(|m| LatestAnswer {
            text: m.text,
            cited: m.citations,
            model: m.model,
            status: m.status,
        }))
}

/// Copy text for the latest answer: the answer, its citation lines and the AI footer.
/// Text no model wrote (refusals, notices) is copied as it is.
pub fn answer_copy_text(
    store: &CatalogStore,
    conversation_id: Option<&str>,
) -> Result<String, String> {
    let Some(latest) = latest_answer(store, conversation_id)? else {
        return Ok(String::new());
    };
    if latest.model.is_empty() || latest.status == "refused" {
        return Ok(latest.text);
    }
    let lang: Lang = lang::detect(&latest.text);
    Ok(answer_copy(
        &latest.text,
        &latest.cited,
        &latest.model,
        env!("CARGO_PKG_VERSION"),
        lang,
    ))
}

/// Verbatim cited lines of the latest answer, without an AI footer.
pub fn cited_copy_text(
    store: &CatalogStore,
    conversation_id: Option<&str>,
) -> Result<String, String> {
    Ok(match latest_answer(store, conversation_id)? {
        Some(latest) => cited_passages_text(&latest.cited),
        None => String::new(),
    })
}

/// Sources a query would cite (search results as passages), for Copy cited passages on Search.
fn query_sources(query: &str) -> Result<Vec<AnswerSource>, String> {
    let question = engine()
        .lock()
        .map_err(|_| busy())?
        .answer_question_job(query, None);
    if let Some(question) = question {
        question.run();
    }
    let job = engine()
        .lock()
        .map_err(|_| busy())?
        .answer_rerank_job(query, None, None, None, "t2", false);
    if let Some(job) = job {
        job.run();
    }
    let guard = engine().lock().map_err(|_| busy())?;
    let ctx = guard.answer_context(query, None, None, None, "t2", false)?;
    Ok(if ctx.sources.is_empty() {
        ctx.closest
    } else {
        ctx.sources
    })
}

/// Passage lines as stored: L1 passages are already `[mm:ss] Speaker N: text` lines.
fn passage_lines(source: &AnswerSource) -> Vec<String> {
    source
        .text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            if line.starts_with('[') || line.starts_with('¶') {
                line.to_string()
            } else {
                format!("{} {line}", source.timestamp)
            }
        })
        .collect()
}

pub fn cited_passages_text(sources: &[AnswerSource]) -> String {
    cited_passages(sources, &passage_lines)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn copy_answer(conversation_id: Option<String>) -> Result<String, String> {
    let Some(store) = catalog() else {
        return Ok(String::new());
    };
    let guard = store.lock().map_err(|_| busy())?;
    answer_copy_text(&guard, conversation_id.as_deref())
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn copy_cited_passages(
    conversation_id: Option<String>,
    query: Option<String>,
) -> Result<String, String> {
    if let Some(query) = query.filter(|q| !q.trim().is_empty()) {
        return Ok(cited_passages_text(&query_sources(&query)?));
    }
    let Some(store) = catalog() else {
        return Ok(String::new());
    };
    let guard = store.lock().map_err(|_| busy())?;
    cited_copy_text(&guard, conversation_id.as_deref())
}

/// Phase 1 shape: the first cited passage of the latest answer, or the best passage for a query.
#[tauri::command(async, rename_all = "snake_case")]
pub fn copy_cited(
    query: Option<String>,
    conversation_id: Option<String>,
) -> Result<Citation, String> {
    let sources = match query.filter(|q| !q.trim().is_empty()) {
        Some(query) => query_sources(&query)?,
        None => match catalog() {
            Some(store) => {
                let guard = store.lock().map_err(|_| busy())?;
                latest_answer(&guard, conversation_id.as_deref())?
                    .map(|latest| latest.cited)
                    .unwrap_or_default()
            }
            None => Vec::new(),
        },
    };
    Ok(match sources.first() {
        Some(source) => Citation {
            transcript_id: source.transcript_id.clone(),
            timestamp: source.timestamp.clone(),
            text: passage_lines(source).join("\n"),
        },
        None => Citation {
            transcript_id: String::new(),
            timestamp: String::new(),
            text: String::new(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passage_lines_keep_stamps_and_add_missing_ones() {
        let source = AnswerSource {
            n: 1,
            title: "Talk".into(),
            timestamp: "[12:34]".into(),
            text: "[12:34] Speaker 1: Price.\nSpeaker 2: Per seat.\n".into(),
            open_url: "mutescroll-desktop://open?transcript=t&t=754".into(),
            ..AnswerSource::default()
        };
        assert_eq!(
            passage_lines(&source),
            vec!["[12:34] Speaker 1: Price.", "[12:34] Speaker 2: Per seat."]
        );
        let text = cited_passages_text(&[source]);
        assert!(text.starts_with("«Talk» · [12:34]\nmutescroll-desktop://open?transcript=t&t=754\n[12:34] Speaker 1: Price."));
    }

    #[test]
    fn copies_answers_with_footer_cited_lines_verbatim_and_refusals_as_they_are() {
        use msd_types::api::ChatDone;
        let store = CatalogStore::open_in_memory().unwrap();
        assert_eq!(answer_copy_text(&store, None).unwrap(), "");
        let source = AnswerSource {
            n: 1,
            transcript_id: "t1".into(),
            title: "Pricing talk".into(),
            timestamp: "[12:34]".into(),
            end_timestamp: "[13:10]".into(),
            citation: "Pricing talk @ [12:34]–[13:10]".into(),
            text: "[12:34] Speaker 1: The price is 20 euros per seat.".into(),
            open_url: "mutescroll-desktop://open?transcript=t1&t=754".into(),
            ..AnswerSource::default()
        };
        let answered = ChatDone {
            request_id: "r1".into(),
            kind: "answer".into(),
            status: "answered".into(),
            text: "They charge 20 euros per seat [1].".into(),
            sources: vec![source],
            cited: vec![1],
            label: "AI answer from Qwen3.5-2B on this PC".into(),
            model: Some("Qwen3.5-2B".into()),
            ..ChatDone::default()
        };
        let chat = crate::commands::chat::persist_turn(
            &store,
            None,
            "default",
            "What is the price?",
            &answered,
            "t3",
        )
        .unwrap();
        let copied = answer_copy_text(&store, Some(&chat)).unwrap();
        assert!(copied.starts_with("They charge 20 euros per seat [1]."));
        assert!(copied.contains("[1] "));
        assert!(copied.contains("Pricing talk"));
        assert!(copied.contains("AI-generated by Qwen3.5-2B in MuteScroll Desktop"));
        let cited = cited_copy_text(&store, Some(&chat)).unwrap();
        assert!(cited.contains("[12:34] Speaker 1: The price is 20 euros per seat."));
        assert!(!cited.contains("AI-generated"));

        // A refusal in the same chat is copied word for word, without a footer.
        let refused = ChatDone {
            request_id: "r2".into(),
            kind: "answer".into(),
            status: "refused".into(),
            text: "Your transcripts don't cover this.".into(),
            ..ChatDone::default()
        };
        crate::commands::chat::persist_turn(
            &store,
            Some(&chat),
            "default",
            "And the weather?",
            &refused,
            "t3",
        )
        .unwrap();
        assert_eq!(
            answer_copy_text(&store, None).unwrap(),
            "Your transcripts don't cover this."
        );
    }
}
