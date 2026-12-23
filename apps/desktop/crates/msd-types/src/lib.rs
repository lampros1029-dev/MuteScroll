//! Shared desktop types. IPC contract types stay in `api`. Canonical engine types live in `canonical`.

pub mod api;
pub mod canonical;
pub mod normalizer;
pub mod versions;

pub use canonical::{
    CanonicalSegment, CanonicalTranscript, IndexedChunk, IngestReport, RetrieveHit, TimeQuality,
    UncertainSpan,
};
pub use normalizer::Normalizer;
pub use versions::{CHUNKER_V, NORMALIZER_V, PROMPT_V};
