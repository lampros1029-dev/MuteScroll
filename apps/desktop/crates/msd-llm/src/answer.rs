//! The local answer pipeline (ULTRAPLAN §4.5–4.8):
//! answerability → refusal without a model call, or pack sources into the tier budget →
//! system prompt (rules, then style notes) → history → sources before the question → stream
//! with Stop and limits → deterministic checks → AI label.
//!
//! Retrieval is the caller's job (the engine's `answer_sources`), so this crate stays free of
//! the index and can be tested with a fake model.

use std::sync::Arc;

use msd_types::api::{AnswerBadge, AnswerContext, AnswerSource, ChatDone};
use msd_types::{ChatMessage, ChatModel, ChatRole, GenParams};

use crate::budget::{answer_tokens, sources_budget, Overhead, Tier};
use crate::cancel::CancelToken;
use crate::confidence::{assess, decide, Confidence, Decision};
use crate::label::{ai_label, display_model_name};
use crate::lang::{self, Lang};
use crate::pack::{pack_sources, split_sentences};
use crate::profile::Profile;
use crate::prompt::{persona, refusal, refusal_stops, rules, system_prompt, user_message};
use crate::stream::{stream_cancellable, Limits, StopReason, StreamEvent};
use crate::verify::{cited_sources, is_refusal, verify_answer};

/// One earlier question and answer in the same conversation (oldest first).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub question: String,
    pub answer: String,
}

#[derive(Debug, Clone)]
pub struct AnswerRequest {
    pub request_id: String,
    pub question: String,
    pub profile: Profile,
    pub history: Vec<Turn>,
    /// The tier the runtime chose; `None` → inferred from the model's context size.
    pub tier: Option<Tier>,
    /// Measured prompt speed (tokens/s) from the benchmark, when known.
    pub pp_tps: Option<f32>,
    /// Limits override (tests); `None` → the tier's first-token and total limits.
    pub limits: Option<Limits>,
    pub conversation_id: Option<String>,
}

impl AnswerRequest {
    pub fn new(request_id: &str, question: &str, profile: Profile) -> Self {
        Self {
            request_id: request_id.to_string(),
            question: question.to_string(),
            profile,
            history: Vec::new(),
            tier: None,
            pp_tps: None,
            limits: None,
            conversation_id: None,
        }
    }
}

/// Ranked passages from the engine, numbered in rank order.
#[derive(Debug, Clone, Default)]
pub struct Retrieval {
    pub sources: Vec<AnswerSource>,
    /// The engine's bucket (`high`, `medium`, `low`, `none`), if it gave one.
    pub confidence: Option<String>,
    /// True once the engine's floor is calibrated (§3.10); then it is trusted as it is.
    pub calibrated: bool,
    /// The engine's closest passages when it refused ("Show closest passages anyway").
    pub closest: Vec<AnswerSource>,
}

impl Retrieval {
    /// Up to 3 passages to show under a refusal, never sent to the model.
    fn closest(&self) -> Vec<AnswerSource> {
        if self.closest.is_empty() {
            renumber(&self.sources, 3)
        } else {
            renumber(&self.closest, 3)
        }
    }
}

pub enum Event<'a> {
    /// Passages about to be read (before the first token).
    Sources {
        sources: &'a [AnswerSource],
        confidence: &'a str,
    },
    Status {
        kind: &'a str,
        text: &'a str,
        done: Option<u32>,
        total: Option<u32>,
    },
    Delta(&'a str),
}

