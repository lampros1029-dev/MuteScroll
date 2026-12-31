//! Shared desktop types. IPC contract types stay in `api`. Canonical engine types live in `canonical`.

pub mod api;
pub mod backend;
pub mod canonical;
pub mod lang;
pub mod normalizer;
pub mod paths;
pub mod texts;
pub mod versions;

pub use api::{
    AnswerEvent, Chunk, Citation, ClientState, ComponentState, DiagReport, Library, NotImplemented,
    SearchHit, SearchQuery, SearchResponse, Segment, Transcript,
};
pub use backend::{
    models, ChatMessage, ChatModel, ChatRole, Embedder, GenOutcome, GenParams, ModelRegistry,
    Reranker,
};
pub use canonical::{
    CanonicalSegment, CanonicalTranscript, IndexedChunk, IngestReport, RetrieveHit, TimeQuality,
    UncertainSpan,
};
pub use lang::Lang;
pub use normalizer::Normalizer;
pub use versions::{CHUNKER_V, NORMALIZER_V, PROMPT_V};
