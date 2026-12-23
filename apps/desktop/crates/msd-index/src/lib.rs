//! Index: identity, chunking, in-memory store, and SQLite/FTS5 corpus.

pub mod catalog;
pub mod chunk;
pub mod dedup;
pub mod fts;
pub mod identity;
pub mod migrate;
pub mod schema;
pub mod sqlite;
pub mod store;
pub mod vectors;

pub use catalog::{CatalogStore, ChatbotRecord, ConversationRecord, MessageRecord};
pub use chunk::chunk_transcript;
pub use sqlite::{FtsHit, SqliteStore};
pub use store::{MemoryStore, StoredTranscript};
pub use vectors::{document_prompt, encode_text, query_prompt, QuantizedEmbedding};
