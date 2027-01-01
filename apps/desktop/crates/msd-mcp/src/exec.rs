//! Tool execution, independent of the MCP transport. Every function here is synchronous and
//! runs on a blocking thread. It validates arguments, enforces sharing and scopes, sanitizes
//! third-party text and applies the output caps.

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Map, Value};

use crate::backend::{
    AskRequest, BackendError, ChatbotInfo, LibraryBackend, LibraryInfo, Passage, SearchRequest,
    SegmentInfo, TranscriptInfo,
};
use crate::text::{
    cap_chars, contains_folded, parse_start, passage_link, sanitize, sanitize_line, timestamp,
    untimed_label, usable_link,
};
use crate::tools::{
    ASK_MAX_CHARS, FETCH_TEXT_MAX_CHARS, READ_DEFAULT_CHARS, READ_MAX_CHARS, READ_MIN_CHARS,
    SEARCH_MAX_CHARS, SNIPPET_MAX_CHARS, UNTRUSTED_NOTICE,
};

/// A successful tool call: the structured result plus what the Connections log keeps.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutput {
    pub structured: Value,
    pub result_count: u32,
    pub query_len: u32,
}

/// A failed tool call. The message is shown to the user by the assistant (`isError`).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolFailure {
    pub message: String,
    pub query_len: u32,
}

impl ToolFailure {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            query_len: 0,
        }
    }
}

impl From<BackendError> for ToolFailure {
    fn from(error: BackendError) -> Self {
        Self::new(error.message())
    }
}

type Outcome = Result<ToolOutput, ToolFailure>;

pub const UNKNOWN_ID_MESSAGE: &str =
    "This id is not in the shared libraries. Run search again to get a current id.";
pub const UNKNOWN_TRANSCRIPT_MESSAGE: &str =
    "This transcript is not in the shared libraries. Call list_transcripts to see the ids.";
pub const NOTHING_SHARED_MESSAGE: &str = "No library is shared with assistants yet. Open MuteScroll Desktop and turn on sharing for a library.";
const SHORTENED_NOTE: &str = "Results were shortened. Call fetch with an id for the full passage.";
const KEYWORD_ONLY_NOTE: &str =
    "Keyword search only: search by meaning is not ready, or busy with new transcripts. A passage that says this in other words can be missing; try other words, or search again in a minute.";
const NO_WORDS_NOTE: &str =
    "No passage holds enough of these words. That does not show that the transcripts do not cover it.";
const NOT_COVERED_NOTE: &str = "Your transcripts do not cover this.";

/// Runs one tool. `name` must be one of [`crate::tools::TOOL_NAMES`].
pub fn run_tool(backend: &dyn LibraryBackend, name: &str, args: &Map<String, Value>) -> Outcome {
    match name {
        "search" => search(backend, args),
        "fetch" => fetch(backend, args),
        "read_transcript" => read_transcript(backend, args),
        "list_libraries" => list_libraries(backend, args),
        "list_transcripts" => list_transcripts(backend, args),
        "ask" => ask(backend, args),
        other => Err(ToolFailure::new(format!("Unknown tool: {other}"))),
    }
}

/// Length of the query or question argument, for the Connections log.
pub fn query_length(name: &str, args: &Map<String, Value>) -> u32 {
    let key = match name {
        "search" | "list_transcripts" => "query",
        "ask" => "question",
        _ => return 0,
    };
    args.get(key)
        .and_then(Value::as_str)
        .map(|text| text.chars().count() as u32)
        .unwrap_or(0)
}

// ---------- arguments ----------

fn check_keys(tool: &str, args: &Map<String, Value>, allowed: &[&str]) -> Result<(), ToolFailure> {
    for key in args.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ToolFailure::new(format!(
                "Unknown argument \"{}\" for {tool}. Allowed: {}.",
                sanitize_line(key, 40),
                allowed.join(", ")
            )));
        }
    }
    Ok(())
}

