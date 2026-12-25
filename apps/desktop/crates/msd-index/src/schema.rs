//! corpus.sqlite layout constants. The SQL lives in `migrations/NNNN_corpus.sql`.

/// Latest corpus schema version (see `migrate::MIGRATIONS`).
pub const SCHEMA_V: u32 = 3;

/// The implicit library every transcript belongs to. It cannot be deleted; its `shared`
/// flag is the master switch for assistant access.
pub const DEFAULT_LIBRARY_ID: &str = "lib_all";
pub const DEFAULT_LIBRARY_NAME: &str = "All transcripts";

/// Kept for callers of the v1 constant; the corpus schema is applied by `migrate`.
pub const CORPUS_SCHEMA: &str = include_str!("../migrations/0001_corpus.sql");
