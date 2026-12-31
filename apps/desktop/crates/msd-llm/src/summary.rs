//! Whole-transcript summaries (D34 override): map-reduce over every part of one transcript.
//! Parts are numbered once for the whole transcript, so the `[n]` citations written in the map
//! notes still point at the right lines in the final summary. Progress goes out as
//! `summary_progress` status events (`done` of `total` model calls). The result is labelled as
//! an AI summary and passes the same number and citation checks as answers.

use msd_types::texts::{fill, texts};
use std::sync::Arc;

use msd_types::api::{AnswerSource, ChatDone};
use msd_types::{ChatMessage, ChatModel, ChatRole, GenParams};

use crate::answer::{
    badge, failed_text, load_timeout_text, no_model_text, status_text, stopped_text, timeout_text,
    truncated_text, Event,
};
use crate::budget::Tier;
use crate::cancel::CancelToken;
use crate::label::{ai_label, display_model_name};
use crate::lang::{self, Lang};
use crate::pack::split_sentences;
use crate::profile::Profile;
use crate::prompt::{
    source_block, summary_map_message, summary_map_prompt, summary_message, summary_notes_message,
    summary_prompt,
};
use crate::stream::{stream_cancellable, Limits, StopReason, StreamEvent};
use crate::verify::{cited_sources, verify_answer};

#[derive(Debug, Clone)]
pub struct SummaryRequest {
    pub request_id: String,
    pub transcript_id: String,
    pub title: String,
    /// The question that asked for the summary, if any (decides the language when `auto`).
    pub question: Option<String>,
    /// The transcript's language, used when there is no question.
    pub transcript_language: Option<String>,
    pub profile: Profile,
    pub tier: Option<Tier>,
    pub limits: Option<Limits>,
    pub conversation_id: Option<String>,
}

impl SummaryRequest {
    pub fn new(request_id: &str, transcript_id: &str, title: &str, profile: Profile) -> Self {
        Self {
            request_id: request_id.to_string(),
            transcript_id: transcript_id.to_string(),
            title: title.to_string(),
            question: None,
            transcript_language: None,
            profile,
            tier: None,
            limits: None,
            conversation_id: None,
        }
    }
}

fn empty_text(lang: Lang) -> &'static str {
    texts(lang).summary_empty
}

fn progress_text(lang: Lang, done: usize, total: usize) -> String {
    fill(
        texts(lang).summary_progress,
        &[("done", &done.to_string()), ("total", &total.to_string())],
    )
}

const MAP_TOKENS: u32 = 320;
const MARGIN: u32 = 96;