fn opt_str(
    args: &Map<String, Value>,
    key: &str,
    max: usize,
) -> Result<Option<String>, ToolFailure> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > max {
                Err(ToolFailure::new(format!(
                    "\"{key}\" is longer than {max} characters."
                )))
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(Value::Number(number)) if key == "start" => Ok(Some(number.to_string())),
        Some(_) => Err(ToolFailure::new(format!("\"{key}\" must be text."))),
    }
}

fn req_str(args: &Map<String, Value>, key: &str, max: usize) -> Result<String, ToolFailure> {
    opt_str(args, key, max)?.ok_or_else(|| ToolFailure::new(format!("\"{key}\" is required.")))
}

fn opt_int(
    args: &Map<String, Value>,
    key: &str,
    min: u64,
    max: u64,
    default: u64,
) -> Result<u64, ToolFailure> {
    let value = match args.get(key) {
        None | Some(Value::Null) => return Ok(default),
        Some(Value::Number(number)) => number.as_u64().or_else(|| {
            number
                .as_f64()
                .filter(|f| f.fract() == 0.0 && *f >= 0.0)
                .map(|f| f as u64)
        }),
        Some(Value::String(text)) => text.trim().parse::<u64>().ok(),
        Some(_) => None,
    };
    match value {
        Some(value) if (min..=max).contains(&value) => Ok(value),
        _ => Err(ToolFailure::new(format!(
            "\"{key}\" must be a whole number from {min} to {max}."
        ))),
    }
}

fn opt_language(args: &Map<String, Value>) -> Result<Option<String>, ToolFailure> {
    match opt_str(args, "language", 20)? {
        None => Ok(None),
        Some(code) if code.len() == 2 && code.chars().all(|c| c.is_ascii_lowercase()) => {
            Ok(Some(code))
        }
        Some(_) => Err(ToolFailure::new(
            "\"language\" must be a two-letter code such as en or el.",
        )),
    }
}

// ---------- scope ----------

pub(crate) struct Scope {
    /// Shared libraries by id.
    pub(crate) shared: BTreeMap<String, LibraryInfo>,
    /// Library ids in scope for this call.
    pub(crate) ids: Vec<String>,
}

impl Scope {
    pub(crate) fn visible(&self, transcript: &TranscriptInfo) -> bool {
        transcript.libraries.iter().any(|id| self.ids.contains(id))
    }

    pub(crate) fn library_name(&self, transcript: &TranscriptInfo) -> Option<String> {
        transcript
            .libraries
            .iter()
            .find(|id| self.ids.contains(id))
            .and_then(|id| self.shared.get(id))
            .map(|library| sanitize_line(&library.name, 200))
    }
}

fn shared_libraries(
    backend: &dyn LibraryBackend,
) -> Result<BTreeMap<String, LibraryInfo>, ToolFailure> {
    Ok(backend
        .libraries()?
        .into_iter()
        .filter(|library| library.shared)
        .map(|library| (library.id.clone(), library))
        .collect())
}

fn find_library<'a>(
    shared: &'a BTreeMap<String, LibraryInfo>,
    wanted: &str,
) -> Option<&'a LibraryInfo> {
    let folded = wanted.trim().to_lowercase();
    shared.get(wanted.trim()).or_else(|| {
        shared
            .values()
            .find(|library| library.name.trim().to_lowercase() == folded)
    })
}

fn resolve_chatbot(
    backend: &dyn LibraryBackend,
    name: Option<&str>,
) -> Result<Option<ChatbotInfo>, ToolFailure> {
    let Some(name) = name else {
        return Ok(None);
    };
    match backend.chatbot(name)? {
        Some(bot) => Ok(Some(bot)),
        None => Err(ToolFailure::new(format!(
            "No chatbot named \"{}\" exists in MuteScroll Desktop.",
            sanitize_line(name, 100)
        ))),
    }
}

