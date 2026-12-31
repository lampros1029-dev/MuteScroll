//! IPC contract types. Frozen at the end of Phase 1.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotImplemented {
    pub command: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub id: String,
    pub name: String,
    pub shared: bool,
    // Fields below were added by lane L1 (engine).
    #[serde(default)]
    pub description: Option<String>,
    /// True for "All transcripts" (`lib_all`): every transcript is in it, it cannot be deleted,
    /// and its `shared` flag is the master switch for assistant access.
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub transcript_count: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub id: String,
    pub title: String,
    pub language: Option<String>,
    // Fields below were added by lane L1 (engine).
    #[serde(default)]
    pub creator: Option<String>,
    #[serde(default)]
    pub duration_s: Option<f64>,
    /// Source page link from the export, when it had one.
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub job_id: Option<String>,
    /// `rest_json`, `export_json`, `api_markdown`, `copy_markdown`, `txt`, `docx`, `srt`, `vtt`, `untimed`.
    #[serde(default)]
    pub source_format: String,
    /// `captions`, `captions_auto`, `asr`, or null.
    #[serde(default)]
    pub method: Option<String>,
    /// `indexed` (keyword search works), `embedding`, `ready` (hybrid), `error`.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub segment_count: u64,
    #[serde(default)]
    pub chunk_count: u64,
    /// Unix milliseconds.
    #[serde(default)]
    pub added_at: i64,
    /// User library ids (never the default library).
    #[serde(default)]
    pub libraries: Vec<String>,
    /// Some lines read like instructions to an assistant; they are kept and badged.
    #[serde(default)]
    pub injection_flag: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub idx: u32,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub speaker: Option<String>,
    pub text: String,
    // Fields below were added by lane L1 (engine).
    /// `[12:34]`, or `¶ 3, no timestamp` for untimed imports.
    #[serde(default)]
    pub timestamp: String,
    /// `exact`, `derived`, `interpolated` or `none`.
    #[serde(default)]
    pub time_quality: String,
    /// Words the transcript flags as possibly misheard.
    #[serde(default)]
    pub uncertain_words: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chunk {
    pub public_id: String,
    pub transcript_id: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub query: String,
    /// Library id or name (case- and accent-insensitive).
    pub library: Option<String>,
    // Fields below were added by lane L1 (engine); all optional.
    /// Several libraries (ids or names); combined with `library`.
    #[serde(default)]
    pub libraries: Option<Vec<String>>,
    /// Search inside one transcript only (lifts the per-transcript cap).
    #[serde(default)]
    pub transcript_id: Option<String>,
    /// Creator name: normalized equality, then prefix.
    #[serde(default)]
    pub creator: Option<String>,
    /// ISO 639-1 language of the transcripts to search.
    #[serde(default)]
    pub language: Option<String>,
    /// Results wanted (default 10, at most 50).
    #[serde(default)]
    pub limit: Option<u32>,
    /// Per-transcript cap (default 3; MCP uses 2).
    #[serde(default)]
    pub max_per_transcript: Option<u32>,
    /// Only transcripts an assistant may read (MCP sets this).
    #[serde(default)]
    pub shared_only: bool,
    /// `false` skips the reranker even when one is loaded.
    #[serde(default)]
    pub rerank: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    /// Chunk `public_id` (stable while the text and chunker version are unchanged).
    pub id: String,
    pub transcript_id: String,
    /// `[12:34]`, or `¶ 3, no timestamp`.
    pub timestamp: String,
    /// Query-biased snippet, verbatim from the transcript (at most 1,200 characters).
    pub text: String,
    // Fields below were added by lane L1 (engine).
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub start_ms: Option<u64>,
    #[serde(default)]
    pub end_ms: Option<u64>,
    #[serde(default)]
    pub end_timestamp: String,
    /// `Title @ [12:34]–[13:10]`.
    #[serde(default)]
    pub citation: String,
    /// Source page at that second when the host has a known seek form; otherwise the in-app
    /// reader link (`mutescroll-desktop://open?transcript=…&t=…`).
    #[serde(default)]
    pub link: String,
    /// `source` (opens the source page at that second) or `reader` ("Show line").
    #[serde(default)]
    pub link_kind: String,
    /// In-app reader link, always present.
    #[serde(default)]
    pub open_url: String,
    #[serde(default)]
    pub speakers: Vec<String>,
    #[serde(default)]
    pub language: Option<String>,
    /// Final ranking score (RRF, or rerank when it ran).
    #[serde(default)]
    pub score: f64,
    /// Share of the query's content words found in this passage (0–1).
    #[serde(default)]
    pub term_coverage: f64,
    #[serde(default)]
    pub bm25_rank: Option<u32>,
    #[serde(default)]
    pub dense_rank: Option<u32>,
    #[serde(default)]
    pub dense_cosine: Option<f32>,
    #[serde(default)]
    pub rerank_score: Option<f32>,
    /// Transcripts with a near-identical passage that was collapsed into this one.
    #[serde(default)]
    pub also_in: Vec<String>,
    #[serde(default)]
    pub has_uncertain: bool,
    #[serde(default)]
    pub injection_flag: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchResponse {
    pub results: Vec<SearchHit>,
    /// `high`, `medium`, `low` or `none` ("no confident match").
    pub confidence: String,
    /// `hybrid`, `partial_hybrid` (some vectors pending) or `keyword_only`.
    pub search_mode: String,
    // Fields below were added by lane L1 (engine).
    /// `gpu`, `cpu`, `none` or `fast mode` (reranker failed; RRF order kept).
    #[serde(default)]
    pub rerank_mode: String,
    /// Calibrated answerability (0–1) behind `confidence`.
    #[serde(default)]
    pub answerability: f64,
    /// Plain note for the user or assistant, for example the "no confident match" text.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub took_ms: u64,
    /// True when the keyword search hit its deadline (250 ms, 1.5 s for the first query) and
    /// the results come from the part it had scanned (plan 3.6). Wave 3 EN-engine-retrieval.
    #[serde(default)]
    pub keyword_partial: bool,
    /// True while a new embedding model's vectors are built in the background; `search_mode`
    /// then describes the vectors that answered this search.
    #[serde(default)]
    pub reembedding: bool,
    /// Only with confidence `none`, when `results` is empty: up to 3 closest passages, for people
    /// to judge themselves. Assistants do not get them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closest: Vec<SearchHit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Citation {
    pub transcript_id: String,
    pub timestamp: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnswerEvent {
    pub kind: String,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentState {
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub progress: Option<u8>,
    #[serde(default)]
    pub received: Option<u64>,
    #[serde(default)]
    pub total: Option<u64>,
    // Fields below were added by lane L2 (runtime); all optional for older callers.
    /// Plain name, for example "Answer model · starter".
    #[serde(default)]
    pub name: Option<String>,
    /// One-line purpose shown under the name.
    #[serde(default)]
    pub purpose: Option<String>,
    /// `runtime`, `embed`, `chat`, `rerank` or `search`.
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    /// Model name approved for user surfaces (D11), for example "Qwen3.5-2B".
    #[serde(default)]
    pub model_name: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    /// Download host shown on the row ("huggingface.co", "github.com").
    #[serde(default)]
    pub source_host: Option<String>,
    #[serde(default)]
    pub speed_bps: Option<u64>,
    /// Present only after 5 s of measured throughput.
    #[serde(default)]
    pub eta_secs: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
    /// Folder that holds the file (for "Show in folder").
    #[serde(default)]
    pub folder: Option<String>,
    /// What went wrong, for the UI's own EN/EL text and next step: `offline`, `network`,
    /// `disk_full`, `hash_mismatch`, `installed_damaged`, `source_failed`, `io` or `other`.
    #[serde(default)]
    pub error_kind: Option<String>,
    /// The file's first download address (for "Copy source address").
    #[serde(default)]
    pub url: Option<String>,
    /// Downloading or waiting its turn. A file nobody asked for also says `queued`; there this
    /// is false. Only the lists of rows carry it.
    #[serde(default)]
    pub in_queue: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientState {
    pub id: String,
    pub connected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagReport {
    pub ok: bool,
    pub notes: Vec<String>,
    /// Lane L5: full path of the diagnostics zip `diag_create` wrote (stays on this PC).
    #[serde(default)]
    pub path: Option<String>,
}

// ---- Local answers and summaries (lane L3). Events: `chat://sources`, `chat://status`,
// `chat://delta`, `chat://done`. Every payload carries the `request_id` the UI passed in.

/// One numbered source of a local answer or summary. Text is verbatim from the database.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnswerSource {
    /// 1-based number the answer cites as `[n]`.
    pub n: u32,
    /// Chunk `public_id` of the best hit in this passage (empty for summary parts).
    #[serde(default)]
    pub chunk_id: String,
    pub transcript_id: String,
    pub title: String,
    #[serde(default)]
    pub start_ms: Option<u64>,
    #[serde(default)]
    pub end_ms: Option<u64>,
    /// `[12:34]`, or `¶ 3, no timestamp` for untimed imports.
    pub timestamp: String,
    #[serde(default)]
    pub end_timestamp: String,
    #[serde(default)]
    pub speakers: Vec<String>,
    #[serde(default)]
    pub language: Option<String>,
    /// Verbatim window the model read (hit lines plus neighbouring lines).
    pub text: String,
    /// Verbatim hit lines, shown under the answer as the quoted lines.
    #[serde(default)]
    pub quote: String,
    /// The lines of `quote` that are the best hit's, for when the rest does not fit in a prompt.
    /// Stays inside the app's own process.
    #[serde(skip)]
    pub best_quote: String,
    /// `Title @ [12:34]–[13:10]`.
    #[serde(default)]
    pub citation: String,
    /// Source page at that second, when the export carried a source link with a known seek form.
    #[serde(default)]
    pub source_url: Option<String>,
    /// In-app reader link at that line (`mutescroll-desktop://open?transcript=…&t=…`).
    #[serde(default)]
    pub open_url: String,
    #[serde(default)]
    pub injection_flag: bool,
    #[serde(default)]
    pub has_uncertain: bool,
    /// Words in `text` the transcript flags as possibly misheard (shown with a dotted underline).
    #[serde(default)]
    pub uncertain_words: Vec<String>,
    #[serde(default)]
    pub score: f64,
}

/// A deterministic answer check. Badges are shown next to the answer; they never rewrite it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerBadge {
    /// `missing_source`, `number_not_found`, `number_other_source`, `unsupported`,
    /// `language_mismatch`, `low_confidence`, `stopped`, `timeout`.
    pub kind: String,
    pub detail: String,
    #[serde(default)]
    pub value: Option<String>,
}

/// `chat://sources`: the passages an answer is about to read (sent before the first token).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatSources {
    pub request_id: String,
    pub sources: Vec<AnswerSource>,
    pub confidence: String,
}

/// `chat://status`: queued, reading, slow, or summary progress (`done` of `total` parts).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatStatus {
    pub request_id: String,
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub done: Option<u32>,
    #[serde(default)]
    pub total: Option<u32>,
}

/// `chat://delta`: the next piece of streamed answer text.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatDelta {
    pub request_id: String,
    pub text: String,
}

