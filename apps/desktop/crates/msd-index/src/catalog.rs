//! catalog.sqlite: settings and chat profiles. Source of truth for app state.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

const CATALOG_SCHEMA: &str = include_str!("../migrations/0001_catalog.sql");
const CATALOG_SCHEMA_V2: &str = include_str!("../migrations/0002_catalog.sql");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatbotRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub voice: String,
    pub instructions: String,
    pub language: String,
    pub length: String,
    pub strictness: String,
    pub starters: Vec<String>,
}

impl ChatbotRecord {
    pub fn default_profile() -> Self {
        Self {
            id: "ask-my-transcripts".into(),
            name: "Ask my transcripts".into(),
            description: "Answers from the transcripts on this PC.".into(),
            voice: "neutral".into(),
            instructions: String::new(),
            language: "auto".into(),
            length: "normal".into(),
            strictness: "balanced".into(),
            starters: vec![
                "Where was it said?".into(),
                "What did they say about pricing?".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationRecord {
    pub id: String,
    pub chatbot_id: String,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageRecord {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub text: String,
    pub citations: String,
    pub model: String,
    pub tier: String,
    pub confidence: String,
    pub verifier: String,
    pub created_at: i64,
}

#[derive(Debug)]
pub struct CatalogStore {
    conn: Connection,
    path: PathBuf,
}

impl CatalogStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let conn = Connection::open(&path).map_err(|err| err.to_string())?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|err| err.to_string())?;
        // As in the corpus. SQLite's default flushes the disk on every save, and on a hard disk
        // that was loading a model one such flush took 11.5 s (25 Dec measurement): a question
        // is saved just when its answer model loads. After a power cut the last few saves may be
        // missing; the file stays intact.
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|err| err.to_string())?;
        Self::init(conn, path)
    }

    /// A private in-memory catalog (tests and `Engine::new`); nothing touches the disk.
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|err| err.to_string())?;
        Self::init(conn, PathBuf::from(":memory:"))
    }

    fn init(conn: Connection, path: PathBuf) -> Result<Self, String> {
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|err| err.to_string())?;
        conn.execute_batch(CATALOG_SCHEMA)
            .map_err(|err| err.to_string())?;
        conn.execute_batch(CATALOG_SCHEMA_V2)
            .map_err(|err| err.to_string())?;
        conn.execute(
            "INSERT INTO meta(key, value) VALUES ('schema_v', '2')
             ON CONFLICT(key) DO UPDATE SET value = '2'",
            [],
        )
        .map_err(|err| err.to_string())?;
        let store = Self { conn, path };
        store.ensure_default_chatbot()?;
        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load_chatbot(&self) -> Result<ChatbotRecord, String> {
        self.conn
            .query_row(
                "SELECT id, name, description, voice_preset, instructions, answer_language,
                        answer_length, strictness, starter_questions
                 FROM chatbot ORDER BY updated_at DESC LIMIT 1",
                [],
                chatbot_from_row,
            )
            .optional()
            .map_err(|err| err.to_string())?
            .ok_or_else(|| "Chat profile is missing.".to_string())
    }

    pub fn list_chatbots(&self) -> Result<Vec<ChatbotRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, name, description, voice_preset, instructions, answer_language,
                        answer_length, strictness, starter_questions
                 FROM chatbot ORDER BY updated_at DESC",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map([], chatbot_from_row)
            .map_err(|err| err.to_string())?;
        let mut bots = Vec::new();
        for row in rows {
            bots.push(row.map_err(|err| err.to_string())?);
        }
        Ok(bots)
    }

    pub fn save_chatbot(&self, bot: &ChatbotRecord) -> Result<(), String> {
        let now = now_ms();
        let starters = serde_json::to_string(&bot.starters).map_err(|err| err.to_string())?;
        let instructions: String = bot.instructions.chars().take(600).collect();
        self.conn
            .execute(
                "INSERT INTO chatbot(
                    id, name, description, library_ids, voice_preset, instructions,
                    answer_language, answer_length, strictness, starter_questions,
                    created_at, updated_at)
                 VALUES (?1, ?2, ?3, '[]', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
                 ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    description = excluded.description,
                    voice_preset = excluded.voice_preset,
                    instructions = excluded.instructions,
                    answer_language = excluded.answer_language,
                    answer_length = excluded.answer_length,
                    strictness = excluded.strictness,
                    starter_questions = excluded.starter_questions,
                    updated_at = excluded.updated_at",
                params![
                    bot.id,
                    bot.name,
                    bot.description,
                    bot.voice,
                    instructions,
                    bot.language,
                    bot.length,
                    bot.strictness,
                    starters,
                    now
                ],
            )
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    pub fn reset_chatbot(&self) -> Result<ChatbotRecord, String> {
        let bot = ChatbotRecord::default_profile();
        self.save_chatbot(&bot)?;
        Ok(bot)
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    pub fn start_conversation(
        &self,
        chatbot_id: &str,
        title: &str,
    ) -> Result<ConversationRecord, String> {
        let now = now_ms();
        let id = format!("cv_{now}_{}", next_seq());
        let title = if title.trim().is_empty() {
            "Ask my transcripts".to_string()
        } else {
            title.chars().take(80).collect()
        };
        self.conn
            .execute(
                "INSERT INTO conversation(id, chatbot_id, title, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![id, chatbot_id, title, now],
            )
            .map_err(|err| err.to_string())?;
        Ok(ConversationRecord {
            id,
            chatbot_id: chatbot_id.to_string(),
            title,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn list_conversations(&self) -> Result<Vec<ConversationRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, chatbot_id, title, created_at, updated_at
                 FROM conversation ORDER BY updated_at DESC",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ConversationRecord {
                    id: row.get(0)?,
                    chatbot_id: row.get(1)?,
                    title: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn latest_conversation(&self) -> Result<Option<ConversationRecord>, String> {
        Ok(self.list_conversations()?.into_iter().next())
    }

    pub fn add_message(&self, message: &MessageRecord) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO message(
                    id, conversation_id, role, text, citations, model, tier, confidence, verifier, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    message.id,
                    message.conversation_id,
                    message.role,
                    message.text,
                    message.citations,
                    message.model,
                    message.tier,
                    message.confidence,
                    message.verifier,
                    message.created_at
                ],
            )
            .map_err(|err| err.to_string())?;
        self.conn
            .execute(
                "UPDATE conversation SET updated_at = ?1 WHERE id = ?2",
                params![message.created_at, message.conversation_id],
            )
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    pub fn messages_for(&self, conversation_id: &str) -> Result<Vec<MessageRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, conversation_id, role, text, citations, model, tier, confidence, verifier, created_at
                 FROM message WHERE conversation_id = ?1 ORDER BY created_at ASC",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![conversation_id], |row| {
                Ok(MessageRecord {
                    id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    role: row.get(2)?,
                    text: row.get(3)?,
                    citations: row
                        .get::<_, Option<String>>(4)?
                        .unwrap_or_else(|| "[]".into()),
                    model: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    tier: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                    confidence: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    verifier: row.get::<_, Option<String>>(8)?.unwrap_or_default(),
                    created_at: row.get(9)?,
                })
            })
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn delete_conversation(&self, conversation_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM message WHERE conversation_id = ?1",
                params![conversation_id],
            )
            .map_err(|err| err.to_string())?;
        self.conn
            .execute(
                "DELETE FROM conversation WHERE id = ?1",
                params![conversation_id],
            )
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    pub fn clear_conversations(&self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM message", [])
            .map_err(|err| err.to_string())?;
        self.conn
            .execute("DELETE FROM conversation", [])
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    pub fn append_connection(
        &self,
        client_name: &str,
        tool: &str,
        result_count: i64,
        query_len: i64,
        decision: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO connections_log(at, client_name, client_version, tool, result_count, query_len, query_text, decision)
                 VALUES (?1, ?2, NULL, ?3, ?4, ?5, NULL, ?6)",
                params![now_ms(), client_name, tool, result_count, query_len, decision],
            )
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    pub fn list_connections(&self) -> Result<Vec<(String, bool)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT client_name, decision FROM connections_log ORDER BY at DESC LIMIT 50")
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                let name: String = row.get(0)?;
                let decision: Option<String> = row.get(1)?;
                Ok((name, decision.as_deref() == Some("allow")))
            })
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn clear_connections(&self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM connections_log", [])
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    pub fn create_conversation(
        &self,
        chatbot_id: &str,
        title: &str,
    ) -> Result<ConversationRecord, String> {
        self.start_conversation(chatbot_id, title)
    }

    pub fn append_message(
        &self,
        conversation_id: &str,
        role: &str,
        text: &str,
        citations: &str,
        model: &str,
        confidence: &str,
    ) -> Result<MessageRecord, String> {
        let message = MessageRecord {
            id: format!("msg-{}-{}-{}", now_ms(), role, next_seq()),
            conversation_id: conversation_id.to_string(),
            role: role.to_string(),
            text: text.to_string(),
            citations: citations.to_string(),
            model: model.to_string(),
            tier: "starter".into(),
            confidence: confidence.to_string(),
            verifier: "{}".into(),
            created_at: now_ms(),
        };
        self.add_message(&message)?;
        Ok(message)
    }

    pub fn messages(&self, conversation_id: &str) -> Result<Vec<MessageRecord>, String> {
        self.messages_for(conversation_id)
    }

    fn ensure_default_chatbot(&self) -> Result<(), String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM chatbot", [], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        if count == 0 {
            self.save_chatbot(&ChatbotRecord::default_profile())?;
        }
        Ok(())
    }
}