pub(crate) fn resolve_scope(
    backend: &dyn LibraryBackend,
    library: Option<&str>,
    chatbot: Option<&ChatbotInfo>,
) -> Result<Scope, ToolFailure> {
    let shared = shared_libraries(backend)?;
    if shared.is_empty() {
        return Err(ToolFailure::new(NOTHING_SHARED_MESSAGE));
    }
    let mut ids: Vec<String> = shared.keys().cloned().collect();
    if let Some(bot) = chatbot {
        if let Some(bot_libraries) = &bot.libraries {
            ids.retain(|id| bot_libraries.contains(id));
        }
        if ids.is_empty() {
            return Err(ToolFailure::new(format!(
                "The chatbot \"{}\" has no library that is shared with assistants.",
                sanitize_line(&bot.name, 100)
            )));
        }
    }
    if let Some(wanted) = library {
        let Some(found) = find_library(&shared, wanted) else {
            return Err(ToolFailure::new(format!(
                "No shared library is named \"{}\". Call list_libraries to see the names.",
                sanitize_line(wanted, 100)
            )));
        };
        if !ids.contains(&found.id) {
            return Err(ToolFailure::new(format!(
                "The library \"{}\" is not part of this chatbot.",
                sanitize_line(&found.name, 100)
            )));
        }
        ids = vec![found.id.clone()];
    }
    Ok(Scope { shared, ids })
}

pub(crate) fn transcript_map(
    backend: &dyn LibraryBackend,
) -> Result<HashMap<String, TranscriptInfo>, ToolFailure> {
    Ok(backend
        .transcripts()?
        .into_iter()
        .map(|transcript| (transcript.id.clone(), transcript))
        .collect())
}

fn language_matches(transcript: &TranscriptInfo, code: &str) -> bool {
    transcript
        .language
        .as_deref()
        .map(|language| language.to_lowercase().starts_with(code))
        .unwrap_or(false)
}

fn seconds(ms: Option<u64>) -> f64 {
    ms.map(|ms| ms as f64 / 1000.0).unwrap_or(0.0)
}

pub(crate) fn round3(value: f64) -> f64 {
    if value.is_finite() {
        (value * 1000.0).round() / 1000.0
    } else {
        0.0
    }
}

fn passage_stamp(passage: &Passage, transcript: &TranscriptInfo) -> String {
    match passage.start_ms {
        Some(ms) => timestamp(ms, transcript.duration_seconds),
        None => untimed_label(passage.seg_from),
    }
}

fn speaker(value: Option<&str>) -> Value {
    match value.map(|s| sanitize_line(s, 40)) {
        Some(name) if !name.is_empty() => Value::String(name),
        _ => Value::Null,
    }
}

fn words(list: &[String]) -> Value {
    Value::Array(
        list.iter()
            .take(20)
            .map(|word| Value::String(sanitize_line(word, 60)))
            .collect(),
    )
}

fn opt_text(value: Option<&str>, max: usize) -> Value {
    match value.map(|s| sanitize_line(s, max)) {
        Some(text) if !text.is_empty() => Value::String(text),
        _ => Value::Null,
    }
}

fn join_notes(notes: &[&str]) -> Value {
    if notes.is_empty() {
        Value::Null
    } else {
        Value::String(notes.join(" "))
    }
}

fn confidence(value: &str) -> &'static str {
    match value {
        "high" => "high",
        "medium" => "medium",
        "low" => "low",
        "none" => "none",
        _ => "low",
    }
}

fn search_mode(value: &str) -> &'static str {
    match value {
        "hybrid" => "hybrid",
        "partial_hybrid" => "partial_hybrid",
        _ => "keyword_only",
    }
}

// ---------- tools ----------