/// `chat://done`: the finished answer with its sources, checks and AI label.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatDone {
    pub request_id: String,
    /// `answer` or `summary`.
    pub kind: String,
    /// `answered`, `refused`, `stopped`, `timeout`, `no_model`, `pick_transcript`, `empty`, `failed`.
    pub status: String,
    pub text: String,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub chatbot_id: String,
    /// Sources the model read, numbered as cited.
    #[serde(default)]
    pub sources: Vec<AnswerSource>,
    /// Source numbers the answer actually cites, in order of first use.
    #[serde(default)]
    pub cited: Vec<u32>,
    /// Refusals only: up to 3 closest passages, low confidence, never sent to the model.
    #[serde(default)]
    pub closest: Vec<AnswerSource>,
    /// Summary requests that matched several transcripts: the ones to choose from.
    #[serde(default)]
    pub candidates: Vec<Transcript>,
    /// "AI answer from Qwen3.5-2B on this PC" (empty when no model wrote the text).
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub model: Option<String>,
    /// Retrieval confidence: `high`, `medium`, `low` or `none`.
    #[serde(default)]
    pub confidence: String,
    #[serde(default)]
    pub low_confidence: bool,
    #[serde(default)]
    pub badges: Vec<AnswerBadge>,
    /// The language of the answer: a code of a language the app speaks (`en`, `el`, `es`, ...).
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub error: Option<String>,
    // UI conveniences (filled by `ChatDone::finish_fields`): same data, flatter shape.
    /// Same as `text`.
    #[serde(default)]
    pub answer: String,
    /// The cited sources in order of first use (all sources read when none is cited).
    #[serde(default)]
    pub citations: Vec<AnswerSource>,
    #[serde(default)]
    pub refused: bool,
    #[serde(default)]
    pub stopped: bool,
    #[serde(default)]
    pub summary: bool,
    /// Badge details, for a plain list.
    #[serde(default)]
    pub flags: Vec<String>,
}

