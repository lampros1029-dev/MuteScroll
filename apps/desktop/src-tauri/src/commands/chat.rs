//! Local ask and whole-transcript summaries on this PC (lane L3).
//!
//! `chat_ask` runs on a blocking worker: retrieval through the engine, then `msd-llm` with the
//! answer model from `models().chat()`. Progress goes to the window as Tauri events:
//! `chat://sources` (passages about to be read), `chat://status` (queued, reading, slow),
//! `chat://progress` (summary steps, `done` of `total`), `chat://delta` (streamed text) and
//! `chat://done` (the finished answer, its sources, checks and the AI label). The command also
//! returns the same `ChatDone`. `chat_stop` cancels within about 2 s, also while the model still
//! reads the prompt (the runtime drops the request then). Chats stay on this PC in
//! catalog.sqlite.
//!
//! While an answer or summary runs, the app counts as busy (`headless::begin`), and background
//! embedding pauses; it resumes when the last answer ends, except in safe mode, where it stays
//! off.

use msd_types::texts::texts;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use msd_engine::Engine;
use msd_index::{CatalogStore, MessageRecord};
use msd_llm::answer::{Event, Turn};
use msd_llm::copytext::{export_markdown, iso_utc, ExportTurn};
use msd_llm::lang::Lang;
use msd_llm::{
    is_summary_intent, match_title, AnswerRequest, CancelToken, GenerationGate, Limits, Profile,
    SummaryRequest, Tier,
};
use msd_types::api::{AnswerSource, ChatDelta, ChatDone, ChatSources, ChatStatus, Transcript};
use msd_types::ChatModel;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::commands::chatbot::profile_for;
use crate::setup::{catalog, engine, ui_lang};

pub const EVENT_SOURCES: &str = "chat://sources";
pub const EVENT_STATUS: &str = "chat://status";
pub const EVENT_PROGRESS: &str = "chat://progress";
pub const EVENT_DELTA: &str = "chat://delta";
pub const EVENT_DONE: &str = "chat://done";

/// Where answer events go: the window (Tauri events), or nowhere (MCP, tests).
pub trait ChatSink: Send + Sync {
    fn emit(&self, event: &str, payload: serde_json::Value);
}

pub struct AppSink(pub AppHandle);

impl ChatSink for AppSink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        let _ = self.0.emit(event, payload);
    }
}

pub struct NoSink;

impl ChatSink for NoSink {
    fn emit(&self, _: &str, _: serde_json::Value) {}
}

/// What one question needs.
#[derive(Debug, Clone, Default)]
pub struct AskArgs {
    pub question: String,
    pub chatbot: Option<String>,
    /// One library id; otherwise the chatbot's libraries (empty = every library).
    pub library: Option<String>,
    /// "Ask about this transcript", and the transcript a summary is about.
    pub transcript_id: Option<String>,
    pub request_id: String,
    /// Summary button: summarize `transcript_id` (or the transcript the question names).
    pub summary: bool,
    pub conversation_id: Option<String>,
    /// Only libraries shared with assistants (the MCP `ask` tool sets this).
    pub shared_only: bool,
    /// Save the turn in the chat history (the app does; assistants do not).
    pub persist: bool,
    /// Tier, device and speed to budget for; `None` reads the runtime now (tests pass their own).
    pub runtime: Option<RuntimeHints>,
}

/// Waits for the answer model of a start that is a few seconds old; the callback runs once when
/// there is something to wait for. See [`model_of_this_start`].
pub type ComingModel<'a> =
    dyn Fn(&CancelToken, &mut dyn FnMut()) -> Option<Arc<dyn ChatModel>> + 'a;

/// Process state one question uses. Tests pass their own engine and catalog.
pub struct AskEnv<'a> {
    pub engine: &'a Mutex<Engine>,
    pub catalog: Option<&'a Mutex<CatalogStore>>,
    pub model: Option<Arc<dyn ChatModel>>,
    /// Asked when there is no `model`.
    pub coming: Option<&'a ComingModel<'a>>,
    pub gate: &'a GenerationGate,
    pub limits: Option<Limits>,
}

/// What the runtime (lane L2) decided for this PC: the tier, where chat runs, and the measured
/// prompt speed from `state\bench.json`. Budgets (§4.5) and time limits (§4.6) follow them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuntimeHints {
    /// `t0`–`t3`, once the runtime has probed the PC.
    pub tier: Option<String>,
    /// `gpu`, `cpu` or `none`.
    pub chat_device: String,
    /// Prompt tokens per second of the device chat uses.
    pub pp_tps: Option<f32>,
}

impl RuntimeHints {
    pub fn current() -> Self {
        let bench = msd_hw::bench::load(&msd_types::paths::data_root());
        Self {
            tier: msd_runtime::tier_choice().map(|choice| choice.tier.key().to_string()),
            chat_device: msd_runtime::status().chat_device,
            pp_tps: bench.as_ref().and_then(bench_prompt_speed),
        }
    }

    /// The tier for a model with this context size.
    pub fn tier_for(&self, context_tokens: u32) -> Tier {
        Tier::for_runtime(self.tier.as_deref(), &self.chat_device, context_tokens)
    }
}

/// Prompt speed of the device the benchmark chose (`chosen`), when it was measured.
pub fn bench_prompt_speed(file: &msd_hw::bench::BenchFile) -> Option<f32> {
    file.results
        .iter()
        .find(|r| r.device == file.chosen)
        .map(|r| r.pp_tps)
        .filter(|tps| tps.is_finite() && *tps > 0.0)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn seq() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

pub fn new_request_id() -> String {
    format!("ask-{}-{}", now_ms(), seq())
}

fn to_value<T: Serialize>(value: &T) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or(serde_json::Value::Null)
}

fn busy_done(request_id: &str, lang: Lang, error: &str) -> ChatDone {
    ChatDone {
        request_id: request_id.to_string(),
        kind: "answer".into(),
        status: "failed".into(),
        text: texts(lang).ask_busy.into(),
        language: lang.code().into(),
        error: Some(error.to_string()),
        ..ChatDone::default()
    }
    .finish_fields()
}

/// Saved verifier details for an assistant message.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Verifier {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub cited: Vec<u32>,
    #[serde(default)]
    pub badges: Vec<msd_types::api::AnswerBadge>,
    #[serde(default)]
    pub low_confidence: bool,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub request_id: String,
}

fn verifier_of(message: &MessageRecord) -> Verifier {
    serde_json::from_str(&message.verifier).unwrap_or_default()
}

fn sources_of(message: &MessageRecord) -> Vec<AnswerSource> {
    serde_json::from_str(&message.citations).unwrap_or_default()
}

fn cited_of(message: &MessageRecord) -> Vec<AnswerSource> {
    let sources = sources_of(message);
    let verifier = verifier_of(message);
    if verifier.cited.is_empty() {
        return sources;
    }
    verifier
        .cited
        .iter()
        .filter_map(|n| sources.iter().find(|s| s.n == *n).cloned())
        .collect()
}

