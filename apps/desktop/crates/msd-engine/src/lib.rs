//! Engine facade over ingest, index and hybrid retrieval. The public API for other lanes is
//! documented in `crates/msd-engine/API.md`.

pub mod answer;
pub mod backup;
mod cite_hit;
pub mod embed_queue;
pub mod engine;
pub mod eval;
pub mod ingest_queue;
pub mod integrity;
pub mod kinds;
pub mod lib_ops;

pub use embed_queue::{
    set_background_thread_init, EmbedderSource, PauseReason, PauseRequest, RerankerSource,
};
pub use engine::{
    AnswerScope, Engine, EngineOptions, EvalSwitches, PassageWindow, QuestionJob, RerankJob,
    NO_MATCH_NOTE,
};
pub use msd_retrieve::floor::FloorParams;

/// Untitled imports follow the app's UI language (`msd_ingest::merge::set_title_language`).
pub fn set_title_language(language: fn() -> msd_types::Lang) {
    msd_ingest::merge::set_title_language(language);
}