impl ChatDone {
    /// Fill `answer`, `citations`, `refused`, `stopped`, `summary` and `flags` from the rest.
    pub fn finish_fields(mut self) -> Self {
        self.answer = self.text.clone();
        self.citations = if self.cited.is_empty() {
            self.sources.clone()
        } else {
            self.cited
                .iter()
                .filter_map(|n| self.sources.iter().find(|s| s.n == *n).cloned())
                .collect()
        };
        if self.status == "refused" {
            self.citations.clear();
        }
        self.refused = self.status == "refused";
        self.stopped = self.status == "stopped";
        self.summary = self.kind == "summary";
        self.flags = self.badges.iter().map(|b| b.detail.clone()).collect();
        self
    }
}

// ---------------------------------------------------------------------------------------------
// Lane L2 (runtime): component downloads, hardware probe, runtime status.
// ---------------------------------------------------------------------------------------------

/// Live download progress, emitted as the Tauri event `components://progress`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ComponentProgress {
    pub id: String,
    /// Same keys as [`ComponentState::status`]: queued, downloading, verifying, ready, paused,
    /// waiting, failed.
    pub status: String,
    pub received: u64,
    pub total: u64,
    #[serde(default)]
    pub progress: Option<u8>,
    #[serde(default)]
    pub speed_bps: Option<u64>,
    #[serde(default)]
    pub eta_secs: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
    /// Same keys as [`ComponentState::error_kind`].
    #[serde(default)]
    pub error_kind: Option<String>,
}