fn chatbot_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatbotRecord> {
    let starters_raw: String = row
        .get::<_, Option<String>>(8)?
        .unwrap_or_else(|| "[]".into());
    Ok(ChatbotRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
        voice: row
            .get::<_, Option<String>>(3)?
            .unwrap_or_else(|| "neutral".into()),
        instructions: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        language: row
            .get::<_, Option<String>>(5)?
            .unwrap_or_else(|| "auto".into()),
        length: row
            .get::<_, Option<String>>(6)?
            .unwrap_or_else(|| "normal".into()),
        strictness: row
            .get::<_, Option<String>>(7)?
            .unwrap_or_else(|| "balanced".into()),
        starters: serde_json::from_str(&starters_raw).unwrap_or_default(),
    })
}

/// Process-wide counter so ids created in the same millisecond never collide.
fn next_seq() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_chat_profile() {
        let dir = std::env::temp_dir().join(format!("msd-catalog-{}", now_ms()));
        let path = dir.join("catalog.sqlite");
        let store = CatalogStore::open(&path).unwrap();
        let mut bot = store.load_chatbot().unwrap();
        bot.name = "Desk notes".into();
        bot.instructions = "Keep answers short.".into();
        store.save_chatbot(&bot).unwrap();
        let reopened = CatalogStore::open(&path).unwrap();
        let loaded = reopened.load_chatbot().unwrap();
        assert_eq!(loaded.name, "Desk notes");
        assert_eq!(loaded.instructions, "Keep answers short.");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn persists_conversation_messages() {
        let dir = std::env::temp_dir().join(format!("msd-chat-{}", now_ms()));
        let path = dir.join("catalog.sqlite");
        let store = CatalogStore::open(&path).unwrap();
        let conversation = store
            .start_conversation("ask-my-transcripts", "Where was it said?")
            .unwrap();
        store
            .add_message(&MessageRecord {
                id: "m1".into(),
                conversation_id: conversation.id.clone(),
                role: "user".into(),
                text: "Where was it said?".into(),
                citations: "[]".into(),
                model: String::new(),
                tier: String::new(),
                confidence: String::new(),
                verifier: String::new(),
                created_at: now_ms(),
            })
            .unwrap();
        let reopened = CatalogStore::open(&path).unwrap();
        let messages = reopened.messages_for(&conversation.id).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "Where was it said?");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn persists_chat_messages() {
        let dir = std::env::temp_dir().join(format!("msd-catalog-chat-{}", now_ms()));
        let path = dir.join("catalog.sqlite");
        let store = CatalogStore::open(&path).unwrap();
        let bot = store.load_chatbot().unwrap();
        let chat = store
            .create_conversation(&bot.id, "Where was it said?")
            .unwrap();
        store
            .append_message(
                &chat.id,
                "user",
                "Where was it said?",
                "[]",
                "starter",
                "medium",
            )
            .unwrap();
        store
            .append_message(
                &chat.id,
                "assistant",
                "Every answer shows where it was said.",
                r#"[{"timestamp":"18:02"}]"#,
                "starter",
                "medium",
            )
            .unwrap();
        let reopened = CatalogStore::open(&path).unwrap();
        let listed = reopened.list_conversations().unwrap();
        assert_eq!(listed.len(), 1);
        let messages = reopened.messages(&listed[0].id).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].text, "Every answer shows where it was said.");
        reopened.delete_conversation(&listed[0].id).unwrap();
        assert!(reopened.list_conversations().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