/// Group consecutive items so each group's text fits `budget` tokens. An item that is larger
/// than the budget on its own is cut back to whole sentences that fit.
fn batches(
    sources: &[AnswerSource],
    budget: u32,
    count: &dyn Fn(&str) -> u32,
) -> Vec<Vec<AnswerSource>> {
    let mut out: Vec<Vec<AnswerSource>> = Vec::new();
    let mut current: Vec<AnswerSource> = Vec::new();
    let mut used = 0u32;
    for source in sources {
        let mut item = source.clone();
        let mut tokens = count(&source_block(&item));
        if tokens > budget {
            let sentences = split_sentences(&item.text);
            let mut kept = String::new();
            for sentence in sentences {
                let next = if kept.is_empty() {
                    sentence.clone()
                } else {
                    format!("{kept} {sentence}")
                };
                let probe = AnswerSource {
                    text: next.clone(),
                    ..item.clone()
                };
                if count(&source_block(&probe)) > budget {
                    break;
                }
                kept = next;
            }
            item.text = kept;
            tokens = count(&source_block(&item));
        }
        if !current.is_empty() && used + tokens > budget {
            out.push(std::mem::take(&mut current));
            used = 0;
        }
        used += tokens;
        current.push(item);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn note_batches(notes: &[String], budget: u32, count: &dyn Fn(&str) -> u32) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut used = 0u32;
    for note in notes {
        let tokens = count(note) + 2;
        if !current.is_empty() && used + tokens > budget {
            out.push(std::mem::take(&mut current));
            used = 0;
        }
        used += tokens;
        current.push(note.clone());
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Summarize one whole transcript. `parts` are every passage in order, numbered 1..n.
pub fn summarize(
    req: &SummaryRequest,
    parts: &[AnswerSource],
    model: Option<Arc<dyn ChatModel>>,
    cancel: &CancelToken,
    on_event: &mut dyn FnMut(Event<'_>),
) -> ChatDone {
    summarize_inner(req, parts, model, cancel, on_event).finish_fields()
}

fn summarize_inner(
    req: &SummaryRequest,
    parts: &[AnswerSource],
    model: Option<Arc<dyn ChatModel>>,
    cancel: &CancelToken,
    on_event: &mut dyn FnMut(Event<'_>),
) -> ChatDone {
    let profile = req.profile.clone().normalized();
    let basis = req
        .question
        .clone()
        .filter(|q| !q.trim().is_empty())
        .unwrap_or_else(|| {
            parts
                .iter()
                .take(5)
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        });
    let asked = req.question.as_deref().unwrap_or_default();
    let lang = Lang::from_code(&profile.language)
        .or_else(|| crate::intent::summary_language(asked))
        .or_else(|| req.transcript_language.as_deref().and_then(Lang::from_code))
        .unwrap_or_else(|| lang::detect(&basis));
    let mut done = ChatDone {
        request_id: req.request_id.clone(),
        kind: "summary".into(),
        conversation_id: req.conversation_id.clone(),
        chatbot_id: profile.id.clone(),
        confidence: "high".into(),
        language: lang.code().into(),
        ..ChatDone::default()
    };
    let parts: Vec<AnswerSource> = parts
        .iter()
        .filter(|p| !p.text.trim().is_empty())
        .cloned()
        .collect();
    if parts.is_empty() {
        done.status = "empty".into();
        done.text = empty_text(lang).into();
        done.confidence = "none".into();
        return done;
    }
    let Some(model) = model else {
        done.status = "no_model".into();
        done.text = no_model_text(lang).into();
        return done;
    };
    let tier = req
        .tier
        .unwrap_or_else(|| Tier::from_context(model.context_tokens()));
    let budget = tier.budget();
    let limits = req
        .limits
        .unwrap_or_else(|| Limits::for_seconds(budget.first_token_limit_s, budget.total_limit_s));
    let ctx = if model.context_tokens() == 0 {
        budget.ctx
    } else {
        model.context_tokens()
    };
    let count = |text: &str| model.count_tokens(text);
    let map_system = summary_map_prompt(lang);
    let final_from_sources = summary_prompt(&profile, lang, false);
    let final_from_notes = summary_prompt(&profile, lang, true);
    let final_tokens = budget.answer_cap.max(500);
    let title_tokens = count(&req.title) + 24;
    let map_room = ctx.saturating_sub(count(&map_system) + MAP_TOKENS + title_tokens + MARGIN);
    let direct_room =
        ctx.saturating_sub(count(&final_from_sources) + final_tokens + title_tokens + MARGIN);
    let notes_room =
        ctx.saturating_sub(count(&final_from_notes) + final_tokens + title_tokens + MARGIN);

    let total_source_tokens: u32 = parts.iter().map(|p| count(&source_block(p))).sum();
    let model_id = model.model_id();
    done.model = Some(display_model_name(&model_id));
    done.sources = parts.clone();
    let loading = status_text("loading", lang, 0);

    let call = |messages: Vec<ChatMessage>,
                max_tokens: u32,
                stream_to_ui: bool,
                on_event: &mut dyn FnMut(Event<'_>)| {
        let params = GenParams {
            max_tokens,
            temperature: 0.2,
            stop: Vec::new(),
        };
        stream_cancellable(
            Arc::clone(&model),
            messages,
            params,
            cancel,
            &limits,
            &mut |event| match event {
                StreamEvent::Delta(text) if stream_to_ui => on_event(Event::Delta(text)),
                // The step count comes back with the next progress event.
                StreamEvent::Loading => on_event(Event::Status {
                    kind: "loading",
                    text: &loading,
                    done: None,
                    total: None,
                }),
                _ => {}
            },
        )
    };
    let finish_stop = |done: &mut ChatDone, reason: StopReason, partial: String| {
        done.text = partial.trim().to_string();
        match reason {
            StopReason::User => {
                done.status = "stopped".into();
                done.badges.push(badge("stopped", stopped_text(lang)));
            }
            StopReason::LoadTimeout => {
                done.status = "timeout".into();
                done.badges.push(badge("timeout", load_timeout_text(lang)));
            }
            _ => {
                done.status = "timeout".into();
                done.badges.push(badge("timeout", timeout_text(lang)));
            }
        }
    };

    let final_messages: Vec<ChatMessage> = if total_source_tokens <= direct_room {
        // Short transcript: one call reads everything and streams the summary.
        let progress = progress_text(lang, 1, 1);
        on_event(Event::Status {
            kind: "summary_progress",
            text: &progress,
            done: Some(0),
            total: Some(1),
        });
        vec![
            ChatMessage {
                role: ChatRole::System,
                content: final_from_sources.clone(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: summary_message(&req.title, &parts),
            },
        ]
    } else {
        let groups = batches(&parts, map_room.max(200), &count);
        // Estimate the reduce rounds so progress has a stable total.
        let map_calls = groups.len();
        let est_note_tokens = map_calls as u32 * (MAP_TOKENS / 2);
        let reduce_rounds = if est_note_tokens <= notes_room {
            0
        } else {
            (est_note_tokens as usize).div_ceil(notes_room.max(1) as usize)
        };
        let mut total = map_calls + reduce_rounds + 1;
        let mut step = 0usize;
        let mut notes: Vec<String> = Vec::new();
        for (index, group) in groups.iter().enumerate() {
            let progress = progress_text(lang, step + 1, total);
            on_event(Event::Status {
                kind: "summary_progress",
                text: &progress,
                done: Some(step as u32),
                total: Some(total as u32),
            });
            let messages = vec![
                ChatMessage {
                    role: ChatRole::System,
                    content: map_system.clone(),
                },
                ChatMessage {
                    role: ChatRole::User,
                    content: summary_map_message(&req.title, index + 1, groups.len(), group),
                },
            ];
            match call(messages, MAP_TOKENS, false, on_event) {
                Err(err) => {
                    done.status = "failed".into();
                    done.text = failed_text(lang).into();
                    done.error = Some(err);
                    return done;
                }
                Ok(result) if result.stopped() => {
                    finish_stop(&mut done, result.reason, String::new());
                    return done;
                }
                Ok(result) => notes.push(result.text.trim().to_string()),
            }
            step += 1;
        }
        // Reduce notes until they fit one final call.
        let mut joined_tokens: u32 = notes.iter().map(|n| count(n) + 2).sum();
        while joined_tokens > notes_room && notes.len() > 1 {
            let groups = note_batches(&notes, notes_room.max(200), &count);
            if groups.len() >= notes.len() {
                break;
            }
            total = total.max(step + groups.len() + 1);
            let mut next = Vec::new();
            for group in groups {
                let progress = progress_text(lang, step + 1, total);
                on_event(Event::Status {
                    kind: "summary_progress",
                    text: &progress,
                    done: Some(step as u32),
                    total: Some(total as u32),
                });
                let messages = vec![
                    ChatMessage {
                        role: ChatRole::System,
                        content: final_from_notes.clone(),
                    },
                    ChatMessage {
                        role: ChatRole::User,
                        content: summary_notes_message(&req.title, &group),
                    },
                ];
                match call(messages, MAP_TOKENS, false, on_event) {
                    Err(err) => {
                        done.status = "failed".into();
                        done.text = failed_text(lang).into();
                        done.error = Some(err);
                        return done;
                    }
                    Ok(result) if result.stopped() => {
                        finish_stop(&mut done, result.reason, String::new());
                        return done;
                    }
                    Ok(result) => next.push(result.text.trim().to_string()),
                }
                step += 1;
            }
            notes = next;
            joined_tokens = notes.iter().map(|n| count(n) + 2).sum();
        }
        let progress = progress_text(lang, step + 1, total.max(step + 1));
        on_event(Event::Status {
            kind: "summary_progress",
            text: &progress,
            done: Some(step as u32),
            total: Some(total.max(step + 1) as u32),
        });
        vec![
            ChatMessage {
                role: ChatRole::System,
                content: final_from_notes.clone(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: summary_notes_message(&req.title, &notes),
            },
        ]
    };

    match call(final_messages, final_tokens, true, on_event) {
        Err(err) => {
            done.status = "failed".into();
            done.text = failed_text(lang).into();
            done.error = Some(err);
            return done;
        }
        Ok(result) if result.stopped() => {
            finish_stop(&mut done, result.reason, result.text);
        }
        Ok(result) => {
            done.status = "answered".into();
            done.text = result.text.trim().to_string();
            if result.outcome.as_ref().is_some_and(|o| o.truncated) {
                done.badges.push(badge("truncated", truncated_text(lang)));
            }
            // Small models write far more bullets than the rules allow: keep the first N.
            let limit = crate::prompt::summary_bullets(&req.profile);
            if let Some(kept) = cap_bullets(&done.text, limit) {
                done.text = kept;
                done.badges
                    .push(badge("shortened", &shortened_text(lang, limit)));
            }
        }
    }
    done.label = ai_label(&model_id, lang, true);
    done.text = crate::cite::repoint(&done.text, &parts, lang);
    done.cited = cited_sources(&done.text, parts.len());
    done.badges.extend(
        verify_answer(&done.text, &parts, lang)
            .into_iter()
            .filter(|b| done.status == "answered" || b.kind != "unsupported"),
    );
    done
}

/// A line that starts a bullet point (`- `, `* `, `• `, or `1. `).
fn is_bullet(line: &str) -> bool {
    let line = line.trim_start();
    if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("• ") {
        return true;
    }
    let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
    digits > 0 && line[digits..].starts_with(". ")
}

/// The text with at most `limit` bullet points (everything from the next bullet on is dropped),
/// or `None` when it is already within the limit.
pub(crate) fn cap_bullets(text: &str, limit: usize) -> Option<String> {
    let mut bullets = 0;
    let mut kept = Vec::new();
    for line in text.lines() {
        if is_bullet(line) {
            bullets += 1;
            if bullets > limit {
                let mut out = kept.join("\n").trim_end().to_string();
                out.shrink_to_fit();
                return Some(out);
            }
        }
        kept.push(line);
    }
    None
}

pub(crate) fn shortened_text(lang: Lang, limit: usize) -> String {
    fill(
        texts(lang).summary_shortened,
        &[("limit", &limit.to_string())],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeChatModel;
    use std::time::Duration;

    #[test]
    fn a_summary_with_too_many_bullets_keeps_the_first_ones_and_says_so() {
        let reply = format!(
            "The talk covers prices.\n{}",
            (1..=16)
                .map(|i| format!("- Point {i} about prices [1]."))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let model = Arc::new(FakeChatModel::new("qwen3.5-2b", 8192).with_replies([reply]));
        let req = SummaryRequest::new("s-cap", "t1", "Long talk", Profile::default());
        let (done, _, _) = collect(&req, &parts(2, 3), Arc::clone(&model));
        assert_eq!(done.status, "answered");
        let bullets = done.text.lines().filter(|l| l.starts_with("- ")).count();
        assert_eq!(bullets, 7, "{}", done.text);
        assert!(done.text.starts_with("The talk covers prices."));
        assert!(
            done.text.ends_with("- Point 7 about prices [1]."),
            "{}",
            done.text
        );
        let shortened = done.badges.iter().find(|b| b.kind == "shortened").unwrap();
        assert!(shortened.detail.contains("first 7 points"));
        assert!(cap_bullets("Intro\n- a\n- b", 7).is_none());
        assert_eq!(
            cap_bullets("Intro\n1. a\n2. b\n3. c", 2).unwrap(),
            "Intro\n1. a\n2. b"
        );
        assert!(shortened_text(Lang::El, 4).contains("4 σημεία"));
    }

    fn parts(count: usize, words: usize) -> Vec<AnswerSource> {
        (0..count)
            .map(|i| AnswerSource {
                n: i as u32 + 1,
                transcript_id: "t1".into(),
                title: "Long talk".into(),
                start_ms: Some(i as u64 * 60_000),
                end_ms: Some(i as u64 * 60_000 + 59_000),
                timestamp: format!("[{i:02}:00]"),
                end_timestamp: format!("[{i:02}:59]"),
                language: Some("en".into()),
                text: format!(
                    "Part {i} says the price was {i}5 euros. {}",
                    "More words here. ".repeat(words)
                ),
                ..AnswerSource::default()
            })
            .collect()
    }

    fn collect(
        req: &SummaryRequest,
        parts: &[AnswerSource],
        model: Arc<FakeChatModel>,
    ) -> (ChatDone, String, Vec<(u32, u32)>) {
        let mut streamed = String::new();
        let mut progress = Vec::new();
        let done = summarize(
            req,
            parts,
            Some(model),
            &CancelToken::new(),
            &mut |event| match event {
                Event::Delta(text) => streamed.push_str(text),
                Event::Status {
                    kind: "summary_progress",
                    done: Some(d),
                    total: Some(t),
                    ..
                } => progress.push((d, t)),
                _ => {}
            },
        );
        (done, streamed, progress)
    }

    #[test]
    fn short_transcripts_take_one_streamed_call() {
        let model = Arc::new(FakeChatModel::new("qwen3.5-2b", 8192).with_replies([
            "The talk covers prices. Part 0 says 05 euros [1]. Part 1 says 15 euros [2].",
        ]));
        let req = SummaryRequest::new("s1", "t1", "Long talk", Profile::default());
        let (done, streamed, progress) = collect(&req, &parts(2, 3), Arc::clone(&model));
        assert_eq!(done.kind, "summary");
        assert_eq!(done.status, "answered");
        assert_eq!(model.call_count(), 1);
        assert_eq!(streamed.trim(), done.text);
        assert_eq!(done.label, "AI summary from Qwen3.5-2B on this PC");
        assert_eq!(done.cited, vec![1, 2]);
        assert!(done.badges.is_empty(), "{:?}", done.badges);
        assert_eq!(progress, vec![(0, 1)]);
        let user = &model.calls()[0][1].content;
        assert!(user.contains("[1] «Long talk»") && user.contains("[2] «Long talk»"));
    }

    #[test]
    fn a_summary_cut_at_the_length_limit_is_flagged() {
        // Seen with Qwen3.5-2B on 23 Dec 2026: far more bullets than asked, cut mid-bullet.
        let long = format!(
            "The talk covers prices. {}",
            "- Part 0 says 05 euros [1]. ".repeat(400)
        );
        let model = Arc::new(FakeChatModel::new("qwen3.5-2b", 8192).with_replies([long]));
        let req = SummaryRequest::new("s-cut", "t1", "Long talk", Profile::default());
        let (done, _, _) = collect(&req, &parts(2, 3), Arc::clone(&model));
        assert_eq!(done.status, "answered");
        let kinds: Vec<&str> = done.badges.iter().map(|b| b.kind.as_str()).collect();
        assert_eq!(kinds, vec!["truncated"]);
    }

    #[test]
    fn long_transcripts_map_every_part_then_reduce_with_global_numbers() {
        let model = Arc::new(FakeChatModel::new("m", 4096).with_reply_fn(|messages| {
            let user = &messages.last().unwrap().content;
            if user.contains("Write the notes.") {
                // Cite the first source number of this map batch.
                let start = user.find("\n[").unwrap() + 2;
                let end = start + user[start..].find(']').unwrap();
                format!("- A point about prices [{}].", &user[start..end])
            } else {
                "Overview. - Prices [1]. - Later prices [12].".to_string()
            }
        }));
        let all = parts(30, 40);
        let req = SummaryRequest::new("s2", "t1", "Long talk", Profile::default());
        let (done, streamed, progress) = collect(&req, &all, Arc::clone(&model));
        assert_eq!(done.status, "answered");
        let calls = model.calls();
        assert!(
            calls.len() >= 3,
            "map calls plus a final call, got {}",
            calls.len()
        );
        // Every part was read exactly once by the map calls.
        let mapped: usize = calls
            .iter()
            .filter(|c| c[1].content.contains("Write the notes."))
            .map(|c| c[1].content.matches("«Long talk» · [").count())
            .sum();
        assert_eq!(mapped, 30);
        let last = &calls.last().unwrap()[1].content;
        assert!(last.contains("<notes>"));
        assert!(last.contains("- A point about prices [1]."));
        assert_eq!(
            streamed.trim(),
            done.text,
            "only the final call streams to the UI"
        );
        assert_eq!(done.cited, vec![1, 12]);
        let (_, total) = *progress.last().unwrap();
        assert_eq!(progress.len() as u32, total);
        assert!(progress.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn stop_during_the_map_steps_ends_the_summary() {
        let model = Arc::new(
            FakeChatModel::new("m", 4096)
                .with_reply_fn(|_| "- note [1].".into())
                .with_piece_delay(Duration::from_millis(30)),
        );
        let cancel = CancelToken::new();
        let req = SummaryRequest::new("s3", "t1", "Long talk", Profile::default());
        let mut steps = 0;
        let done = summarize(&req, &parts(30, 40), Some(model), &cancel, &mut |event| {
            if let Event::Status { .. } = event {
                steps += 1;
                if steps == 2 {
                    cancel.cancel();
                }
            }
        });
        assert_eq!(done.status, "stopped");
        assert!(done.badges.iter().any(|b| b.kind == "stopped"));
    }

    #[test]
    fn empty_transcripts_and_missing_models() {
        let req = SummaryRequest::new("s4", "t1", "Empty", Profile::default());
        let model = Arc::new(FakeChatModel::new("m", 4096));
        let done = summarize(&req, &[], Some(model), &CancelToken::new(), &mut |_| {});
        assert_eq!(done.status, "empty");
        let done = summarize(&req, &parts(1, 1), None, &CancelToken::new(), &mut |_| {});
        assert_eq!(done.status, "no_model");
    }

    #[test]
    fn language_follows_the_question_then_the_transcript() {
        let model =
            Arc::new(FakeChatModel::new("m", 8192).with_reply_fn(|_| "Περίληψη [1].".into()));
        let mut req = SummaryRequest::new("s5", "t1", "Long talk", Profile::default());
        req.question = Some("Κάνε μια περίληψη".into());
        let (done, _, _) = collect(&req, &parts(1, 1), Arc::clone(&model));
        assert_eq!(done.language, "el");
        assert!(model.calls()[0][0].content.contains("Write in Greek"));
        req.question = None;
        req.transcript_language = Some("en".into());
        let (done, _, _) = collect(&req, &parts(1, 1), Arc::clone(&model));
        assert_eq!(done.language, "en");
        req.transcript_language = Some("fr".into());
        for (question, want) in [
            ("Résumé ?", "fr"),
            ("Recap", "en"),
            ("Resumen, por favor", "es"),
        ] {
            req.question = Some(question.into());
            let (done, _, _) = collect(&req, &parts(1, 1), Arc::clone(&model));
            assert_eq!(done.language, want, "{question}");
        }
    }
}
