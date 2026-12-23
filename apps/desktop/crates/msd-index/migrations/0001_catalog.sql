-- catalog.sqlite schema v1. Settings and chat profiles stay on this PC.
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS chatbot(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  description TEXT,
  library_ids TEXT NOT NULL DEFAULT '[]',
  voice_preset TEXT,
  instructions TEXT,
  answer_language TEXT,
  answer_length TEXT,
  strictness TEXT,
  starter_questions TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