/// `components_network` result (group RT, plan 7.6): what the internet connection costs, and
/// whether downloads wait for the person's "Download now".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkState {
    /// `metered`, `unmetered` or `unknown` (unknown never holds a download).
    pub cost: String,
    /// Settings: ask before downloading on a metered connection.
    #[serde(default)]
    pub ask_on_metered: bool,
    /// The person allowed downloads on this metered connection.
    #[serde(default)]
    pub metered_allowed: bool,
    /// A download that starts now waits (`error_kind: "metered"`).
    #[serde(default)]
    pub downloads_wait: bool,
}

/// One graphics adapter from DXGI (never WMI `AdapterRAM`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GpuInfo {
    pub name: String,
    #[serde(default)]
    pub vendor_id: u32,
    #[serde(default)]
    pub device_id: u32,
    #[serde(default)]
    pub dedicated_vram_mb: u64,
    /// DXGI local-memory budget for this process, when IDXGIAdapter3 is available.
    #[serde(default)]
    pub budget_mb: Option<u64>,
    #[serde(default)]
    pub usage_mb: Option<u64>,
    /// Has its own video memory (not an integrated or software adapter).
    #[serde(default)]
    pub discrete: bool,
    #[serde(default)]
    pub software: bool,
    /// Display driver version from DXGI (`a.b.c.d`), when Windows reports it.
    #[serde(default)]
    pub driver_version: Option<String>,
}