fn search(backend: &dyn LibraryBackend, args: &Map<String, Value>) -> Outcome {
    check_keys(
        "search",
        args,
        &[
            "query",
            "library",
            "transcript_id",
            "creator",
            "language",
            "top_k",
            "max_per_transcript",
            "chatbot",
        ],
    )?;
    let query = req_str(args, "query", 500)?;
    let query_len = query.chars().count() as u32;
    let with_len = |mut failure: ToolFailure| {
        failure.query_len = query_len;
        failure
    };
    let library = opt_str(args, "library", 200).map_err(with_len)?;
    let transcript_id = opt_str(args, "transcript_id", 200).map_err(with_len)?;
    let creator = opt_str(args, "creator", 200).map_err(with_len)?;
    let language = opt_language(args).map_err(with_len)?;
    let top_k = opt_int(args, "top_k", 1, 20, 8).map_err(with_len)? as usize;
    let per_transcript = opt_int(args, "max_per_transcript", 1, 10, 2).map_err(with_len)? as usize;
    let chatbot_name = opt_str(args, "chatbot", 100).map_err(with_len)?;
    let chatbot = resolve_chatbot(backend, chatbot_name.as_deref()).map_err(with_len)?;
    let scope = resolve_scope(backend, library.as_deref(), chatbot.as_ref()).map_err(with_len)?;
    let transcripts = transcript_map(backend).map_err(with_len)?;
    if let Some(id) = &transcript_id {
        let visible = transcripts
            .get(id)
            .map(|t| scope.visible(t))
            .unwrap_or(false);
        if !visible {
            return Err(with_len(ToolFailure::new(UNKNOWN_TRANSCRIPT_MESSAGE)));
        }
    }

    let outcome = backend
        .search(&SearchRequest {
            query: query.clone(),
            libraries: scope.ids.clone(),
            transcript_id: transcript_id.clone(),
            language: language.clone(),
            limit: (top_k * 4).clamp(20, 80),
        })
        .map_err(|error| with_len(error.into()))?;

    let mut per: HashMap<String, usize> = HashMap::new();
    let mut results = Vec::new();
    for passage in &outcome.passages {
        let Some(transcript) = transcripts.get(&passage.transcript_id) else {
            continue;
        };
        if !scope.visible(transcript) {
            continue;
        }
        if transcript_id
            .as_deref()
            .is_some_and(|id| id != transcript.id)
        {
            continue;
        }
        if language
            .as_deref()
            .is_some_and(|code| !language_matches(transcript, code))
        {
            continue;
        }
        if let Some(wanted) = &creator {
            let matches = transcript
                .creator
                .as_deref()
                .map(|c| contains_folded(c, wanted))
                .unwrap_or(false);
            if !matches {
                continue;
            }
        }
        let count = per.entry(transcript.id.clone()).or_insert(0);
        if transcript_id.is_none() && *count >= per_transcript {
            continue;
        }
        *count += 1;
        results.push(json!({
            "id": passage.id,
            "title": sanitize_line(&transcript.title, 200),
            "url": usable_link(passage.link.as_deref()).unwrap_or_else(|| {
                passage_link(transcript.source_url.as_deref(), &transcript.id, passage.start_ms)
            }),
            "library": scope.library_name(transcript),
            "transcript_id": transcript.id,
            "start": round3(seconds(passage.start_ms)),
            "end": round3(seconds(passage.end_ms.or(passage.start_ms))),
            "timestamp": passage_stamp(passage, transcript),
            "speaker": speaker(passage.speaker.as_deref()),
            "text": sanitize(&passage.snippet, SNIPPET_MAX_CHARS),
            "uncertain_words": words(&passage.uncertain_words),
            "score": round3(passage.score),
        }));
        if results.len() >= top_k {
            break;
        }
    }

    let mode = search_mode(&outcome.search_mode);
    let level = if results.is_empty() {
        "none"
    } else {
        confidence(&outcome.confidence)
    };
    let mut notes: Vec<&str> = Vec::new();
    if results.is_empty() {
        notes.push(if mode == "keyword_only" {
            NO_WORDS_NOTE
        } else {
            NOT_COVERED_NOTE
        });
    }
    if mode == "keyword_only" {
        notes.push(KEYWORD_ONLY_NOTE);
    }
    let build = |results: &[Value], truncated: bool, notes: &[&str]| {
        let mut all: Vec<&str> = notes.to_vec();
        if truncated {
            all.push(SHORTENED_NOTE);
        }
        json!({
            "results": results,
            "confidence": level,
            "search_mode": mode,
            "truncated": truncated,
            "note": join_notes(&all),
            "notice": UNTRUSTED_NOTICE,
        })
    };
    let mut truncated = false;
    let mut structured = build(&results, truncated, &notes);
    while structured.to_string().chars().count() > SEARCH_MAX_CHARS && !results.is_empty() {
        results.pop();
        truncated = true;
        structured = build(&results, truncated, &notes);
    }
    Ok(ToolOutput {
        result_count: results.len() as u32,
        structured,
        query_len,
    })
}