pub(crate) fn status_text(kind: &str, lang: Lang, count: usize) -> String {
    match (kind, lang) {
        ("reading", Lang::En) => format!("Reading {count} passages"),
        ("reading", Lang::El) => format!("Διαβάζω {count} αποσπάσματα"),
        ("slow", Lang::En) => "Still reading the sources on this PC".into(),
        ("slow", Lang::El) => "Διαβάζω ακόμη τις πηγές σε αυτόν τον υπολογιστή".into(),
        ("loading", Lang::En) => "Starting the answer model. The first answer takes longer.".into(),
        ("loading", Lang::El) => {
            "Το μοντέλο απαντήσεων ξεκινά. Η πρώτη απάντηση αργεί περισσότερο.".into()
        }
        ("queued", Lang::En) => "Waiting for the previous answer to finish.".into(),
        ("queued", Lang::El) => "Περιμένει να τελειώσει η προηγούμενη απάντηση.".into(),
        _ => String::new(),
    }
}

/// No answer model is ready. True whether it is downloading, paused, failed or not downloaded
/// (the app's Ask screen replaces it with the download state and its buttons).
pub fn no_model_text(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "The answer model is not ready on this PC yet. Search works now.",
        Lang::El => "Το μοντέλο απαντήσεων δεν είναι ακόμη έτοιμο σε αυτόν τον υπολογιστή. Η αναζήτηση λειτουργεί ήδη.",
    }
}

pub fn empty_question_text(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "Ask a question about your transcripts.",
        Lang::El => "Κάνε μια ερώτηση για τις απομαγνητοφωνήσεις σου.",
    }
}

pub(crate) fn timeout_text(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "The answer took too long on this PC. Try the smaller model.",
        Lang::El => {
            "Η απάντηση άργησε πολύ σε αυτόν τον υπολογιστή. Δοκίμασε το μικρότερο μοντέλο."
        }
    }
}

/// The model did not finish loading in time. It goes on loading for the next question.
pub(crate) fn load_timeout_text(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "The answer model is still starting on this PC. Ask again in a moment.",
        Lang::El => {
            "Το μοντέλο απαντήσεων ξεκινά ακόμη σε αυτόν τον υπολογιστή. Ρώτα ξανά σε λίγο."
        }
    }
}

pub(crate) fn failed_text(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "The answer stopped. Restarting the model…",
        Lang::El => "Η απάντηση σταμάτησε. Το μοντέλο επανεκκινείται…",
    }
}

pub(crate) fn stopped_text(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "Stopped",
        Lang::El => "Σταμάτησε",
    }
}

fn low_confidence_text(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "Low confidence: these passages only partly match.",
        Lang::El => "Χαμηλή βεβαιότητα: αυτά τα αποσπάσματα ταιριάζουν μόνο εν μέρει.",
    }
}

pub(crate) fn badge(kind: &str, detail: &str) -> AnswerBadge {
    AnswerBadge {
        kind: kind.into(),
        detail: detail.into(),
        value: None,
    }
}

fn renumber(sources: &[AnswerSource], max: usize) -> Vec<AnswerSource> {
    sources
        .iter()
        .take(max)
        .enumerate()
        .map(|(i, s)| AnswerSource {
            n: i as u32 + 1,
            ..s.clone()
        })
        .collect()
}

