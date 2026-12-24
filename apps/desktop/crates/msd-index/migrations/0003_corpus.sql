-- corpus.sqlite schema v3 (wave 3, 24 Dec 2026): a smaller index (plan 3.15: <= 0.6 GB per 100k
-- chunks) and the tables for near-duplicates, the query cache and shadow re-embeds.
-- Rust finishes this step in the same transaction (migrate.rs `finish_v3`): it converts the old
-- f16 vectors to int8, renames chunk_vec_v3 to chunk_vec and fills the MinHash signatures.

-- 1. Vectors: the full L2-normalized vector as int8 with one scale per vector. The 256-d
--    Matryoshka prefix is derived from it when vectors load, so it is no longer stored.
CREATE TABLE chunk_vec_v3(
  chunk_id INTEGER PRIMARY KEY REFERENCES chunk(id) ON DELETE CASCADE,
  model_id TEXT NOT NULL, dim INTEGER NOT NULL, scale REAL NOT NULL, v BLOB NOT NULL);
-- Vectors of a new embedding model, built while the old ones keep serving (plan 3.7).
CREATE TABLE IF NOT EXISTS chunk_vec_shadow(
  chunk_id INTEGER PRIMARY KEY REFERENCES chunk(id) ON DELETE CASCADE,
  model_id TEXT NOT NULL, dim INTEGER NOT NULL, scale REAL NOT NULL, v BLOB NOT NULL);

-- 2. Chunk text: '' when it is exactly its segments joined by one space; readers rebuild it
--    from the segments (sqlite.rs CHUNK_TEXT). Split long segments keep their own text.
UPDATE chunk SET text = '' WHERE text = (
  SELECT group_concat(s.text, ' ' ORDER BY s.idx) FROM segment s
  WHERE s.transcript_id = chunk.transcript_id AND s.idx BETWEEN chunk.seg_from AND chunk.seg_to);

-- 3. Near-duplicate transcripts: LSH bands of the MinHash signature, and the user's decisions.
CREATE TABLE IF NOT EXISTS minhash_band(
  band INTEGER NOT NULL, key INTEGER NOT NULL,
  transcript_id TEXT NOT NULL REFERENCES transcript(id) ON DELETE CASCADE,
  PRIMARY KEY(band, key, transcript_id)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS minhash_band_t ON minhash_band(transcript_id);
CREATE TABLE IF NOT EXISTS near_dup_pair(
  a TEXT NOT NULL, b TEXT NOT NULL, decision TEXT NOT NULL, at INTEGER NOT NULL,
  PRIMARY KEY(a, b)) WITHOUT ROWID;

-- 4. Query cache (plan 3.7): key = sha256(model_key, prompt_v, normalized query) in hex, so no
--    readable query text is stored; v = the query vector as f32. The v1 table was never used.
DROP TABLE IF EXISTS query_cache;
CREATE TABLE query_cache(key TEXT PRIMARY KEY, model_key TEXT NOT NULL, v BLOB NOT NULL,
  used_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS query_cache_used ON query_cache(used_at);