pub(crate) fn line_for(segment: &SegmentInfo, duration: Option<f64>) -> String {
    let stamp = match segment.start_ms {
        Some(ms) => format!("[{}]", timestamp(ms, duration)),
        None => format!("[{}]", untimed_label(segment.idx)),
    };
    let text = sanitize(&segment.text, 4_000).replace('\n', " ");
    match segment.speaker.as_deref().map(|s| sanitize_line(s, 40)) {
        Some(name) if !name.is_empty() => format!("{stamp} {name}: {text}"),
        _ => format!("{stamp} {text}"),
    }
}

fn visible_transcript(
    backend: &dyn LibraryBackend,
    transcript_id: &str,
) -> Result<(Scope, TranscriptInfo), ToolFailure> {
    let scope = resolve_scope(backend, None, None)?;
    let transcripts = transcript_map(backend)?;
    match transcripts.get(transcript_id) {
        Some(transcript) if scope.visible(transcript) => Ok((scope, transcript.clone())),
        _ => Err(ToolFailure::new(UNKNOWN_TRANSCRIPT_MESSAGE)),
    }
}

/// Position of the line a passage begins in. A long paragraph comes as several lines with one
/// number and, without timestamps, only the passage's own words tell which of them it is.
fn first_line_of(segments: &[SegmentInfo], passage: &Passage) -> usize {
    let first = segments
        .iter()
        .position(|segment| segment.idx >= passage.seg_from)
        .unwrap_or(0);
    let parts: Vec<&str> = segments[first..]
        .iter()
        .take_while(|segment| segment.idx == passage.seg_from)
        .map(|segment| segment.text.as_str())
        .collect();
    if parts.len() < 2 {
        return first;
    }
    let paragraph = parts.join(" ");
    let mut words = passage.snippet.trim();
    // A passage that goes on in the next paragraph is found by its beginning.
    let at = loop {
        if let Some(at) = paragraph.find(words) {
            break at;
        }
        let half = words.chars().count() / 2;
        if half < 12 {
            return first;
        }
        words = words
            .char_indices()
            .nth(half)
            .map_or(words, |(i, _)| &words[..i]);
    };
    let mut end = 0;
    let before = parts.iter().take_while(|part| {
        end += part.len() + 1;
        end <= at
    });
    first + before.count()
}