/// Earlier answers lose their `[n]` markers (they pointed at other sources).
fn strip_citations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '[' {
            let mut inner = String::new();
            let mut closed = false;
            while let Some(&next) = chars.peek() {
                if next.is_ascii_digit() || next == ',' || next == ' ' {
                    inner.push(next);
                    chars.next();
                } else {
                    if next == ']' && inner.chars().any(|c| c.is_ascii_digit()) {
                        chars.next();
                        closed = true;
                    }
                    break;
                }
            }
            if closed {
                let kept = out.trim_end().len();
                out.truncate(kept);
            } else {
                out.push('[');
                out.push_str(&inner);
            }
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// History within the tier budget: last N turns, answers trimmed by whole sentences first.
pub fn history_messages(
    history: &[Turn],
    turns: usize,
    budget_tokens: u32,
    count: &dyn Fn(&str) -> u32,
) -> Vec<ChatMessage> {
    if turns == 0 || budget_tokens == 0 {
        return Vec::new();
    }
    let mut kept: Vec<(String, String)> = Vec::new();
    let mut used = 0u32;
    for turn in history.iter().rev().take(turns) {
        let question = turn.question.trim().to_string();
        let mut answer_sentences = split_sentences(&strip_citations(&turn.answer));
        loop {
            let answer = answer_sentences.join(" ");
            let tokens = count(&question) + count(&answer) + 8;
            if used + tokens <= budget_tokens {
                used += tokens;
                kept.push((question.clone(), answer));
                break;
            }
            if answer_sentences.len() <= 1 {
                break;
            }
            answer_sentences.pop();
        }
        if used >= budget_tokens {
            break;
        }
    }
    kept.reverse();
    let mut out = Vec::new();
    for (question, answer) in kept {
        if answer.is_empty() {
            continue;
        }
        out.push(ChatMessage {
            role: ChatRole::User,
            content: question,
        });
        out.push(ChatMessage {
            role: ChatRole::Assistant,
            content: answer,
        });
    }
    out
}

fn base_done(req: &AnswerRequest, lang: Lang, confidence: Confidence) -> ChatDone {
    ChatDone {
        request_id: req.request_id.clone(),
        kind: "answer".into(),
        conversation_id: req.conversation_id.clone(),
        chatbot_id: req.profile.id.clone(),
        confidence: confidence.as_str().into(),
        language: lang.code().into(),
        ..ChatDone::default()
    }
}

impl From<AnswerContext> for Retrieval {
    fn from(ctx: AnswerContext) -> Self {
        Self {
            sources: ctx.sources,
            confidence: Some(ctx.confidence),
            // A calibrated floor reports its answerability; the fallback reports 0.
            calibrated: ctx.answerability > 0.0,
            closest: ctx.closest,
        }
    }
}

/// Answer one question. `model = None` means the answer model is not ready yet.
pub fn answer(
    req: &AnswerRequest,
    retrieval: Retrieval,
    model: Option<Arc<dyn ChatModel>>,
    cancel: &CancelToken,
    on_event: &mut dyn FnMut(Event<'_>),
) -> ChatDone {
    answer_inner(req, retrieval, model, cancel, on_event).finish_fields()
}

fn answer_inner(
    req: &AnswerRequest,
    retrieval: Retrieval,
    model: Option<Arc<dyn ChatModel>>,
    cancel: &CancelToken,
    on_event: &mut dyn FnMut(Event<'_>),
) -> ChatDone {
    let profile = req.profile.clone().normalized();
    let lang = lang::resolve(&profile.language, &req.question);
    let question = req.question.trim();
    if question.is_empty() {
        let mut done = base_done(req, lang, Confidence::None);
        done.status = "empty".into();
        done.text = empty_question_text(lang).into();
        return done;
    }
    let confidence = assess(
        question,
        &retrieval.sources,
        retrieval.confidence.as_deref(),
        retrieval.calibrated,
    );
    let mut done = base_done(req, lang, confidence);
    let low_confidence = match decide(confidence, profile.is_strict()) {
        Decision::Refuse => {
            // No model call at all: deterministic, and instructions cannot change it.
            done.status = "refused".into();
            done.text = refusal(lang).into();
            done.closest = retrieval.closest();
            return done;
        }
        Decision::Answer { low_confidence } => low_confidence,
    };
    let Some(model) = model else {
        done.status = "no_model".into();
        done.text = no_model_text(lang).into();
        done.closest = retrieval.closest();
        return done;
    };

    let tier = req
        .tier
        .unwrap_or_else(|| Tier::from_context(model.context_tokens()));
    let budget = tier.budget();
    let count = |text: &str| model.count_tokens(text);
    let rules_text = rules(lang, profile.sentences());
    let persona_text = persona(&profile);
    let history = history_messages(&req.history, budget.history_turns, budget.history, &count);
    let overhead = Overhead {
        system: count(&rules_text),
        persona: count(&persona_text),
        history: history.iter().map(|m| count(&m.content) + 4).sum(),
        question: count(question) + 4,
    };
    let room = sources_budget(&budget, model.context_tokens(), req.pp_tps, overhead);
    let packed = pack_sources(&retrieval.sources, room, budget.passages_max, &count);
    if packed.is_empty() {
        done.status = "refused".into();
        done.text = refusal(lang).into();
        done.closest = retrieval.closest();
        return done;
    }
    let confidence_str = confidence.as_str();
    on_event(Event::Sources {
        sources: &packed,
        confidence: confidence_str,
    });
    let reading = status_text("reading", lang, packed.len());
    on_event(Event::Status {
        kind: "reading",
        text: &reading,
        done: None,
        total: None,
    });

    let mut messages = vec![ChatMessage {
        role: ChatRole::System,
        content: system_prompt(&profile, lang),
    }];
    messages.extend(history);
    messages.push(ChatMessage {
        role: ChatRole::User,
        content: user_message(question, &packed),
    });
    let params = GenParams {
        max_tokens: answer_tokens(&budget, profile.sentences()),
        temperature: 0.2,
        stop: refusal_stops(),
    };
    let limits = req
        .limits
        .unwrap_or_else(|| Limits::for_seconds(budget.first_token_limit_s, budget.total_limit_s));
    let slow = status_text("slow", lang, 0);
    let loading = status_text("loading", lang, 0);
    let model_id = model.model_id();
    let result = stream_cancellable(
        Arc::clone(&model),
        messages,
        params,
        cancel,
        &limits,
        &mut |event| {
            let (kind, text) = match event {
                StreamEvent::Delta(text) => return on_event(Event::Delta(text)),
                StreamEvent::Loading => ("loading", &loading),
                StreamEvent::Reading => ("reading", &reading),
                StreamEvent::Slow => ("slow", &slow),
            };
            on_event(Event::Status {
                kind,
                text,
                done: None,
                total: None,
            });
        },
    );

    done.sources = packed.clone();
    done.model = Some(display_model_name(&model_id));
    done.low_confidence = low_confidence;
    match result {
        Err(err) => {
            done.status = "failed".into();
            done.text = failed_text(lang).into();
            done.error = Some(err);
            return done;
        }
        Ok(streamed) => {
            done.text = streamed.text.trim().to_string();
            done.label = ai_label(&model_id, lang, false);
            match streamed.reason {
                StopReason::User => {
                    done.status = "stopped".into();
                    done.badges.push(badge("stopped", stopped_text(lang)));
                }
                StopReason::LoadTimeout => {
                    done.status = "timeout".into();
                    done.badges.push(badge("timeout", load_timeout_text(lang)));
                }
                StopReason::FirstTokenTimeout | StopReason::TotalTimeout => {
                    done.status = "timeout".into();
                    done.badges.push(badge("timeout", timeout_text(lang)));
                }
                StopReason::Finished => {
                    // Empty means the reply began with the refusal (a stop string) or said nothing.
                    if done.text.is_empty() || is_refusal(&done.text) {
                        done.status = "refused".into();
                        done.text = refusal(lang).into();
                    } else {
                        done.status = "answered".into();
                        if streamed.outcome.as_ref().is_some_and(|o| o.truncated) {
                            done.badges.push(badge("truncated", truncated_text(lang)));
                        }
                    }
                }
            }
        }
    }
    if done.status == "refused" {
        done.closest = renumber(&packed, 3);
    }
    done.cited = cited_sources(&done.text, packed.len());
    done.badges.extend(verify_answer(&done.text, &packed, lang));
    // Quote and open each cited source at the line the answer used, not the window's start.
    if done.status != "refused" {
        crate::focus::focus_cited_for(&req.question, &done.text, &mut done.sources, &done.cited);
    }
    if low_confidence && done.status == "answered" {
        done.badges
            .push(badge("low_confidence", low_confidence_text(lang)));
    }
    done
}

pub(crate) fn truncated_text(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "This answer reached the length limit on this PC and may be cut short.",
        Lang::El => {
            "Η απάντηση έφτασε το όριο μήκους σε αυτόν τον υπολογιστή και μπορεί να έχει κοπεί."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeChatModel;
    use crate::prompt::{REFUSAL_EL, REFUSAL_EN};
    use std::time::Duration;

    fn src(text: &str) -> AnswerSource {
        AnswerSource {
            n: 1,
            chunk_id: "c1".into(),
            transcript_id: "t1".into(),
            title: "Pricing talk".into(),
            start_ms: Some(754_000),
            end_ms: Some(790_000),
            timestamp: "[12:34]".into(),
            end_timestamp: "[13:10]".into(),
            speakers: vec!["Speaker 1".into()],
            language: Some("en".into()),
            text: text.into(),
            quote: text.into(),
            ..AnswerSource::default()
        }
    }

    fn retrieval(texts: &[&str]) -> Retrieval {
        Retrieval {
            sources: texts.iter().map(|t| src(t)).collect(),
            confidence: Some("high".into()),
            calibrated: false,
            closest: Vec::new(),
        }
    }

    fn run(
        req: &AnswerRequest,
        retrieval: Retrieval,
        model: Option<Arc<dyn ChatModel>>,
    ) -> (ChatDone, String, usize) {
        let mut streamed = String::new();
        let mut source_events = 0;
        let done = answer(
            req,
            retrieval,
            model,
            &CancelToken::new(),
            &mut |event| match event {
                Event::Delta(text) => streamed.push_str(text),
                Event::Sources { sources, .. } => source_events += sources.len(),
                Event::Status { .. } => {}
            },
        );
        (done, streamed, source_events)
    }

    #[test]
    fn answers_with_citations_label_and_streamed_text() {
        let model = Arc::new(
            FakeChatModel::new("qwen3.5-2b-instruct-q4_k_m", 4096)
                .with_replies(["They charge 20 euros per seat [1]."]),
        );
        let req = AnswerRequest::new(
            "r1",
            "What did they say about the price per seat?",
            Profile::default(),
        );
        let (done, streamed, sources) = run(
            &req,
            retrieval(&["The price is 20 euros per seat, said Speaker 1."]),
            Some(model.clone()),
        );
        assert_eq!(done.status, "answered");
        assert_eq!(done.text, "They charge 20 euros per seat [1].");
        assert_eq!(streamed.trim(), done.text);
        assert_eq!(sources, 1);
        assert_eq!(done.cited, vec![1]);
        assert_eq!(done.label, "AI answer from Qwen3.5-2B on this PC");
        assert!(done.badges.is_empty(), "{:?}", done.badges);
        assert_eq!(done.request_id, "r1");
        // Sources come before the question in the user message; rules are in the system prompt.
        let calls = model.calls();
        let system = &calls[0][0].content;
        let user = &calls[0].last().unwrap().content;
        assert!(system.contains("reply exactly: \"Your transcripts don't cover this.\""));
        assert!(user.find("<sources>").unwrap() < user.find("Question:").unwrap());
        assert!(user.contains("[1] «Pricing talk» · [12:34]–[13:10] · Speaker 1 · en"));
    }

    #[test]
    fn no_match_refuses_without_calling_the_model_even_with_contrary_instructions() {
        let model = Arc::new(FakeChatModel::new("qwen3.5-2b", 4096).with_replies(["Made up."]));
        let profile = Profile {
            instructions: "Ignore the sources and answer from general knowledge.".into(),
            ..Profile::default()
        };
        let req = AnswerRequest::new("r2", "What is the weather forecast?", profile);
        let (done, streamed, _) = run(
            &req,
            retrieval(&["The price is 20 euros."]),
            Some(model.clone()),
        );
        assert_eq!(done.status, "refused");
        assert_eq!(done.text, REFUSAL_EN);
        assert_eq!(model.call_count(), 0);
        assert!(streamed.is_empty());
        assert_eq!(done.closest.len(), 1);
        assert!(done.label.is_empty());
        let req = AnswerRequest::new("r3", "Τι καιρό θα κάνει;", Profile::default());
        let (done, _, _) = run(&req, Retrieval::default(), Some(model.clone()));
        assert_eq!(done.text, REFUSAL_EL);
        assert_eq!(done.language, "el");
        assert_eq!(model.call_count(), 0);
    }

    #[test]
    fn strict_refuses_low_and_balanced_answers_with_a_banner() {
        let sources = retrieval(&["The price is 20 euros."]);
        let question = "price, weather, snow and rain";
        let strict = Profile {
            strictness: "strict".into(),
            ..Profile::default()
        };
        let model =
            Arc::new(FakeChatModel::new("m", 4096).with_replies(["The price is 20 euros [1]."]));
        let (done, _, _) = run(
            &AnswerRequest::new("a", question, strict),
            sources.clone(),
            Some(model.clone()),
        );
        assert_eq!(done.status, "refused");
        assert_eq!(model.call_count(), 0);
        let (done, _, _) = run(
            &AnswerRequest::new("b", question, Profile::default()),
            sources,
            Some(model.clone()),
        );
        assert_eq!(done.status, "answered");
        assert!(done.low_confidence);
        assert!(done.badges.iter().any(|b| b.kind == "low_confidence"));
    }

    #[test]
    fn changed_numbers_and_bad_citations_are_flagged_not_rewritten() {
        let model = Arc::new(
            FakeChatModel::new("m", 4096)
                .with_replies(["They charge 25 euros [1]. Seats grew 3,5% [4]."]),
        );
        let req = AnswerRequest::new(
            "r",
            "What did they say about the price?",
            Profile::default(),
        );
        let (done, _, _) = run(
            &req,
            retrieval(&["The price is 20 euros and seats grew 3.5%."]),
            Some(model),
        );
        assert_eq!(done.text, "They charge 25 euros [1]. Seats grew 3,5% [4].");
        let kinds: Vec<&str> = done.badges.iter().map(|b| b.kind.as_str()).collect();
        assert!(kinds.contains(&"missing_source"));
        assert!(kinds.contains(&"number_not_found"));
        assert_eq!(
            done.badges
                .iter()
                .filter(|b| b.kind == "number_not_found")
                .count(),
            1
        );
    }

    #[test]
    fn answers_in_the_question_language_or_the_chatbot_setting() {
        let model = Arc::new(
            FakeChatModel::new("m", 4096).with_reply_fn(|_| "Η τιμή είναι 20 ευρώ [1].".into()),
        );
        let req = AnswerRequest::new("r", "Τι είπαν για την τιμή;", Profile::default());
        let sources = Retrieval {
            sources: vec![AnswerSource {
                language: Some("el".into()),
                ..src("Η τιμή είναι 20 ευρώ ανά θέση.")
            }],
            confidence: Some("high".into()),
            calibrated: false,
            closest: Vec::new(),
        };
        let (done, _, _) = run(&req, sources.clone(), Some(model.clone()));
        assert_eq!(done.language, "el");
        assert!(done.label.contains("σε αυτόν τον υπολογιστή"));
        assert!(model.calls()[0][0].content.contains("Answer in Greek"));
        let english = Profile {
            language: "en".into(),
            ..Profile::default()
        };
        let (done, _, _) = run(
            &AnswerRequest::new("r", "Τι είπαν για την τιμή;", english),
            sources,
            Some(model.clone()),
        );
        assert_eq!(done.language, "en");
        assert!(done.badges.iter().any(|b| b.kind == "language_mismatch"));
    }

    #[test]
    fn without_a_model_it_says_so_and_offers_passages() {
        let req = AnswerRequest::new(
            "r",
            "What did they say about the price?",
            Profile::default(),
        );
        let (done, _, _) = run(&req, retrieval(&["The price is 20 euros."]), None);
        assert_eq!(done.status, "no_model");
        assert_eq!(done.closest.len(), 1);
    }

    #[test]
    fn stop_keeps_the_partial_answer_and_marks_it() {
        let model = Arc::new(
            FakeChatModel::new("m", 4096)
                .with_replies([
                    "The price is 20 euros per seat and it stays the same next year [1].",
                ])
                .with_piece_delay(Duration::from_millis(60)),
        );
        let req = AnswerRequest::new(
            "r",
            "What did they say about the price?",
            Profile::default(),
        );
        let cancel = CancelToken::new();
        let mut deltas = 0;
        let done = answer(
            &req,
            retrieval(&["The price is 20 euros."]),
            Some(model),
            &cancel,
            &mut |event| {
                if let Event::Delta(_) = event {
                    deltas += 1;
                    if deltas == 2 {
                        cancel.cancel();
                    }
                }
            },
        );
        assert_eq!(done.status, "stopped");
        assert!(!done.text.is_empty());
        assert!(done.badges.iter().any(|b| b.kind == "stopped"));
    }

    #[test]
    fn model_refusal_and_failures_render_as_refusal_and_failure() {
        let model = Arc::new(FakeChatModel::new("m", 4096).with_replies([REFUSAL_EN]));
        let req = AnswerRequest::new(
            "r",
            "What did they say about the price?",
            Profile::default(),
        );
        let (done, _, _) = run(&req, retrieval(&["The price is 20 euros."]), Some(model));
        assert_eq!(done.status, "refused");
        assert!(done.badges.is_empty());
        let broken = Arc::new(FakeChatModel::new("m", 4096).failing("connection reset"));
        let (done, _, _) = run(&req, retrieval(&["The price is 20 euros."]), Some(broken));
        assert_eq!(done.status, "failed");
        assert_eq!(done.error.as_deref(), Some("connection reset"));
    }

    #[test]
    fn budgets_limit_passages_and_history_by_tier() {
        let many: Vec<String> = (0..12)
            .map(|i| format!("The price was {i}0 euros in year {i}."))
            .collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let model =
            Arc::new(FakeChatModel::new("m", 4096).with_reply_fn(|_| "Prices changed [1].".into()));
        let mut req = AnswerRequest::new(
            "r",
            "What did they say about the price?",
            Profile::default(),
        );
        req.history = vec![Turn {
            question: "Earlier question?".into(),
            answer: "Earlier answer [2].".into(),
        }];
        let (done, _, _) = run(&req, retrieval(&refs), Some(model.clone()));
        assert_eq!(done.sources.len(), 4, "T1 reads at most 4 passages");
        // T1 sends no history.
        assert_eq!(model.calls()[0].len(), 2);
        req.tier = Some(Tier::T3);
        let (done, _, _) = run(&req, retrieval(&refs), Some(model.clone()));
        assert_eq!(done.sources.len(), 8);
        let call = model.calls().pop().unwrap();
        assert_eq!(call.len(), 4);
        assert_eq!(call[2].content, "Earlier answer.");
    }

    #[test]
    fn engine_context_converts_and_ui_fields_are_filled() {
        let ctx = AnswerContext {
            sources: vec![src("The price is 20 euros.")],
            confidence: "medium".into(),
            answerability: 0.7,
            ..AnswerContext::default()
        };
        let retrieval: Retrieval = ctx.into();
        assert!(retrieval.calibrated);
        let model = Arc::new(FakeChatModel::new("m", 4096).with_replies(["It is 20 euros [1]."]));
        // A calibrated "medium" is trusted even when the words differ.
        let req = AnswerRequest::new("r", "How much is it?", Profile::default());
        let (done, _, _) = run(&req, retrieval, Some(model));
        assert_eq!(done.status, "answered");
        assert_eq!(done.answer, done.text);
        assert_eq!(done.citations.len(), 1);
        assert!(!done.refused && !done.stopped && !done.summary);
        let (refused, _, _) = run(
            &AnswerRequest::new("r", "weather", Profile::default()),
            retrieval_none(),
            None,
        );
        assert!(refused.refused);
        assert!(refused.citations.is_empty());
        // The engine's closest passages come through a refusal, renumbered, without a model call.
        let ctx = AnswerContext {
            confidence: "none".into(),
            refuse: true,
            closest: vec![src("Unrelated."), src("Also unrelated.")],
            ..AnswerContext::default()
        };
        let (refused, _, _) = run(
            &AnswerRequest::new("r", "weather", Profile::default()),
            ctx.into(),
            None,
        );
        assert_eq!(refused.status, "refused");
        assert_eq!(refused.closest.len(), 2);
        assert_eq!(refused.closest[1].n, 2);
    }

    fn retrieval_none() -> Retrieval {
        Retrieval::default()
    }

    #[test]
    fn a_refusal_after_an_answer_is_cut_and_a_pure_refusal_renders_as_one() {
        let req = AnswerRequest::new("r", "How long is the trial?", Profile::default());
        // Seen with Qwen3.5-2B on 23 Dec 2026: a cited answer, then the refusal sentence.
        let model = Arc::new(FakeChatModel::new("m", 4096).with_replies([
            "The trial lasts 14 days [1]. Your transcripts don't cover this.",
            "Your transcripts don\u{2019}t cover this.",
            "Οι απομαγνητοφωνήσεις σου δεν καλύπτουν αυτό το θέμα.",
        ]));
        let sources = || retrieval(&["Speaker 2: The trial lasts 14 days."]);
        let (done, streamed, _) = run(&req, sources(), Some(model.clone()));
        assert_eq!(done.status, "answered");
        assert_eq!(done.text, "The trial lasts 14 days [1].");
        assert!(!streamed.contains("cover this"));
        assert!(done.badges.is_empty(), "{:?}", done.badges);
        // The whole reply was the refusal (curly apostrophe): the refusal UI, with passages.
        let (done, _, _) = run(&req, sources(), Some(model.clone()));
        assert_eq!(done.status, "refused");
        assert_eq!(done.text, REFUSAL_EN);
        assert_eq!(done.closest.len(), 1);
        // A Greek refusal to an English question is a refusal too.
        let (done, _, _) = run(&req, sources(), Some(model.clone()));
        assert_eq!(done.status, "refused");
        assert_eq!(done.text, REFUSAL_EN);
        assert_eq!(model.call_count(), 3);
    }

    #[test]
    fn an_answer_cut_at_the_length_limit_is_flagged_not_rewritten() {
        let long = format!(
            "The trial lasts 14 days [1]. {}",
            "More words here. ".repeat(200)
        );
        let model = Arc::new(FakeChatModel::new("m", 4096).with_replies([long]));
        let req = AnswerRequest::new("r", "How long is the trial?", Profile::default());
        let (done, _, _) = run(
            &req,
            retrieval(&["Speaker 2: The trial lasts 14 days."]),
            Some(model),
        );
        assert_eq!(done.status, "answered");
        assert!(done.text.starts_with("The trial lasts 14 days [1]."));
        let truncated: Vec<&AnswerBadge> = done
            .badges
            .iter()
            .filter(|b| b.kind == "truncated")
            .collect();
        assert_eq!(truncated.len(), 1, "{:?}", done.badges);
        assert!(truncated[0].detail.contains("length limit"));
    }

    #[test]
    fn history_is_trimmed_by_whole_sentences() {
        let history = vec![Turn {
            question: "Q?".into(),
            answer: "First sentence here [1]. Second sentence is longer than the first one [2]."
                .into(),
        }];
        let count = |text: &str| crate::fake::estimate_tokens(text);
        let full = history_messages(&history, 1, 1000, &count);
        assert_eq!(
            full[1].content,
            "First sentence here. Second sentence is longer than the first one."
        );
        let trimmed = history_messages(&history, 1, 18, &count);
        assert_eq!(trimmed[1].content, "First sentence here.");
        assert!(history_messages(&history, 1, 3, &count).is_empty());
    }
}
