-- corpus.sqlite schema v1. Applied in one transaction on first open.
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS library(
  id TEXT PRIMARY KEY, name TEXT NOT NULL, name_norm TEXT NOT NULL UNIQUE, description TEXT,
  shared INTEGER NOT NULL DEFAULT 1, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS transcript(
  id TEXT PRIMARY KEY, identity_key TEXT NOT NULL UNIQUE, job_id TEXT, source_url TEXT,
  title TEXT, title_override TEXT, title_norm TEXT, creator TEXT, creator_norm TEXT,
  platform TEXT, content_type TEXT, language TEXT, method TEXT, duration_s REAL,
  source_format TEXT NOT NULL, format_rank INTEGER NOT NULL, content_sha TEXT NOT NULL,
  minhash BLOB NOT NULL, version INTEGER NOT NULL, added_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('indexed','embedding','ready','error')),
  error TEXT, injection_flag INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS library_transcript(
  library_id TEXT NOT NULL REFERENCES library(id) ON DELETE CASCADE,
  transcript_id TEXT NOT NULL REFERENCES transcript(id) ON DELETE CASCADE,
  PRIMARY KEY(library_id, transcript_id));
CREATE TABLE IF NOT EXISTS segment(
  id INTEGER PRIMARY KEY, transcript_id TEXT NOT NULL REFERENCES transcript(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL, start_ms INTEGER, end_ms INTEGER, speaker TEXT, text TEXT NOT NULL,
  uncertain_json TEXT, time_quality TEXT NOT NULL, UNIQUE(transcript_id, idx));
CREATE TABLE IF NOT EXISTS chunk(
  id INTEGER PRIMARY KEY, transcript_id TEXT NOT NULL REFERENCES transcript(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL, seg_from INTEGER NOT NULL, seg_to INTEGER NOT NULL, start_ms INTEGER, end_ms INTEGER,
  speakers TEXT, text TEXT NOT NULL, est_tokens INTEGER NOT NULL, simhash INTEGER NOT NULL,
  has_uncertain INTEGER NOT NULL, injection_flag INTEGER NOT NULL DEFAULT 0,
  public_id TEXT NOT NULL UNIQUE, UNIQUE(transcript_id, ord));
CREATE VIRTUAL TABLE IF NOT EXISTS chunk_fts USING fts5(title, speakers, body, stem, phon,
  content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2', detail=full);
CREATE TABLE IF NOT EXISTS chunk_vec(chunk_id INTEGER PRIMARY KEY REFERENCES chunk(id) ON DELETE CASCADE,
  model_key TEXT NOT NULL, v768 BLOB NOT NULL, s768 REAL NOT NULL, v256 BLOB NOT NULL, s256 REAL NOT NULL);
CREATE TABLE IF NOT EXISTS query_cache(key TEXT PRIMARY KEY, v BLOB NOT NULL, used_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS ingest_log(id INTEGER PRIMARY KEY, at INTEGER, file TEXT, transcript_id TEXT, report_json TEXT);
