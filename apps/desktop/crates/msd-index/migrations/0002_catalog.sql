-- catalog.sqlite schema v2. Chats, connections, and component state stay on this PC.
CREATE TABLE IF NOT EXISTS conversation(
  id TEXT PRIMARY KEY,
  chatbot_id TEXT NOT NULL,
  title TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS message(
  id TEXT PRIMARY KEY,
  conversation_id TEXT NOT NULL REFERENCES conversation(id) ON DELETE CASCADE,
  role TEXT NOT NULL,
  text TEXT NOT NULL,
  citations TEXT,
  model TEXT,
  tier TEXT,
  confidence TEXT,
  verifier TEXT,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS connections_log(
  id INTEGER PRIMARY KEY,
  at INTEGER NOT NULL,
  client_name TEXT NOT NULL,
  client_version TEXT,
  tool TEXT NOT NULL,
  result_count INTEGER,
  query_len INTEGER,
  query_text TEXT,
  decision TEXT
);
CREATE TABLE IF NOT EXISTS component_state(
  id TEXT PRIMARY KEY,
  status TEXT NOT NULL,
  progress INTEGER,
  received INTEGER,
  total INTEGER,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS client_journal(
  id INTEGER PRIMARY KEY,
  at INTEGER NOT NULL,
  client_id TEXT NOT NULL,
  action TEXT NOT NULL,
  detail TEXT
);
CREATE INDEX IF NOT EXISTS message_conversation ON message(conversation_id, created_at);
CREATE INDEX IF NOT EXISTS connections_log_at ON connections_log(at);