/// `system_probe` result. `memory_gb` and `search_ready` are the original fields.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemProbe {
    pub memory_gb: u32,
    pub search_ready: bool,
    #[serde(default)]
    pub ram_total_mb: u64,
    #[serde(default)]
    pub ram_available_mb: u64,
    #[serde(default)]
    pub cpu_name: String,
    #[serde(default)]
    pub physical_cores: u32,
    #[serde(default)]
    pub logical_cpus: u32,
    #[serde(default)]
    pub avx: bool,
    #[serde(default)]
    pub avx2: bool,
    #[serde(default)]
    pub avx512: bool,
    #[serde(default)]
    pub gpus: Vec<GpuInfo>,
    /// `t0` (search only), `t1` (lite), `t2` (standard) or `t3` (GPU).
    #[serde(default)]
    pub tier: String,
    /// Plain reason for the tier, for the hardware card.
    #[serde(default)]
    pub tier_reason: String,
    /// `gpu` or `cpu`: where answers run on this PC.
    #[serde(default)]
    pub chat_device: String,
    /// Free bytes on the drive that holds the components folder.
    #[serde(default)]
    pub free_disk_bytes: Option<u64>,
    /// True when an x64 build runs under emulation (Windows on ARM).
    #[serde(default)]
    pub emulated: bool,
    #[serde(default)]
    pub runtime_ready: bool,
    #[serde(default)]
    pub embed_ready: bool,
    #[serde(default)]
    pub answers_ready: bool,
    /// False when this PC has too little memory for any answer model: search only.
    #[serde(default)]
    pub answers_possible: bool,
}

/// What the runtime is doing right now (from `msd_runtime::status()`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeStatus {
    /// `stopped`, `waiting` (files missing), `starting`, `ready`, `failed`.
    pub embed: String,
    pub chat: String,
    /// `gpu`, `cpu` or `none`.
    #[serde(default)]
    pub chat_device: String,
    #[serde(default)]
    pub chat_model: Option<String>,
    #[serde(default)]
    pub embed_model: Option<String>,
    /// Plain message for the Repair screen when something failed.
    #[serde(default)]
    pub message: Option<String>,
    /// Stable kind of `message`, so the UI writes it in its own language: `low_memory`,
    /// `crashed`, `blocked`, `missing_dll`, `not_installed`, `exited`, `timeout`, `io`,
    /// `downloading`, `damaged` or `other`.
    #[serde(default)]
    pub message_kind: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Lane L1 (engine): import results, passages, transcript reads, engine stats.
// ---------------------------------------------------------------------------------------------

/// Result of importing one file or paste.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportItem {
    /// File name as given (no folders), or `paste`.
    pub file: String,
    /// `imported`, `updated` (same transcript, new text), `upgraded` (richer format of the same
    /// text), `duplicate` (already in the library) or `rejected`.
    pub verdict: String,
    #[serde(default)]
    pub transcript: Option<Transcript>,
    /// Why a file was rejected, in plain words.
    #[serde(default)]
    pub reason: Option<String>,
    /// `rest_json`, `export_json`, `api_markdown`, `copy_markdown`, `txt`, `docx`, `srt`, `vtt`, `untimed`.
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub segments: u64,
    #[serde(default)]
    pub chunks: u64,
    #[serde(default)]
    pub injection_flag: bool,
    /// Stable key for `reason` (wave 3), so the UI can write it in its own language. The list is
    /// `msd_engine::kinds::IMPORT_REASON_KINDS`.
    #[serde(default)]
    pub reason_kind: Option<String>,
    /// An existing transcript that looks like this one (MinHash): ask "Looks like the same
    /// transcript as «title». Merge them?" (`import_merge_duplicate` / `import_keep_both`).
    #[serde(default)]
    pub near_duplicate: Option<NearDuplicate>,
}