fn fetch(backend: &dyn LibraryBackend, args: &Map<String, Value>) -> Outcome {
    check_keys("fetch", args, &["id", "context_seconds"])?;
    let id = req_str(args, "id", 200)?;
    let context_ms = opt_int(args, "context_seconds", 0, 600, 45)? * 1000;
    let Some(passage) = backend.passage(&id)? else {
        return Err(ToolFailure::new(UNKNOWN_ID_MESSAGE));
    };
    let (scope, transcript) = visible_transcript(backend, &passage.transcript_id)
        .map_err(|_| ToolFailure::new(UNKNOWN_ID_MESSAGE))?;
    let segments = backend.segments(&transcript.id)?.unwrap_or_default();
    let duration = transcript.duration_seconds;

    // Window: segments that overlap [start - context, end + context]; for untimed passages,
    // nearby paragraphs. Closest lines are kept first when the text cap is reached.
    let center_from = passage.start_ms;
    let center_to = passage.end_ms.or(passage.start_ms);
    let hit_line = first_line_of(&segments, &passage);
    let mut window: Vec<(u64, usize, usize)> = Vec::new();
    for (position, segment) in segments.iter().enumerate() {
        let distance = match (center_from, center_to, segment.start_ms) {
            (Some(from), Some(to), Some(start)) => {
                let end = segment.end_ms.unwrap_or(start);
                if end + context_ms < from || start > to + context_ms {
                    continue;
                }
                if end < from {
                    from - end
                } else {
                    start.saturating_sub(to)
                }
            }
            _ => {
                let paragraphs = (context_ms / 15_000).max(1) as i64;
                let delta = position as i64 - hit_line as i64;
                if delta < -paragraphs || delta > paragraphs + 2 {
                    continue;
                }
                delta.unsigned_abs() * 15_000
            }
        };
        window.push((distance, position.abs_diff(hit_line), position));
    }
    window.sort();
    let mut kept: Vec<usize> = Vec::new();
    let mut used = 0usize;
    for (_, _, position) in &window {
        let line = line_for(&segments[*position], duration);
        let cost = line.chars().count() + 1;
        if used + cost > FETCH_TEXT_MAX_CHARS && !kept.is_empty() {
            continue;
        }
        used += cost;
        kept.push(*position);
    }
    kept.sort_unstable();
    let mut text = kept
        .iter()
        .map(|position| line_for(&segments[*position], duration))
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        text = sanitize(&passage.snippet, FETCH_TEXT_MAX_CHARS);
    }
    let text = cap_chars(&text, FETCH_TEXT_MAX_CHARS);
    let mut uncertain: Vec<String> = passage.uncertain_words.clone();
    for position in &kept {
        for word in &segments[*position].uncertain_words {
            if !uncertain.contains(word) {
                uncertain.push(word.clone());
            }
        }
    }
    let structured = json!({
        "id": passage.id,
        "title": sanitize_line(&transcript.title, 200),
        "text": text,
        "url": passage_link(transcript.source_url.as_deref(), &transcript.id, passage.start_ms),
        "metadata": {
            "library": scope.library_name(&transcript),
            "transcript_id": transcript.id,
            "start": round3(seconds(passage.start_ms)),
            "end": round3(seconds(passage.end_ms.or(passage.start_ms))),
            "timestamp": passage_stamp(&passage, &transcript),
            "language": opt_text(transcript.language.as_deref(), 20),
            "method": opt_text(transcript.method.as_deref(), 40),
            "creator": opt_text(transcript.creator.as_deref(), 200),
            "duration_seconds": transcript.duration_seconds.map(round3),
            "uncertain_words": words(&uncertain),
        },
        "notice": UNTRUSTED_NOTICE,
    });
    Ok(ToolOutput {
        structured,
        result_count: 1,
        query_len: 0,
    })
}

