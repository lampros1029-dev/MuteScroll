//! Index: identity, chunking, SQLite/FTS5 corpus with libraries and vectors, and the catalog.

pub mod catalog;
pub mod chunk;
pub mod dedup;
pub mod fts;
pub mod identity;
pub mod injection;
pub mod migrate;
pub mod schema;
pub mod sqlite;
pub mod store;
pub mod vectors;

pub use catalog::{CatalogStore, ChatbotRecord, ConversationRecord, MessageRecord};
pub use chunk::chunk_transcript;
pub use fts::{query_terms, query_terms_in, QueryTerms};
pub use schema::{DEFAULT_LIBRARY_ID, DEFAULT_LIBRARY_NAME};
pub use sqlite::{
    library_name_norm, query_cache_key, query_cache_key_with, ChunkFilter, ChunkRow, CorpusCounts,
    FtsHit, LibraryRow, NearDuplicateRow, PendingChunk, SqliteStore, TranscriptRow, UpsertOutcome,
    UpsertVerdict, VectorPlan, VectorRow, FTS_DEADLINE, FTS_FIRST_DEADLINE,
};
pub use store::{MemoryStore, StoredTranscript};
pub use vectors::{document_prompt, encode_text, query_prompt, QuantizedEmbedding};