/// A transcript already in the library that resembles an imported file (ULTRAPLAN 3.11).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NearDuplicate {
    pub transcript_id: String,
    pub title: String,
    /// Jaccard estimate of the word 5-shingles, 0–1 (0.85 or more).
    pub similarity: f64,
}

/// A small-to-big window of whole segments around one or more hits (about ±45 s).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Passage {
    /// Hit chunk ids this window covers (best first).
    pub ids: Vec<String>,
    pub transcript_id: String,
    pub title: String,
    #[serde(default)]
    pub start_ms: Option<u64>,
    #[serde(default)]
    pub end_ms: Option<u64>,
    pub timestamp: String,
    #[serde(default)]
    pub end_timestamp: String,
    /// `Title @ [12:34]–[13:10]`.
    #[serde(default)]
    pub citation: String,
    /// Seek link or reader link (see [`SearchHit::link`]).
    #[serde(default)]
    pub link: String,
    #[serde(default)]
    pub link_kind: String,
    #[serde(default)]
    pub open_url: String,
    /// The source page link from the export (no seek parameter).
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub speakers: Vec<String>,
    /// Verbatim segments in the window.
    pub segments: Vec<Segment>,
    /// `[mm:ss] Speaker N: text` lines, verbatim.
    pub text: String,
    /// Verbatim lines of the hit chunk(s) only.
    #[serde(default)]
    pub quote: String,
    /// The best hit's lines of `quote` (see [`AnswerSource::best_quote`]).
    #[serde(skip)]
    pub best_quote: String,
    #[serde(default)]
    pub est_tokens: u32,
    #[serde(default)]
    pub has_uncertain: bool,
    #[serde(default)]
    pub injection_flag: bool,
    #[serde(default)]
    pub uncertain_words: Vec<String>,
    #[serde(default)]
    pub score: f64,
}

/// Which part of a transcript to read. Empty means the whole transcript.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadRange {
    #[serde(default)]
    pub from_ms: Option<u64>,
    #[serde(default)]
    pub to_ms: Option<u64>,
    #[serde(default)]
    pub from_idx: Option<u32>,
    #[serde(default)]
    pub to_idx: Option<u32>,
    /// Stop once the text reaches this many characters (MCP uses 8,000).
    #[serde(default)]
    pub max_chars: Option<u32>,
}

/// Transcript text for the reader, MCP `read_transcript` and summaries.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TranscriptText {
    pub transcript: Transcript,
    pub segments: Vec<Segment>,
    /// `[mm:ss] Speaker N: text` lines, verbatim.
    pub text: String,
    /// True when `max_chars` cut the read short; continue from `next_idx`.
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub next_idx: Option<u32>,
}

/// Retrieval result for a local answer: numbered sources plus the confidence decision.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnswerContext {
    pub question: String,
    /// Query actually searched (a short follow-up gets the previous question prepended).
    pub retrieval_query: String,
    /// Numbered 1..n in rank order; text is verbatim.
    pub sources: Vec<AnswerSource>,
    pub confidence: String,
    pub search_mode: String,
    #[serde(default)]
    pub answerability: f64,
    /// True when confidence is `none`: refuse without calling the model.
    #[serde(default)]
    pub refuse: bool,
    /// Up to 3 closest passages for "Show closest passages anyway" (never sent to the model).
    #[serde(default)]
    pub closest: Vec<AnswerSource>,
}