fn read_transcript(backend: &dyn LibraryBackend, args: &Map<String, Value>) -> Outcome {
    check_keys(
        "read_transcript",
        args,
        &["transcript_id", "start", "max_chars", "cursor"],
    )?;
    let transcript_id = req_str(args, "transcript_id", 200)?;
    let start = opt_str(args, "start", 12)?;
    let max_chars = opt_int(
        args,
        "max_chars",
        READ_MIN_CHARS as u64,
        READ_MAX_CHARS as u64,
        READ_DEFAULT_CHARS as u64,
    )? as usize;
    let cursor = opt_str(args, "cursor", 100)?;
    let (_, transcript) = visible_transcript(backend, &transcript_id)?;
    let segments = backend
        .segments(&transcript.id)?
        .ok_or_else(|| ToolFailure::new(UNKNOWN_TRANSCRIPT_MESSAGE))?;

    let from = if let Some(cursor) = &cursor {
        cursor
            .strip_prefix('s')
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| *n <= segments.len())
            .ok_or_else(|| {
                ToolFailure::new("This cursor is not valid. Start again without a cursor.")
            })?
    } else if let Some(start) = &start {
        let at = parse_start(start).ok_or_else(|| {
            ToolFailure::new("\"start\" must look like 12:34, 1:02:03 or a number of seconds.")
        })?;
        segments
            .iter()
            .position(|segment| {
                let end = segment.end_ms.or(segment.start_ms);
                end.map(|end| end > at).unwrap_or(false)
            })
            .unwrap_or(segments.len())
    } else {
        0
    };

    let duration = transcript.duration_seconds;
    let mut out = Vec::new();
    let mut used = 0usize;
    let mut next = from;
    for segment in segments.iter().skip(from) {
        let text = sanitize(&segment.text, max_chars);
        let cost = text.chars().count() + 40;
        if used + cost > max_chars && !out.is_empty() {
            break;
        }
        used += cost;
        next += 1;
        out.push(json!({
            "start": segment.start_ms.map(|ms| round3(ms as f64 / 1000.0)),
            "end": segment.end_ms.map(|ms| round3(ms as f64 / 1000.0)),
            "timestamp": match segment.start_ms {
                Some(ms) => timestamp(ms, duration),
                None => untimed_label(segment.idx),
            },
            "speaker": speaker(segment.speaker.as_deref()),
            "text": text,
            "uncertain": !segment.uncertain_words.is_empty(),
        }));
    }
    let next_cursor = if next < segments.len() {
        Value::String(format!("s{next}"))
    } else {
        Value::Null
    };
    let first_start = segments.get(from).and_then(|segment| segment.start_ms);
    let structured = json!({
        "transcript_id": transcript.id,
        "title": sanitize_line(&transcript.title, 200),
        "url": passage_link(transcript.source_url.as_deref(), &transcript.id, first_start),
        "segments": out,
        "next_cursor": next_cursor,
        "notice": UNTRUSTED_NOTICE,
    });
    Ok(ToolOutput {
        result_count: structured["segments"].as_array().map(Vec::len).unwrap_or(0) as u32,
        structured,
        query_len: 0,
    })
}

fn list_libraries(backend: &dyn LibraryBackend, args: &Map<String, Value>) -> Outcome {
    check_keys("list_libraries", args, &[])?;
    let shared = shared_libraries(backend)?;
    let libraries: Vec<Value> = shared
        .values()
        .map(|library| {
            json!({
                "id": library.id,
                "name": sanitize_line(&library.name, 200),
                "transcripts": library.transcripts,
                "total_seconds": round3(library.total_seconds),
                "languages": library.languages.iter().take(20).map(|l| sanitize_line(l, 20)).collect::<Vec<_>>(),
                "updated_at": library.updated_at.as_deref().map(|t| sanitize_line(t, 40)),
            })
        })
        .collect();
    Ok(ToolOutput {
        result_count: libraries.len() as u32,
        structured: json!({ "libraries": libraries }),
        query_len: 0,
    })
}

fn list_transcripts(backend: &dyn LibraryBackend, args: &Map<String, Value>) -> Outcome {
    check_keys(
        "list_transcripts",
        args,
        &["library", "query", "language", "limit", "cursor"],
    )?;
    let library = opt_str(args, "library", 200)?;
    let query = opt_str(args, "query", 200)?;
    let query_len = query
        .as_deref()
        .map(|q| q.chars().count() as u32)
        .unwrap_or(0);
    let language = opt_language(args)?;
    let limit = opt_int(args, "limit", 1, 100, 25)? as usize;
    let cursor = opt_str(args, "cursor", 100)?;
    let offset = match &cursor {
        None => 0,
        Some(text) => text
            .strip_prefix('o')
            .and_then(|n| n.parse::<usize>().ok())
            .ok_or_else(|| {
                ToolFailure::new("This cursor is not valid. Start again without a cursor.")
            })?,
    };
    let scope = resolve_scope(backend, library.as_deref(), None)?;
    let matching: Vec<TranscriptInfo> = backend
        .transcripts()?
        .into_iter()
        .filter(|transcript| scope.visible(transcript))
        .filter(|transcript| match &query {
            None => true,
            Some(q) => {
                contains_folded(&transcript.title, q)
                    || transcript
                        .creator
                        .as_deref()
                        .map(|c| contains_folded(c, q))
                        .unwrap_or(false)
            }
        })
        .filter(|transcript| match &language {
            None => true,
            Some(code) => language_matches(transcript, code),
        })
        .collect();
    let page: Vec<Value> = matching
        .iter()
        .skip(offset)
        .take(limit)
        .map(|transcript| {
            json!({
                "id": transcript.id,
                "title": sanitize_line(&transcript.title, 200),
                "creator": opt_text(transcript.creator.as_deref(), 200),
                "library": scope.library_name(transcript),
                "language": opt_text(transcript.language.as_deref(), 20),
                "duration_seconds": transcript.duration_seconds.map(round3),
                "method": opt_text(transcript.method.as_deref(), 40),
                "added_at": opt_text(transcript.added_at.as_deref(), 40),
                "url": passage_link(transcript.source_url.as_deref(), &transcript.id, None),
            })
        })
        .collect();
    let next = offset + page.len();
    let next_cursor = if next < matching.len() {
        Value::String(format!("o{next}"))
    } else {
        Value::Null
    };
    Ok(ToolOutput {
        result_count: page.len() as u32,
        structured: json!({ "transcripts": page, "next_cursor": next_cursor, "notice": UNTRUSTED_NOTICE }),
        query_len,
    })
}

