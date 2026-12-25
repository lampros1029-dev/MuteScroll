//! Canonical transcript types shared by ingest, index, and retrieve.
//! Display text is stored exactly as imported. Numbers are never rewritten.

use serde::{Deserialize, Serialize};

/// How a segment's timestamps were obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeQuality {
    /// Times came from the export itself (JSON, SRT/VTT cue, Markdown/TXT stamp).
    Exact,
    /// Times came from re-merging subtitle cues.
    Derived,
    /// Times were interpolated when a long segment was split.
    Interpolated,
    /// No timestamps. Cited as "¶ N, no timestamp".
    None,
}

impl TimeQuality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Derived => "derived",
            Self::Interpolated => "interpolated",
            Self::None => "none",
        }
    }
}

/// Worker or export flag. Display text is never rewritten from this.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UncertainSpan {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub reason: String,
}

/// One canonical segment. `speaker` is always `Speaker N` or null.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalSegment {
    pub idx: u32,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub speaker: Option<String>,
    pub text: String,
    pub time_quality: TimeQuality,
    pub uncertain: Vec<UncertainSpan>,
}

/// Schema v1 canonical transcript written to `sources\<id>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalTranscript {
    pub schema_v: u32,
    pub title: String,
    pub creator: Option<String>,
    pub language: Option<String>,
    pub method: Option<String>,
    pub source_url: Option<String>,
    pub job_id: Option<String>,
    pub platform: Option<String>,
    pub content_type: Option<String>,
    pub duration_s: Option<f64>,
    pub source_format: String,
    pub format_rank: u8,
    pub segments: Vec<CanonicalSegment>,
    pub uncertain_spans: Vec<UncertainSpan>,
}

impl CanonicalTranscript {
    pub fn joined_text(&self) -> String {
        self.segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Per-file ingest QA report (stored later in `ingest_log`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestReport {
    pub format: String,
    pub format_rank: u8,
    pub segments: usize,
    pub duration_s: Option<f64>,
    pub dropped_empty: usize,
    pub repaired_timestamps: usize,
    pub rejected: Option<String>,
    pub language: Option<String>,
    pub injection_flag: bool,
    pub injection_passages: Vec<String>,
    pub chunk_count: usize,
    pub chunk_p95_est_tokens: u32,
    pub chunk_max_est_tokens: u32,
}

/// One retrieval chunk produced by `CHUNKER_V = 1`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexedChunk {
    pub public_id: String,
    pub transcript_id: String,
    pub ord: u32,
    pub seg_from: u32,
    pub seg_to: u32,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub speakers: Vec<String>,
    pub text: String,
    pub est_tokens: u32,
    pub simhash: u64,
    pub has_uncertain: bool,
    pub injection_flag: bool,
}

/// One BM25 / keyword hit with a citation-ready snippet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrieveHit {
    pub public_id: String,
    pub transcript_id: String,
    pub title: String,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub timestamp: String,
    pub citation: String,
    pub snippet: String,
    pub text: String,
    pub score: f64,
    pub term_coverage: f64,
    pub speakers: Vec<String>,
}
