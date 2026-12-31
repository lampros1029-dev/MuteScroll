//! What the MCP tools need from the app. The app implements [`LibraryBackend`] over the
//! retrieval engine (see `engine_backend`); tests use fakes. The MCP layer enforces sharing,
//! scopes, caps and sanitizing on top of whatever the backend returns, so a backend bug can
//! never expose an unshared library.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryInfo {
    pub id: String,
    pub name: String,
    /// Shared with assistants. Unshared libraries are invisible to every tool.
    pub shared: bool,
    pub transcripts: usize,
    pub total_seconds: f64,
    pub languages: Vec<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TranscriptInfo {
    pub id: String,
    pub title: String,
    pub creator: Option<String>,
    /// Library ids this transcript belongs to.
    pub libraries: Vec<String>,
    pub language: Option<String>,
    pub duration_seconds: Option<f64>,
    pub method: Option<String>,
    pub added_at: Option<String>,
    /// Public source link, when the export carried one.
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SegmentInfo {
    /// Paragraph index (used for untimed citations). The parts of a long paragraph share it.
    pub idx: u32,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub speaker: Option<String>,
    pub text: String,
    pub uncertain_words: Vec<String>,
}

/// One retrieved passage (a chunk), ranked by the engine.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Passage {
    pub id: String,
    pub transcript_id: String,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    /// First paragraph index, for untimed citations.
    pub seg_from: u32,
    pub speaker: Option<String>,
    /// Short query-biased excerpt shown in search results.
    pub snippet: String,
    pub uncertain_words: Vec<String>,
    pub score: f64,
    /// Link the engine computed for this moment (seek link or in-app reader link), if any.
    #[serde(default)]
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchRequest {
    pub query: String,
    /// Library ids in scope (already limited to shared libraries).
    pub libraries: Vec<String>,
    pub transcript_id: Option<String>,
    pub language: Option<String>,
    /// How many passages to return at most (the MCP layer asks for extra to filter).
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchOutcome {
    pub passages: Vec<Passage>,
    /// "high" | "medium" | "low" | "none"
    pub confidence: String,
    /// "hybrid" | "partial_hybrid" | "keyword_only"
    pub search_mode: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChatbotInfo {
    pub id: String,
    pub name: String,
    /// Library ids, or `None` for every shared library.
    pub libraries: Option<Vec<String>>,
    /// User-authored style notes (never override grounding).
    pub instructions: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AskRequest {
    pub question: String,
    pub libraries: Vec<String>,
    pub transcript_id: Option<String>,
    pub chatbot: Option<ChatbotInfo>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AskCitation {
    pub n: u32,
    pub passage: Passage,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AskOutcome {
    pub answer: String,
    pub citations: Vec<AskCitation>,
    pub confidence: String,
    pub model: String,
    pub note: Option<String>,
}

/// Errors a backend can report. Every variant becomes an `isError` tool result.
#[derive(Debug, Clone, PartialEq)]
pub enum BackendError {
    /// The answer model is not ready (still downloading or not started).
    ModelUnavailable,
    /// This PC has too little memory for any answer model.
    AnswersNotPossible,
    /// The library is busy or failed to open; the message is shown to the user.
    Unavailable(String),
}

impl BackendError {
    pub fn message(&self) -> String {
        match self {
            Self::ModelUnavailable => "The answer model in MuteScroll Desktop is not ready yet (it may still be downloading). Use search for passages until it finishes.".to_string(),
            Self::AnswersNotPossible => "This PC has too little memory for the answer model, so MuteScroll Desktop only searches here. Use search, and answer from the passages it returns.".to_string(),
            Self::Unavailable(reason) => reason.clone(),
        }
    }
}

/// Read-only view of the user's libraries. Calls may block (database, model); the server
/// runs them on blocking threads with a deadline.
pub trait LibraryBackend: Send + Sync + 'static {
    fn libraries(&self) -> Result<Vec<LibraryInfo>, BackendError>;
    fn transcripts(&self) -> Result<Vec<TranscriptInfo>, BackendError>;
    fn search(&self, request: &SearchRequest) -> Result<SearchOutcome, BackendError>;
    /// The passage with this id, or `None` when the id is stale.
    fn passage(&self, id: &str) -> Result<Option<Passage>, BackendError>;
    /// Segments of a transcript in order, or `None` when it does not exist.
    fn segments(&self, transcript_id: &str) -> Result<Option<Vec<SegmentInfo>>, BackendError>;
    /// A chatbot by id or name (case-insensitive), or `None`.
    fn chatbot(&self, id_or_name: &str) -> Result<Option<ChatbotInfo>, BackendError>;
    /// Writes a local answer with the model on this PC.
    fn ask(&self, request: &AskRequest) -> Result<AskOutcome, BackendError>;
}
