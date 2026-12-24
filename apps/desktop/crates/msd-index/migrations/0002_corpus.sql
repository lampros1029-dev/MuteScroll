-- corpus.sqlite schema v2. Vectors keyed by chunk with the embedding model id:
-- v256 is the int8 Matryoshka prefix (renormalized), vfull the full L2-normalized vector as f16.
-- The v1 chunk_vec table never held data (vectors lived in memory), so it is replaced.
DROP TABLE IF EXISTS chunk_vec;
CREATE TABLE chunk_vec(
  chunk_id INTEGER PRIMARY KEY REFERENCES chunk(id) ON DELETE CASCADE,
  model_id TEXT NOT NULL, dim INTEGER NOT NULL,
  v256 BLOB NOT NULL, s256 REAL NOT NULL, vfull BLOB NOT NULL);
CREATE INDEX IF NOT EXISTS chunk_vec_model ON chunk_vec(model_id);
CREATE INDEX IF NOT EXISTS chunk_transcript ON chunk(transcript_id);
CREATE INDEX IF NOT EXISTS library_transcript_t ON library_transcript(transcript_id);
CREATE INDEX IF NOT EXISTS transcript_content_sha ON transcript(content_sha);