/// Earlier answered turns of a conversation, oldest first.
pub fn history_of(store: &CatalogStore, conversation_id: &str) -> Vec<Turn> {
    let messages = store.messages_for(conversation_id).unwrap_or_default();
    let mut turns = Vec::new();
    let mut question: Option<String> = None;
    for message in messages {
        match message.role.as_str() {
            "user" => question = Some(message.text.clone()),
            "assistant" => {
                if let Some(q) = question.take() {
                    if verifier_of(&message).status == "answered" {
                        turns.push(Turn {
                            question: q,
                            answer: message.text.clone(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    turns
}

/// Save one question and its answer. Returns the conversation id.
pub fn persist_turn(
    store: &CatalogStore,
    conversation_id: Option<&str>,
    chatbot_id: &str,
    question: &str,
    done: &ChatDone,
    tier: &str,
) -> Result<String, String> {
    let existing = conversation_id.filter(|id| !id.is_empty()).and_then(|id| {
        store
            .list_conversations()
            .ok()?
            .into_iter()
            .find(|c| c.id == id)
    });
    let conversation = match existing {
        Some(conversation) => conversation,
        None => store.start_conversation(chatbot_id, question)?,
    };
    let at = now_ms();
    let n = seq();
    store.add_message(&MessageRecord {
        id: format!("m{at}-{n}-u"),
        conversation_id: conversation.id.clone(),
        role: "user".into(),
        text: question.to_string(),
        citations: "[]".into(),
        model: String::new(),
        tier: String::new(),
        confidence: String::new(),
        verifier: "{}".into(),
        created_at: at,
    })?;
    let verifier = Verifier {
        status: done.status.clone(),
        kind: done.kind.clone(),
        label: done.label.clone(),
        cited: done.cited.clone(),
        badges: done.badges.clone(),
        low_confidence: done.low_confidence,
        language: done.language.clone(),
        request_id: done.request_id.clone(),
    };
    store.add_message(&MessageRecord {
        id: format!("m{at}-{n}-a"),
        conversation_id: conversation.id.clone(),
        role: "assistant".into(),
        text: done.text.clone(),
        citations: serde_json::to_string(&done.sources).map_err(|err| err.to_string())?,
        model: done.model.clone().unwrap_or_default(),
        tier: tier.to_string(),
        confidence: done.confidence.clone(),
        verifier: serde_json::to_string(&verifier).map_err(|err| err.to_string())?,
        created_at: at + 1,
    })?;
    Ok(conversation.id)
}

fn pick_text(lang: Lang, empty: bool) -> &'static str {
    let own = texts(lang);
    if empty {
        own.summary_no_transcripts
    } else {
        own.summary_pick
    }
}

enum Plan {
    Answer {
        ctx: msd_types::api::AnswerContext,
    },
    Summary {
        transcript: Transcript,
        parts: Vec<AnswerSource>,
    },
    Done(ChatDone),
}

/// Background embedding is paused while answers stream on an engine (ULTRAPLAN §3, embed
/// queue). The pause is counted per engine, so overlapping answers (one running, one queued)
/// resume it only when the last one ends. In safe mode it is never resumed (plan 7.7: no
/// background embedding there).
pub struct EmbedPause<'a> {
    key: usize,
    safe_mode: bool,
    set_paused: Box<dyn Fn(bool) + 'a>,
}

fn pause_counts() -> &'static Mutex<HashMap<usize, usize>> {
    static COUNTS: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    COUNTS.get_or_init(|| Mutex::new(HashMap::new()))
}

impl<'a> EmbedPause<'a> {
    /// Pause through `set_paused(true)` unless another answer on `key` already did.
    pub fn begin(key: usize, safe_mode: bool, set_paused: impl Fn(bool) + 'a) -> Self {
        let mut counts = pause_counts()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let active = counts.entry(key).or_insert(0);
        *active += 1;
        if *active == 1 {
            set_paused(true);
        }
        Self {
            key,
            safe_mode,
            set_paused: Box::new(set_paused),
        }
    }

    /// The pause for `engine`, with this process's safe-mode switch. It uses the engine's
    /// reason-aware pause (`PauseReason::Answer`), so it never lifts a pause for another reason
    /// (safe mode, battery, the user).
    pub fn for_engine(engine: &'a Mutex<Engine>) -> Self {
        let key = engine as *const Mutex<Engine> as usize;
        Self::begin(key, crate::setup::mode().safe_mode, move |paused| {
            if let Ok(guard) = engine.lock() {
                if paused {
                    guard.pause_embedding(msd_engine::PauseReason::Answer);
                } else {
                    guard.resume_embedding(msd_engine::PauseReason::Answer);
                }
            }
        })
    }
}

impl Drop for EmbedPause<'_> {
    fn drop(&mut self) {
        let mut counts = pause_counts()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let last = match counts.get_mut(&self.key) {
            Some(active) => {
                *active = active.saturating_sub(1);
                *active == 0
            }
            None => true,
        };
        if last {
            counts.remove(&self.key);
            if !self.safe_mode {
                (self.set_paused)(false);
            }
        }
    }
}

/// Run one question (or summary) to the end. Blocking; call it off the main thread.
pub fn run_ask(env: &AskEnv<'_>, args: AskArgs, sink: &dyn ChatSink) -> ChatDone {
    let request_id = if args.request_id.trim().is_empty() {
        new_request_id()
    } else {
        args.request_id.clone()
    };
    let question = args.question.trim().to_string();
    let profile: Profile = match env.catalog {
        Some(store) => store
            .lock()
            .ok()
            .and_then(|guard| {
                crate::commands::chatbot::find_profile(&guard, args.chatbot.as_deref()).ok()
            })
            .unwrap_or_default(),
        None => profile_for(args.chatbot.as_deref()),
    };
    let app_language = ui_lang();
    let lang = msd_llm::lang::resolve(&profile.language, &question, app_language);
    // A Stop works from here on, also while the model starts or the passages are looked up.
    let cancel = CancelToken::new();
    let _known = env.gate.announce(&request_id, &cancel);
    // Assistants summarize with their own tools; their `ask` stays on shared passages.
    let summary = !args.shared_only
        && (args.summary || (!question.is_empty() && is_summary_intent(&question)));
    // The app stays open (tray) while this answer waits, is queued or streams.
    let _busy = crate::headless::begin(if summary { "summary" } else { "answer" });
    let model = env.model.clone().or_else(|| {
        let coming = env.coming?;
        coming(&cancel, &mut || {
            sink.emit(
                EVENT_STATUS,
                to_value(&ChatStatus {
                    request_id: request_id.clone(),
                    kind: "loading".into(),
                    text: texts(lang).loading_model.into(),
                    done: None,
                    total: None,
                }),
            )
        })
    });
    let runtime = match &model {
        Some(_) => args.runtime.clone().unwrap_or_else(RuntimeHints::current),
        None => RuntimeHints::default(),
    };
    let tier = model
        .as_ref()
        .map(|model| runtime.tier_for(model.context_tokens()))
        .unwrap_or(Tier::T2);
    let history: Vec<Turn> = match (env.catalog, args.conversation_id.as_deref()) {
        (Some(store), Some(id)) => store
            .lock()
            .map(|guard| history_of(&guard, id))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let libraries = match args.library.as_deref().filter(|l| !l.trim().is_empty()) {
        Some(library) => Some(vec![library.to_string()]),
        None if !profile.library_ids.is_empty() => Some(profile.library_ids.clone()),
        None => None,
    };

    let stopped = || {
        let done = ChatDone {
            request_id: request_id.clone(),
            kind: if summary { "summary" } else { "answer" }.into(),
            status: "stopped".into(),
            language: lang.code().into(),
            chatbot_id: profile.id.clone(),
            ..ChatDone::default()
        }
        .finish_fields();
        sink.emit(EVENT_DONE, to_value(&done));
        done
    };

    if cancel.is_cancelled() {
        return stopped();
    }

    let previous = history.last().map(|turn| turn.question.clone());
    // From here on the answer comes before the reading of new transcripts.
    let _embed_pause = EmbedPause::for_engine(env.engine);
    // The models read the question without the lock, so the rest of the app goes on meanwhile.
    if !summary {
        let question_job = env
            .engine
            .lock()
            .ok()
            .and_then(|guard| guard.answer_question_job(&question, previous.as_deref()));
        if let Some(job) = question_job {
            if !job.run_until(&|| cancel.is_cancelled()) {
                return stopped();
            }
        }
        let job = env.engine.lock().ok().and_then(|guard| {
            guard.answer_rerank_job(
                &question,
                previous.as_deref(),
                libraries.clone(),
                args.transcript_id.as_deref(),
                tier.code(),
                args.shared_only,
            )
        });
        if let Some(job) = job {
            job.run();
            if cancel.is_cancelled() {
                return stopped();
            }
        }
    }

    // Retrieval (engine lock held only here).
    let plan = {
        let guard = match env.engine.lock() {
            Ok(guard) => guard,
            Err(_) => return busy_done(&request_id, lang, "engine lock poisoned"),
        };
        if summary {
            let candidates = guard
                .summary_candidates(args.library.as_deref())
                .or_else(|_| guard.summary_candidates(None))
                .unwrap_or_default();
            let pairs: Vec<(String, String)> = candidates
                .iter()
                .map(|t| (t.id.clone(), t.title.clone()))
                .collect();
            let target = args
                .transcript_id
                .clone()
                .filter(|id| !id.trim().is_empty())
                .or_else(|| match_title(&question, &pairs).map(str::to_string))
                .or_else(|| match candidates.as_slice() {
                    [only] => Some(only.id.clone()),
                    _ => None,
                });
            match target {
                Some(id) => match guard.summary_parts(&id) {
                    Ok((transcript, parts)) => Plan::Summary { transcript, parts },
                    Err(err) => Plan::Done(
                        ChatDone {
                            request_id: request_id.clone(),
                            kind: "summary".into(),
                            status: "empty".into(),
                            text: err,
                            language: lang.code().into(),
                            ..ChatDone::default()
                        }
                        .finish_fields(),
                    ),
                },
                None => Plan::Done(
                    ChatDone {
                        request_id: request_id.clone(),
                        kind: "summary".into(),
                        status: if candidates.is_empty() {
                            "empty".into()
                        } else {
                            "pick_transcript".into()
                        },
                        text: pick_text(lang, candidates.is_empty()).into(),
                        candidates: candidates.into_iter().take(20).collect(),
                        language: lang.code().into(),
                        chatbot_id: profile.id.clone(),
                        ..ChatDone::default()
                    }
                    .finish_fields(),
                ),
            }
        } else {
            let ctx = guard.answer_context(
                &question,
                previous.as_deref(),
                libraries.clone(),
                args.transcript_id.as_deref(),
                tier.code(),
                args.shared_only,
            );
            match ctx {
                Ok(ctx) => Plan::Answer { ctx },
                Err(err) => Plan::Done(busy_done(&request_id, lang, &err)),
            }
        }
    };

    let mut done = match plan {
        Plan::Done(done) => done,
        plan => {
            let queued_text = texts(lang).queued;
            let mut on_queued = || {
                sink.emit(
                    EVENT_STATUS,
                    to_value(&ChatStatus {
                        request_id: request_id.clone(),
                        kind: "queued".into(),
                        text: queued_text.into(),
                        done: None,
                        total: None,
                    }),
                )
            };
            let Some(_slot) = env.gate.enter(&request_id, &cancel, &mut on_queued) else {
                return stopped();
            };
            let mut on_event = |event: Event<'_>| match event {
                Event::Sources {
                    sources,
                    confidence,
                } => sink.emit(
                    EVENT_SOURCES,
                    to_value(&ChatSources {
                        request_id: request_id.clone(),
                        sources: sources.to_vec(),
                        confidence: confidence.to_string(),
                    }),
                ),
                Event::Status {
                    kind,
                    text,
                    done,
                    total,
                } => sink.emit(
                    if kind == "summary_progress" {
                        EVENT_PROGRESS
                    } else {
                        EVENT_STATUS
                    },
                    to_value(&ChatStatus {
                        request_id: request_id.clone(),
                        kind: kind.to_string(),
                        text: text.to_string(),
                        done,
                        total,
                    }),
                ),
                Event::Delta(text) => sink.emit(
                    EVENT_DELTA,
                    to_value(&ChatDelta {
                        request_id: request_id.clone(),
                        text: text.to_string(),
                    }),
                ),
            };
            match plan {
                Plan::Answer { ctx } => {
                    let mut req = AnswerRequest::new(&request_id, &question, profile.clone());
                    req.history = history.clone();
                    req.tier = Some(tier);
                    req.pp_tps = runtime.pp_tps;
                    req.limits = env.limits;
                    req.conversation_id = args.conversation_id.clone();
                    req.app_language = app_language;
                    req.search_model = msd_types::models()
                        .embedder()
                        .map(msd_llm::answer::SearchModel);
                    msd_llm::answer(&req, ctx.into(), model.clone(), &cancel, &mut on_event)
                }
                Plan::Summary { transcript, parts } => {
                    let mut req = SummaryRequest::new(
                        &request_id,
                        &transcript.id,
                        &transcript.title,
                        profile.clone(),
                    );
                    req.question = (!question.is_empty()).then(|| question.clone());
                    req.transcript_language = transcript.language.clone();
                    req.tier = Some(tier);
                    req.limits = env.limits;
                    req.conversation_id = args.conversation_id.clone();
                    msd_llm::summarize(&req, &parts, model.clone(), &cancel, &mut on_event)
                }
                Plan::Done(done) => done,
            }
        }
    };
    done.chatbot_id = profile.id.clone();
    // A follow-up keeps its chat even when this turn is not saved (for example a refusal of
    // an empty question): the UI sends this id back with the next question.
    if done.conversation_id.is_none() {
        done.conversation_id = args.conversation_id.clone().filter(|id| !id.is_empty());
    }
    if args.persist && done.status != "empty" && !question.is_empty() {
        if let Some(store) = env.catalog {
            if let Ok(guard) = store.lock() {
                if let Ok(id) = persist_turn(
                    &guard,
                    args.conversation_id.as_deref(),
                    &profile.id,
                    &question,
                    &done,
                    tier.code(),
                ) {
                    done.conversation_id = Some(id);
                }
            }
        }
    }
    sink.emit(EVENT_DONE, to_value(&done));
    done
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "snake_case")]
pub async fn chat_ask(
    app: AppHandle,
    question: Option<String>,
    chatbot: Option<String>,
    library: Option<String>,
    transcript_id: Option<String>,
    request_id: Option<String>,
    summary: Option<bool>,
    conversation_id: Option<String>,
) -> Result<ChatDone, String> {
    let args = AskArgs {
        question: question.unwrap_or_default(),
        chatbot,
        library,
        transcript_id,
        request_id: request_id.unwrap_or_default(),
        summary: summary.unwrap_or(false),
        conversation_id,
        shared_only: false,
        persist: true,
        runtime: None,
    };
    tauri::async_runtime::spawn_blocking(move || {
        let env = AskEnv {
            engine: engine(),
            catalog: catalog(),
            model: msd_types::models().chat(),
            coming: Some(&model_of_this_start),
            gate: GenerationGate::global(),
            limits: None,
        };
        run_ask(&env, args, &AppSink(app))
    })
    .await
    .map_err(|err| err.to_string())
}

/// Stop the running answer, or one request (running or queued) by id.
#[tauri::command(rename_all = "snake_case")]
pub fn chat_stop(request_id: Option<String>) -> Result<bool, String> {
    Ok(GenerationGate::global().stop(request_id.as_deref()))
}

/// Whether the answer model is ready, and what runs now.
#[derive(Debug, Clone, Serialize)]
pub struct ChatModelStatus {
    pub ready: bool,
    /// The app has just started: a question waits, and whether a model is installed is not known.
    pub starting: bool,
    pub model: Option<String>,
    pub label: Option<String>,
    pub context_tokens: Option<u32>,
    pub tier: Option<String>,
    pub running: Option<String>,
    pub queued: usize,
}

/// How long a question waits for the installed answer model once the runtime has started …
const MODEL_WAIT: Duration = Duration::from_secs(90);
/// … and in all, also while a damaged library is rebuilt before that. The question could not look
/// up its passages earlier anyway.
const START_WAIT: Duration = Duration::from_secs(600);
/// An assistant gives up after `msd_mcp::server::ASK_DEADLINE` (55 s): the answer needs its part.
const ASSISTANT_WAIT: Duration = Duration::from_secs(35);

/// The app is a few seconds old and its installed answer model is not published yet: wait for it,
/// so that the first question gets its answer and not "not ready". Ends with a Stop, with the
/// model, or when the runtime says that none is coming.
pub fn model_of_this_start(
    cancel: &CancelToken,
    waiting: &mut dyn FnMut(),
) -> Option<Arc<dyn ChatModel>> {
    wait_for_model(
        cancel,
        waiting,
        &|| msd_types::models().chat(),
        &msd_runtime::chat_expected,
        &msd_runtime::is_started,
        (MODEL_WAIT, START_WAIT),
    )
}

/// The same for a question from an assistant, which does not wait as long as a person.
pub fn model_for_assistant(
    cancel: &CancelToken,
    waiting: &mut dyn FnMut(),
) -> Option<Arc<dyn ChatModel>> {
    wait_for_model(
        cancel,
        waiting,
        &|| msd_types::models().chat(),
        &msd_runtime::chat_expected,
        &msd_runtime::is_started,
        (ASSISTANT_WAIT, ASSISTANT_WAIT),
    )
}

fn wait_for_model(
    cancel: &CancelToken,
    waiting: &mut dyn FnMut(),
    published: &dyn Fn() -> Option<Arc<dyn ChatModel>>,
    expected: &dyn Fn() -> bool,
    started: &dyn Fn() -> bool,
    (limit, in_all): (Duration, Duration),
) -> Option<Arc<dyn ChatModel>> {
    let began = Instant::now();
    let mut since_start = began;
    let mut told = false;
    loop {
        if !started() {
            since_start = Instant::now();
        }
        let over = since_start.elapsed() >= limit || began.elapsed() >= in_all;
        // Asked before looking: the model is published first and only then no longer expected.
        let more = expected();
        if let Some(model) = published() {
            return Some(model);
        }
        if !more || cancel.is_cancelled() || over {
            return None;
        }
        if !told {
            told = true;
            waiting();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tauri::command(async)]
pub fn chat_status() -> Result<ChatModelStatus, String> {
    let model = msd_types::models().chat();
    let gate = GenerationGate::global();
    let runtime = RuntimeHints::current();
    let starting = model.is_none() && msd_runtime::chat_expected();
    Ok(ChatModelStatus {
        // A question asked in the first seconds of a start waits for the model by itself.
        ready: model.is_some() || starting,
        starting,
        model: model
            .as_ref()
            .map(|m| msd_llm::display_model_name(&m.model_id())),
        label: model
            .as_ref()
            .map(|m| msd_llm::ai_label(&m.model_id(), Lang::En, false)),
        context_tokens: model.as_ref().map(|m| m.context_tokens()),
        tier: model
            .as_ref()
            .map(|m| runtime.tier_for(m.context_tokens()).code().to_string()),
        running: gate.running(),
        queued: gate.queued(),
    })
}

/// One chat in the history list.
#[derive(Debug, Clone, Serialize)]
pub struct ChatTurn {
    pub id: String,
    pub conversation_id: String,
    pub title: String,
    pub question: String,
    pub answer: String,
    pub chatbot: String,
    pub citations: Vec<AnswerSource>,
    pub label: String,
    pub status: String,
    pub kind: String,
    pub created_at: String,
    pub updated_at: String,
}

/// One saved message.
#[derive(Debug, Clone, Serialize)]
pub struct ChatMessageView {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub text: String,
    pub sources: Vec<AnswerSource>,
    pub citations: Vec<AnswerSource>,
    pub label: String,
    pub status: String,
    pub kind: String,
    pub confidence: String,
    pub badges: Vec<msd_types::api::AnswerBadge>,
    pub model: String,
    pub created_at: String,
}

fn busy() -> String {
    "Chats are busy. Try again.".to_string()
}

pub fn list_turns(store: &CatalogStore, chatbot: Option<&str>) -> Result<Vec<ChatTurn>, String> {
    let mut out = Vec::new();
    for chat in store.list_conversations()? {
        if chatbot.is_some_and(|id| id != chat.chatbot_id) {
            continue;
        }
        let messages = store.messages_for(&chat.id)?;
        let question = messages
            .iter()
            .find(|m| m.role == "user")
            .map(|m| m.text.clone())
            .unwrap_or_else(|| chat.title.clone());
        let last = messages.iter().rev().find(|m| m.role == "assistant");
        let verifier = last.map(verifier_of).unwrap_or_default();
        out.push(ChatTurn {
            id: chat.id.clone(),
            conversation_id: chat.id.clone(),
            title: chat.title.clone(),
            question,
            answer: last.map(|m| m.text.clone()).unwrap_or_default(),
            chatbot: chat.chatbot_id.clone(),
            citations: last.map(cited_of).unwrap_or_default(),
            label: verifier.label,
            status: verifier.status,
            kind: verifier.kind,
            created_at: iso_utc(chat.created_at),
            updated_at: iso_utc(chat.updated_at),
        });
    }
    Ok(out)
}

pub fn conversation_view(
    store: &CatalogStore,
    conversation_id: &str,
) -> Result<Vec<ChatMessageView>, String> {
    Ok(store
        .messages_for(conversation_id)?
        .iter()
        .map(|m| {
            let verifier = verifier_of(m);
            ChatMessageView {
                id: m.id.clone(),
                conversation_id: m.conversation_id.clone(),
                role: m.role.clone(),
                text: m.text.clone(),
                sources: sources_of(m),
                citations: cited_of(m),
                label: verifier.label,
                status: verifier.status,
                kind: verifier.kind,
                confidence: m.confidence.clone(),
                badges: verifier.badges,
                model: m.model.clone(),
                created_at: iso_utc(m.created_at),
            }
        })
        .collect())
}

fn latest_or(
    store: &CatalogStore,
    conversation_id: Option<&str>,
) -> Result<Option<String>, String> {
    if let Some(id) = conversation_id.filter(|id| !id.is_empty()) {
        return Ok(Some(id.to_string()));
    }
    Ok(store.latest_conversation()?.map(|c| c.id))
}

/// Markdown export of one conversation (the latest when no id is given).
pub fn export_conversation(
    store: &CatalogStore,
    conversation_id: Option<&str>,
) -> Result<String, String> {
    let Some(id) = latest_or(store, conversation_id)? else {
        return Ok(String::new());
    };
    let title = store
        .list_conversations()?
        .into_iter()
        .find(|c| c.id == id)
        .map(|c| c.title)
        .unwrap_or_else(|| "Ask my transcripts".into());
    let messages = store.messages_for(&id)?;
    let mut turns = Vec::new();
    let mut model = String::new();
    let mut question: Option<String> = None;
    for message in &messages {
        match message.role.as_str() {
            "user" => question = Some(message.text.clone()),
            "assistant" => {
                let verifier = verifier_of(message);
                let ai_generated = !verifier.label.is_empty();
                if ai_generated && !message.model.is_empty() {
                    model = message.model.clone();
                }
                turns.push(ExportTurn {
                    question: question.take().unwrap_or_default(),
                    answer: message.text.clone(),
                    cited: cited_of(message),
                    label: verifier.label,
                    ai_generated,
                });
            }
            _ => {}
        }
    }
    if model.is_empty() {
        model = "the local model".into();
    }
    Ok(export_markdown(
        &title,
        &turns,
        &model,
        env!("CARGO_PKG_VERSION"),
    ))
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn chat_list(chatbot: Option<String>) -> Result<Vec<ChatTurn>, String> {
    let Some(store) = catalog() else {
        return Ok(Vec::new());
    };
    let guard = store.lock().map_err(|_| busy())?;
    list_turns(&guard, chatbot.as_deref())
}

/// Messages of one conversation (the latest when no id is given).
#[tauri::command(async, rename_all = "snake_case")]
pub fn chat_get(conversation_id: Option<String>) -> Result<Vec<ChatMessageView>, String> {
    let Some(store) = catalog() else {
        return Ok(Vec::new());
    };
    let guard = store.lock().map_err(|_| busy())?;
    match latest_or(&guard, conversation_id.as_deref())? {
        Some(id) => conversation_view(&guard, &id),
        None => Ok(Vec::new()),
    }
}

/// Delete one conversation (the latest when no id is given), or every chat with `all`.
#[tauri::command(async, rename_all = "snake_case")]
pub fn chat_delete(conversation_id: Option<String>, all: Option<bool>) -> Result<bool, String> {
    let Some(store) = catalog() else {
        return Ok(true);
    };
    let guard = store.lock().map_err(|_| busy())?;
    if all.unwrap_or(false) {
        guard.clear_conversations()?;
        return Ok(true);
    }
    if let Some(id) = latest_or(&guard, conversation_id.as_deref())? {
        guard.delete_conversation(&id)?;
    }
    Ok(true)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn chat_export(conversation_id: Option<String>) -> Result<String, String> {
    let Some(store) = catalog() else {
        return Ok(String::new());
    };
    let guard = store.lock().map_err(|_| busy())?;
    export_conversation(&guard, conversation_id.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use msd_llm::fake::FakeChatModel;
    use std::time::Duration;

    #[derive(Default)]
    struct Collect(Mutex<Vec<(String, serde_json::Value)>>);

    impl ChatSink for Collect {
        fn emit(&self, event: &str, payload: serde_json::Value) {
            self.0.lock().unwrap().push((event.to_string(), payload));
        }
    }

    impl Collect {
        fn names(&self) -> Vec<String> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(|(n, _)| n.clone())
                .collect()
        }
        fn deltas(&self) -> String {
            self.0
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == EVENT_DELTA)
                .map(|(_, p)| p["text"].as_str().unwrap_or("").to_string())
                .collect()
        }
    }

    fn talk() -> String {
        let mut body = String::from("# Pricing talk\n");
        for i in 0..40u32 {
            let line = if i == 20 {
                "Speaker 1: The price is 20 euros per seat for small teams.".to_string()
            } else {
                format!("Speaker 2: Filler line number {i} about the weather and travel plans.")
            };
            body.push_str(&format!(
                "[{:02}:{:02}] {line}\n",
                (i * 10) / 60,
                (i * 10) % 60
            ));
        }
        body
    }

    fn setup(
        model: Option<Arc<dyn ChatModel>>,
    ) -> (
        Mutex<Engine>,
        Mutex<CatalogStore>,
        Option<Arc<dyn ChatModel>>,
    ) {
        let mut engine = Engine::new();
        engine.import_bytes("talk.txt", talk().as_bytes()).unwrap();
        (
            Mutex::new(engine),
            Mutex::new(CatalogStore::open_in_memory().unwrap()),
            model,
        )
    }

    fn args(question: &str, request_id: &str) -> AskArgs {
        AskArgs {
            question: question.into(),
            request_id: request_id.into(),
            persist: true,
            // Deterministic budgets: never read this PC's runtime or bench.json in tests.
            runtime: Some(RuntimeHints::default()),
            ..AskArgs::default()
        }
    }

    #[test]
    fn ask_streams_events_saves_the_turn_and_exports_it() {
        let fake = Arc::new(
            FakeChatModel::new("qwen3.5-2b-instruct-q4_k_m", 4096).with_replies([
                "They charge 20 euros per seat [1].",
                "It is for small teams [1].",
            ]),
        );
        let (engine, store, model) = setup(Some(fake.clone()));
        let gate = GenerationGate::default();
        let env = AskEnv {
            engine: &engine,
            catalog: Some(&store),
            model,
            gate: &gate,
            limits: None,
            coming: None,
        };
        let sink = Collect::default();
        let done = run_ask(&env, args("What is the price per seat?", "r1"), &sink);
        assert_eq!(done.status, "answered", "{done:?}");
        assert_eq!(done.label, "AI answer from Qwen3.5-2B on this PC");
        assert_eq!(done.cited, vec![1]);
        assert!(done.citations[0].text.contains("20 euros per seat"));
        let names = sink.names();
        assert_eq!(names.first().map(String::as_str), Some(EVENT_SOURCES));
        assert!(names.contains(&EVENT_STATUS.to_string()));
        assert_eq!(names.last().map(String::as_str), Some(EVENT_DONE));
        assert_eq!(sink.deltas().trim(), done.text);
        let conversation = done.conversation_id.clone().unwrap();

        // A follow-up in the same conversation carries the history.
        let mut follow = args("And who is it for?", "r2");
        follow.conversation_id = Some(conversation.clone());
        let second = run_ask(&env, follow, &Collect::default());
        assert_eq!(
            second.conversation_id.as_deref(),
            Some(conversation.as_str())
        );
        let guard = store.lock().unwrap();
        let turns = list_turns(&guard, None).unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].question, "What is the price per seat?");
        assert_eq!(turns[0].answer, "It is for small teams [1].");
        let view = conversation_view(&guard, &conversation).unwrap();
        assert_eq!(view.len(), 4);
        assert_eq!(view[1].label, "AI answer from Qwen3.5-2B on this PC");
        let md = export_conversation(&guard, Some(&conversation)).unwrap();
        assert!(md.starts_with("---\nai_generated: true"));
        assert!(md.contains("model: \"Qwen3.5-2B\""));
        assert!(md.contains("## And who is it for?"));
        assert!(md.contains("Check the cited timestamps."));
    }

    #[test]
    fn the_runtime_tier_sets_the_budget_and_the_bench_sets_the_speed() {
        let ask_three_times = |runtime: RuntimeHints| {
            let fake = Arc::new(
                FakeChatModel::new("m", 8192)
                    .with_reply_fn(|_| "They charge 20 euros per seat [1].".into()),
            );
            let (engine, store, model) = setup(Some(fake.clone()));
            let gate = GenerationGate::default();
            let env = AskEnv {
                engine: &engine,
                catalog: Some(&store),
                model,
                gate: &gate,
                limits: None,
                coming: None,
            };
            let ask = |question: &str, id: &str, conversation: Option<String>| AskArgs {
                conversation_id: conversation,
                runtime: Some(runtime.clone()),
                ..args(question, id)
            };
            let first = run_ask(
                &env,
                ask("What is the price per seat?", "t-1", None),
                &NoSink,
            );
            assert_eq!(first.status, "answered", "{first:?}");
            let conversation = first.conversation_id.clone();
            for id in ["t-2", "t-3"] {
                let next = ask(
                    "What is the price per seat again?",
                    id,
                    conversation.clone(),
                );
                assert_eq!(run_ask(&env, next, &NoSink).status, "answered");
            }
            fake.calls().pop().unwrap().len()
        };
        // T2 (no runtime answer, 8192 context): system + 1 earlier turn + question.
        assert_eq!(ask_three_times(RuntimeHints::default()), 4);
        // T3 on the GPU: system + 2 earlier turns + question.
        let gpu = RuntimeHints {
            tier: Some("t3".into()),
            chat_device: "gpu".into(),
            pp_tps: Some(900.0),
        };
        assert_eq!(ask_three_times(gpu.clone()), 6);
        // The same PC after a fall back to the CPU budgets as T2 again.
        let cpu = RuntimeHints {
            chat_device: "cpu".into(),
            ..gpu
        };
        assert_eq!(ask_three_times(cpu), 4);

        let bench = msd_hw::bench::BenchFile {
            results: vec![
                msd_hw::bench::BenchResult {
                    device: "gpu".into(),
                    pp_tps: 950.0,
                    ..Default::default()
                },
                msd_hw::bench::BenchResult {
                    device: "cpu".into(),
                    pp_tps: 60.0,
                    ..Default::default()
                },
            ],
            chosen: "cpu".into(),
        };
        assert_eq!(bench_prompt_speed(&bench), Some(60.0));
        let gpu_chosen = msd_hw::bench::BenchFile {
            chosen: "gpu".into(),
            ..bench
        };
        assert_eq!(bench_prompt_speed(&gpu_chosen), Some(950.0));
        assert_eq!(
            bench_prompt_speed(&msd_hw::bench::BenchFile::default()),
            None
        );
    }

    /// Someone presses Stop while the reranker reads the passages.
    struct StoppedWhileReading(Arc<GenerationGate>);
    impl msd_types::Reranker for StoppedWhileReading {
        fn model_id(&self) -> String {
            "slow".into()
        }
        fn rerank(&self, _: &str, passages: &[String]) -> Result<Vec<f32>, String> {
            assert!(self.0.stop(Some("r1")), "the question is known already");
            Ok(vec![0.0; passages.len()])
        }
    }

    #[test]
    fn stop_reaches_a_question_whose_passages_are_still_being_read() {
        let fake = Arc::new(FakeChatModel::new("m", 4096).with_replies(["Made up."]));
        let (_, store, model) = setup(Some(fake.clone()));
        let gate = Arc::new(GenerationGate::default());
        let reranker: Arc<dyn msd_types::Reranker> =
            Arc::new(StoppedWhileReading(Arc::clone(&gate)));
        let mut engine = Engine::new_with(msd_engine::EngineOptions {
            embedder: Arc::new(|| None),
            reranker: Arc::new(move || Some(Arc::clone(&reranker))),
            embed_worker: false,
            ..Default::default()
        })
        .unwrap();
        engine.import_bytes("talk.txt", talk().as_bytes()).unwrap();
        let engine = Mutex::new(engine);
        let env = AskEnv {
            engine: &engine,
            catalog: Some(&store),
            model,
            gate: &gate,
            limits: None,
            coming: None,
        };
        let sink = Collect::default();
        let done = run_ask(&env, args("What is the price per seat?", "r1"), &sink);
        assert_eq!(done.status, "stopped");
        assert_eq!(sink.names(), vec![EVENT_DONE.to_string()]);
        assert_eq!(fake.call_count(), 0);
        assert!(list_turns(&store.lock().unwrap(), None).unwrap().is_empty());
        assert!(!gate.stop(Some("r1")), "forgotten once it is over");
    }

    #[test]
    fn refusal_and_no_model_need_no_model_call() {
        let fake = Arc::new(FakeChatModel::new("m", 4096).with_replies(["Made up."]));
        let (engine, store, model) = setup(Some(fake.clone()));
        let gate = GenerationGate::default();
        let env = AskEnv {
            engine: &engine,
            catalog: Some(&store),
            model,
            gate: &gate,
            limits: None,
            coming: None,
        };
        let done = run_ask(
            &env,
            args("quantum chromodynamics lattice gauge", "r"),
            &NoSink,
        );
        assert_eq!(done.status, "refused");
        assert!(done.refused);
        assert_eq!(done.text, "Your transcripts don't cover this.");
        assert_eq!(fake.call_count(), 0);
        let env = AskEnv { model: None, ..env };
        let done = run_ask(&env, args("What is the price per seat?", "r3"), &NoSink);
        assert_eq!(done.status, "no_model");
    }

    #[test]
    fn a_question_in_the_first_seconds_waits_for_the_installed_model() {
        let fake = Arc::new(
            FakeChatModel::new("qwen3.5-2b", 8192)
                .with_replies(["It costs 20 euros per seat [1]."]),
        );
        let (engine, store, model) = setup(Some(fake.clone()));
        let gate = GenerationGate::default();
        let looks = AtomicU64::new(0);
        let coming = |cancel: &CancelToken, waiting: &mut dyn FnMut()| {
            wait_for_model(
                cancel,
                waiting,
                &|| {
                    (looks.fetch_add(1, Ordering::SeqCst) >= 3)
                        .then(|| model.clone())
                        .flatten()
                },
                &|| true,
                &|| true,
                (Duration::from_secs(20), Duration::from_secs(20)),
            )
        };
        let env = AskEnv {
            engine: &engine,
            catalog: Some(&store),
            model: None,
            gate: &gate,
            limits: None,
            coming: Some(&coming),
        };
        let sink = Collect::default();
        let done = run_ask(&env, args("What is the price per seat?", "early"), &sink);
        assert_eq!(done.status, "answered", "{}", done.text);
        assert_eq!(
            sink.names().iter().filter(|n| *n == EVENT_STATUS).count(),
            2,
            "one for the start of the model, one for reading: {:?}",
            sink.names()
        );
        assert_eq!(sink.names()[0], EVENT_STATUS);
    }

    #[test]
    fn the_wait_for_the_model_ends_with_a_stop_or_when_none_is_coming() {
        let limit = Duration::from_secs(20);
        let mut told = 0;
        let began = Instant::now();
        let none = wait_for_model(
            &CancelToken::new(),
            &mut || told += 1,
            &|| None,
            &|| false,
            &|| true,
            (limit, limit),
        );
        assert!(none.is_none());
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut waits = |cancel: &CancelToken, started: bool, limits| {
            wait_for_model(
                cancel,
                &mut || told += 1,
                &|| None,
                &|| true,
                &|| started,
                limits,
            )
            .is_none()
        };
        assert!(waits(&cancel, true, (limit, limit)));
        assert!(began.elapsed() < Duration::from_secs(5));
        // Over the limit: the question is answered with "not ready" as before.
        let short = Duration::from_millis(250);
        let late = CancelToken::new();
        assert!(waits(&late, true, (short, limit)));
        // Before the runtime has started only the limit in all counts.
        let rebuilt = Instant::now();
        assert!(waits(&late, false, (short, short * 4)));
        assert!(rebuilt.elapsed() >= short * 4);
        assert_eq!(told, 2);
    }

    #[test]
    fn summaries_pick_the_transcript_and_report_progress() {
        let fake = Arc::new(FakeChatModel::new("qwen3.5-2b", 8192).with_reply_fn(|_| {
            "The talk is about prices. The price is 20 euros per seat [1].".into()
        }));
        let (engine, store, model) = setup(Some(fake.clone()));
        let gate = GenerationGate::default();
        let env = AskEnv {
            engine: &engine,
            catalog: Some(&store),
            model,
            gate: &gate,
            limits: None,
            coming: None,
        };
        let sink = Collect::default();
        let done = run_ask(&env, args("Summarize this transcript", "s1"), &sink);
        assert_eq!(done.kind, "summary");
        assert_eq!(done.status, "answered", "{done:?}");
        assert!(done.summary);
        assert_eq!(done.label, "AI summary from Qwen3.5-2B on this PC");
        assert!(sink.names().contains(&EVENT_PROGRESS.to_string()));
        // Two transcripts and no title in the question: the user picks one.
        engine
            .lock()
            .unwrap()
            .import_bytes(
                "other.txt",
                b"# Other talk\n[00:01] Speaker 1: Something else entirely.\n",
            )
            .unwrap();
        let pick = run_ask(&env, args("Summarize please", "s2"), &NoSink);
        assert_eq!(pick.status, "pick_transcript");
        assert_eq!(pick.candidates.len(), 2);
        let titles: Vec<String> = pick.candidates.iter().map(|t| t.title.clone()).collect();
        let other = titles
            .iter()
            .find(|t| t.as_str() != done.sources[0].title)
            .cloned()
            .unwrap();
        let named = run_ask(&env, args(&format!("Summarize «{other}»"), "s3"), &NoSink);
        assert_eq!(named.status, "answered", "{titles:?} {named:?}");
        assert_eq!(named.sources[0].title, other);
    }

    #[test]
    fn embedding_pause_is_counted_and_safe_mode_never_resumes_it() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let record = |calls: &Arc<Mutex<Vec<bool>>>| {
            let calls = Arc::clone(calls);
            move |paused: bool| calls.lock().unwrap().push(paused)
        };
        // Two answers on one engine: paused once, resumed when the second ends.
        let key = 0x5eed_0001;
        let first = EmbedPause::begin(key, false, record(&calls));
        let second = EmbedPause::begin(key, false, record(&calls));
        assert_eq!(*calls.lock().unwrap(), vec![true]);
        drop(first);
        assert_eq!(*calls.lock().unwrap(), vec![true], "one answer still runs");
        drop(second);
        assert_eq!(*calls.lock().unwrap(), vec![true, false]);

        // Safe mode: paused, never resumed.
        let safe_calls = Arc::new(Mutex::new(Vec::new()));
        let safe = EmbedPause::begin(0x5eed_0002, true, record(&safe_calls));
        drop(safe);
        assert_eq!(*safe_calls.lock().unwrap(), vec![true]);
    }

    #[test]
    fn a_streaming_answer_keeps_the_app_busy_and_embedding_paused() {
        let fake = Arc::new(
            FakeChatModel::new("m", 4096)
                .with_replies(["The price is 20 euros per seat [1]."])
                .with_piece_delay(Duration::from_millis(15)),
        );
        let (engine, store, model) = setup(Some(fake));
        let gate = GenerationGate::default();
        let env = AskEnv {
            engine: &engine,
            catalog: Some(&store),
            model,
            gate: &gate,
            limits: None,
            coming: None,
        };
        let key = &engine as *const Mutex<Engine> as usize;
        type Seen = (bool, usize, Vec<msd_engine::PauseReason>);
        struct Watch<'e> {
            key: usize,
            engine: &'e Mutex<Engine>,
            seen: Mutex<Option<Seen>>,
        }
        impl ChatSink for Watch<'_> {
            fn emit(&self, event: &str, _: serde_json::Value) {
                if event == EVENT_DELTA {
                    let mut seen = self.seen.lock().unwrap();
                    if seen.is_none() {
                        let paused = pause_counts()
                            .lock()
                            .unwrap()
                            .get(&self.key)
                            .copied()
                            .unwrap_or(0);
                        let reasons = self.engine.lock().unwrap().embedding_pause_reasons();
                        *seen = Some((crate::headless::keeps_running_in_tray(), paused, reasons));
                    }
                }
            }
        }
        let watch = Watch {
            key,
            engine: &engine,
            seen: Mutex::new(None),
        };
        let done = run_ask(&env, args("What is the price per seat?", "busy-1"), &watch);
        assert_eq!(done.status, "answered", "{done:?}");
        let (busy, paused, reasons) = watch.seen.lock().unwrap().take().expect("text streamed");
        assert!(
            busy,
            "closing the window hides it to the tray while it streams"
        );
        assert_eq!(paused, 1, "embedding is paused while it streams");
        assert_eq!(
            reasons,
            vec![msd_engine::PauseReason::Answer],
            "with the engine's answer reason"
        );
        assert!(
            !pause_counts().lock().unwrap().contains_key(&key),
            "and resumed afterwards"
        );
        assert!(
            !engine
                .lock()
                .unwrap()
                .embedding_pause_reasons()
                .contains(&msd_engine::PauseReason::Answer),
            "the answer reason is gone once it ends"
        );
    }

    #[test]
    fn an_answer_never_lifts_a_pause_for_another_reason() {
        let (engine, _, _) = setup(None);
        engine
            .lock()
            .unwrap()
            .pause_embedding(msd_engine::PauseReason::Battery);
        let answering = EmbedPause::for_engine(&engine);
        drop(answering);
        let reasons = engine.lock().unwrap().embedding_pause_reasons();
        assert_eq!(reasons, vec![msd_engine::PauseReason::Battery]);
        assert!(engine.lock().unwrap().embedding_paused());
    }

    #[test]
    fn the_conversation_id_comes_back_even_when_the_turn_is_not_saved() {
        let (engine, store, _) = setup(None);
        let gate = GenerationGate::default();
        let env = AskEnv {
            engine: &engine,
            catalog: Some(&store),
            model: None,
            gate: &gate,
            limits: None,
            coming: None,
        };
        let mut ask = args("What is the price per seat?", "cid-1");
        ask.persist = false;
        ask.conversation_id = Some("c-follow-up".into());
        let sink = Collect::default();
        let done = run_ask(&env, ask, &sink);
        assert_eq!(done.conversation_id.as_deref(), Some("c-follow-up"));
        let events = sink.0.lock().unwrap();
        let (name, payload) = events.last().unwrap();
        assert_eq!(name, EVENT_DONE);
        assert_eq!(payload["conversation_id"], "c-follow-up");
    }

    #[test]
    fn stop_reaches_a_running_answer_within_two_seconds() {
        let fake = Arc::new(
            FakeChatModel::new("m", 4096)
                .with_replies(["The price is 20 euros per seat and it stays the same [1]."])
                .with_first_delay(Duration::from_secs(8)),
        );
        let (engine, store, model) = setup(Some(fake));
        let gate = Arc::new(GenerationGate::default());
        let stopper = Arc::clone(&gate);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // Press Stop once the answer is running.
            for _ in 0..200 {
                std::thread::sleep(Duration::from_millis(20));
                if stopper.stop(Some("r-stop")) {
                    tx.send(std::time::Instant::now()).unwrap();
                    return;
                }
            }
        });
        let env = AskEnv {
            engine: &engine,
            catalog: Some(&store),
            model,
            gate: &gate,
            limits: None,
            coming: None,
        };
        let done = run_ask(&env, args("What is the price per seat?", "r-stop"), &NoSink);
        let finished = std::time::Instant::now();
        let pressed = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(done.status, "stopped");
        assert!(done.stopped);
        let took = finished.duration_since(pressed);
        assert!(took < Duration::from_secs(2), "Stop took {took:?}");
    }

    /// Real model, run by hand: `cargo test -p msd-app real_model -- --ignored --nocapture`.
    /// Uses the runtime (lane L2) with the files in `D:\msd-dev-data\components` (or
    /// `MSD_COMPONENTS`), a fresh data root under `D:\msd-tmp\answers` (or `MSD_TEST_ROOT`) and an
    /// in-memory library. Prints first-token latency and the answers for the report.
    #[test]
    #[ignore = "needs the downloaded runtime and answer model"]
    fn real_model_answers_summarizes_and_stops() {
        use std::path::PathBuf;
        use std::time::Instant;

        let components = std::env::var_os("MSD_COMPONENTS")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\msd-dev-data\components"));
        if !components.join("models").exists() {
            eprintln!("skipped: no components in {}", components.display());
            return;
        }
        let root = std::env::var_os("MSD_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\msd-tmp\answers"))
            .join(format!("real-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        msd_runtime::start_models_in(&root, &components).unwrap();
        let deadline = Instant::now() + Duration::from_secs(300);
        let model = loop {
            if let Some(model) = msd_types::models().chat() {
                break model;
            }
            assert!(Instant::now() < deadline, "the answer model did not start");
            std::thread::sleep(Duration::from_millis(500));
        };
        eprintln!("model {} ctx {}", model.model_id(), model.context_tokens());

        let mut engine = Engine::new();
        engine
            .import_bytes("pricing-talk.txt", talk().as_bytes())
            .unwrap();
        let greek = "# Ομιλία για τις τιμές\n\
            [00:05] Speaker 1: Καλησπέρα σε όλους.\n\
            [00:40] Speaker 1: Η τιμή είναι 12 ευρώ τον μήνα για κάθε θέση.\n\
            [01:10] Speaker 2: Οι ομάδες με πάνω από 10 άτομα παίρνουν έκπτωση 15%.\n\
            [01:40] Speaker 1: Η δοκιμή διαρκεί 14 ημέρες.\n";
        engine.import_bytes("timi.txt", greek.as_bytes()).unwrap();
        let engine = Mutex::new(engine);
        let store = Mutex::new(CatalogStore::open_in_memory().unwrap());
        let gate = GenerationGate::default();
        let env = AskEnv {
            engine: &engine,
            catalog: Some(&store),
            model: Some(model),
            gate: &gate,
            limits: None,
            coming: None,
        };

        struct Timed {
            started: Instant,
            first: Mutex<Option<Duration>>,
        }
        impl ChatSink for Timed {
            fn emit(&self, event: &str, _: serde_json::Value) {
                if event == EVENT_DELTA {
                    let mut first = self.first.lock().unwrap();
                    if first.is_none() {
                        *first = Some(self.started.elapsed());
                    }
                }
            }
        }
        let timed = |question: &str, id: &str| {
            let sink = Timed {
                started: Instant::now(),
                first: Mutex::new(None),
            };
            // Budgets from the runtime that this test started (tier, device, bench speed).
            let ask = AskArgs {
                runtime: None,
                ..args(question, id)
            };
            let done = run_ask(&env, ask, &sink);
            let total = sink.started.elapsed();
            let first = *sink.first.lock().unwrap();
            eprintln!(
                "\n[{id}] {question}\nstatus {} · first token {:?} · total {:?} · cited {:?} · badges {:?}\n{}\n{}",
                done.status,
                first,
                total,
                done.cited,
                done.badges.iter().map(|b| b.kind.as_str()).collect::<Vec<_>>(),
                done.label,
                done.text
            );
            done
        };

        let en = timed("What is the price per seat?", "real-en");
        assert_eq!(en.status, "answered");
        assert_eq!(en.language, "en");
        assert!(en.label.starts_with("AI answer from "));
        let el = timed("Πόσο κοστίζει κάθε θέση τον μήνα;", "real-el");
        assert_eq!(el.status, "answered");
        assert_eq!(el.language, "el");
        assert!(el.label.starts_with("Απάντηση ΤΝ από"));
        let refused = timed(
            "What did they say about quantum chromodynamics?",
            "real-none",
        );
        assert_eq!(refused.status, "refused");

        let mut summary = args("Summarize «Pricing talk»", "real-sum");
        summary.summary = true;
        let started = Instant::now();
        let sum = run_ask(&env, summary, &NoSink);
        eprintln!(
            "\n[real-sum] status {} · {:?} · cited {:?}\n{}\n{}",
            sum.status,
            started.elapsed(),
            sum.cited,
            sum.label,
            sum.text
        );
        assert_eq!(sum.kind, "summary");
        assert_eq!(sum.status, "answered");

        // Stop after the first streamed piece; the answer must end within 2 s.
        struct StopOnFirst<'a> {
            gate: &'a GenerationGate,
            pressed: Mutex<Option<Instant>>,
        }
        impl ChatSink for StopOnFirst<'_> {
            fn emit(&self, event: &str, _: serde_json::Value) {
                if event == EVENT_DELTA {
                    let mut pressed = self.pressed.lock().unwrap();
                    if pressed.is_none() {
                        *pressed = Some(Instant::now());
                        self.gate.stop(Some("real-stop"));
                    }
                }
            }
        }
        let sink = StopOnFirst {
            gate: &gate,
            pressed: Mutex::new(None),
        };
        let mut long = args(
            "Explain in detail everything they said about the price per seat and small teams.",
            "real-stop",
        );
        long.chatbot = None;
        let done = run_ask(&env, long, &sink);
        let took = sink.pressed.lock().unwrap().map(|p| p.elapsed());
        eprintln!(
            "\n[real-stop] status {} · stop took {:?}",
            done.status, took
        );
        assert_eq!(done.status, "stopped");
        assert!(took.unwrap() < Duration::from_secs(2));

        msd_runtime::shutdown();
    }
}