/// Library-wide numbers for Home, Search lab and diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineStats {
    pub transcripts: u64,
    pub segments: u64,
    pub chunks: u64,
    pub libraries: u64,
    /// Chunks with a vector from the current embedding model.
    pub vectors: u64,
    /// Chunks still waiting for a vector.
    pub pending_embeddings: u64,
    #[serde(default)]
    pub embed_model: Option<String>,
    /// `hybrid`, `partial_hybrid` or `keyword_only` for a search right now.
    pub search_mode: String,
    /// `idle`, `waiting_for_model`, `running`, `paused`, `failed`.
    #[serde(default)]
    pub embedding_state: String,
    #[serde(default)]
    pub embedding_error: Option<String>,
    /// `file` or `memory`.
    #[serde(default)]
    pub storage: String,
    /// Why background embedding is paused: `answer`, `safe_mode`, `battery`, `user` (empty when
    /// it runs). Added by wave 3 EN-engine-retrieval.
    #[serde(default)]
    pub pause_reasons: Vec<String>,
    /// True while vectors for a new embedding model are built in the shadow table; search keeps
    /// using the previous vectors meanwhile when the two models share a vector space.
    #[serde(default)]
    pub reembedding: bool,
    /// Shadow re-embed progress: chunks done and in total (0 when not re-embedding).
    #[serde(default)]
    pub reembed_done: u64,
    #[serde(default)]
    pub reembed_total: u64,
}

// ---- App shell, packs, backup (lane L5). Commands: `pack_export`, `backup_create`,
// `backup_restore`, `backup_set_schedule`, `diag_create` (returns `DiagReport` with `path`).
// Event `app://navigate` carries `{ transcript, t }` from a `mutescroll-desktop://open` link.

/// Result of `pack_export`. `cancelled` is true when the folder dialog was closed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PackOutcome {
    #[serde(default)]
    pub cancelled: bool,
    /// Folder the pack was written to.
    #[serde(default)]
    pub folder: Option<String>,
    /// File names inside that folder.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub transcripts: usize,
    #[serde(default)]
    pub words: usize,
    /// `chatgpt_project`, `claude_project`, `gemini`, `notebooklm` or `other`.
    #[serde(default)]
    pub target: String,
}

/// Result of `backup_create`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BackupOutcome {
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub transcripts: usize,
    #[serde(default)]
    pub bytes: u64,
}

/// Result of `backup_restore`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RestoreOutcome {
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub transcripts: usize,
    #[serde(default)]
    pub imported: usize,
    /// Source files in the backup that could not be imported.
    #[serde(default)]
    pub failed: Vec<String>,
    #[serde(default)]
    pub catalog_restored: bool,
    /// Lane L5: user libraries brought back (with their sharing switches and members).
    #[serde(default)]
    pub libraries: usize,
    /// Titles renamed in the app that came back with the backup.
    #[serde(default)]
    pub titles: usize,
}

/// Result of `backup_set_schedule`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BackupScheduleState {
    /// `off`, `weekly` or `monthly`.
    #[serde(default)]
    pub schedule: String,
    #[serde(default)]
    pub folder: Option<String>,
    /// Unix milliseconds of the last successful backup.
    #[serde(default)]
    pub last_at: Option<u64>,
    #[serde(default)]
    pub cancelled: bool,
}

/// `import://progress` (lane L1): one event per file while an import runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportProgress {
    pub done: u32,
    pub total: u32,
    pub file: String,
    /// Same values as [`ImportItem::verdict`].
    pub verdict: String,
}

/// `import_scan_downloads` result (lane L1): MuteScroll export files in Downloads that are not
/// in the library yet. Nothing is imported until the user confirms.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DownloadsScan {
    pub folder: String,
    pub files: Vec<String>,
}
