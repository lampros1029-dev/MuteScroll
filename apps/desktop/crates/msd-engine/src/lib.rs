//! Engine facade over ingest, index, and keyword retrieval.

pub mod answer;
pub mod backup;
mod cite_hit;
pub mod embed_queue;
pub mod engine;
pub mod ingest_queue;
pub mod lib_ops;

pub use engine::Engine;
