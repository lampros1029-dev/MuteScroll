//! Engine facade over ingest, index and hybrid retrieval. The public API for other lanes is
//! documented in `crates/msd-engine/API.md`.

pub mod answer;
pub mod backup;
mod cite_hit;
pub mod embed_queue;
pub mod engine;
pub mod ingest_queue;
pub mod lib_ops;

pub use embed_queue::{EmbedderSource, RerankerSource};
pub use engine::{AnswerScope, Engine, EngineOptions, PassageWindow, NO_MATCH_NOTE};
pub use msd_retrieve::floor::FloorParams;