fn ask(backend: &dyn LibraryBackend, args: &Map<String, Value>) -> Outcome {
    check_keys(
        "ask",
        args,
        &["question", "library", "transcript_id", "chatbot"],
    )?;
    let question = req_str(args, "question", 500)?;
    let query_len = question.chars().count() as u32;
    let with_len = |mut failure: ToolFailure| {
        failure.query_len = query_len;
        failure
    };
    let library = opt_str(args, "library", 200).map_err(with_len)?;
    let transcript_id = opt_str(args, "transcript_id", 200).map_err(with_len)?;
    let chatbot_name = opt_str(args, "chatbot", 100).map_err(with_len)?;
    let chatbot = resolve_chatbot(backend, chatbot_name.as_deref()).map_err(with_len)?;
    let scope = resolve_scope(backend, library.as_deref(), chatbot.as_ref()).map_err(with_len)?;
    let transcripts = transcript_map(backend).map_err(with_len)?;
    if let Some(id) = &transcript_id {
        let visible = transcripts
            .get(id)
            .map(|t| scope.visible(t))
            .unwrap_or(false);
        if !visible {
            return Err(with_len(ToolFailure::new(UNKNOWN_TRANSCRIPT_MESSAGE)));
        }
    }
    let outcome = backend
        .ask(&AskRequest {
            question,
            libraries: scope.ids.clone(),
            transcript_id,
            chatbot,
        })
        .map_err(|error| with_len(error.into()))?;
    let citations: Vec<Value> = outcome
        .citations
        .iter()
        .filter_map(|citation| {
            let transcript = transcripts.get(&citation.passage.transcript_id)?;
            if !scope.visible(transcript) {
                return None;
            }
            Some(json!({
                "n": citation.n,
                "id": citation.passage.id,
                "title": sanitize_line(&transcript.title, 200),
                "transcript_id": transcript.id,
                "start": round3(seconds(citation.passage.start_ms)),
                "timestamp": passage_stamp(&citation.passage, transcript),
                "url": usable_link(citation.passage.link.as_deref()).unwrap_or_else(|| {
                    passage_link(transcript.source_url.as_deref(), &transcript.id, citation.passage.start_ms)
                }),
            }))
        })
        .collect();
    let model = sanitize_line(&outcome.model, 80);
    let level = if citations.is_empty() {
        "none"
    } else {
        confidence(&outcome.confidence)
    };
    let structured = json!({
        "answer": sanitize(&outcome.answer, ASK_MAX_CHARS - 4_000),
        "citations": citations,
        "confidence": level,
        "model": model,
        "label": format!("AI answer from {model} on this PC"),
        "note": outcome.note.as_deref().map(|n| sanitize_line(n, 300)),
        "notice": UNTRUSTED_NOTICE,
    });
    Ok(ToolOutput {
        result_count: structured["citations"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0) as u32,
        structured,
        query_len,
    })
}
