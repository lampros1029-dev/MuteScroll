//! Integrator-owned Engine facade: ingest files, index chunks, BM25/FTS5 search.

use std::path::{Path, PathBuf};

use msd_index::{
    document_prompt, encode_text, query_prompt, CatalogStore, ChatbotRecord, ConversationRecord,
    MemoryStore, MessageRecord, QuantizedEmbedding, SqliteStore,
};
use msd_ingest::ingest_bytes;
use msd_retrieve::dense::{dense_search, DenseHit};
use msd_retrieve::{confidence_for, rrf_fuse, search_bm25, Bm25Doc};
use msd_types::api::{SearchHit, SearchResponse};
use msd_types::{CanonicalSegment, IndexedChunk, IngestReport, RetrieveHit};

use crate::cite_hit::hit_from_parts;

enum Backend {
    Memory(MemoryStore),
    Sqlite(SqliteStore),
}

pub struct Engine {
    backend: Backend,
    sources_dir: Option<PathBuf>,
    vectors: Vec<(String, QuantizedEmbedding)>,
    catalog: Option<CatalogStore>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        let catalog = default_data_root().and_then(|root| {
            let _ = std::fs::create_dir_all(&root);
            CatalogStore::open(root.join("catalog.sqlite")).ok()
        });
        Self {
            backend: Backend::Memory(MemoryStore::new()),
            sources_dir: None,
            vectors: Vec::new(),
            catalog,
        }
    }

    pub fn open(data_root: impl AsRef<Path>) -> Result<Self, String> {
        let data_root = data_root.as_ref();
        std::fs::create_dir_all(data_root.join("sources")).map_err(|err| err.to_string())?;
        let store = SqliteStore::open(data_root.join("corpus.sqlite"))?;
        let catalog = CatalogStore::open(data_root.join("catalog.sqlite"))?;
        let mut engine = Self {
            backend: Backend::Sqlite(store),
            sources_dir: Some(data_root.join("sources")),
            vectors: Vec::new(),
            catalog: Some(catalog),
        };
        engine.reembed_all();
        Ok(engine)
    }

    pub fn catalog(&self) -> Option<&CatalogStore> {
        self.catalog.as_ref()
    }

    pub fn sources_dir(&self) -> Option<&Path> {
        self.sources_dir.as_deref()
    }

    pub fn stored_transcripts(&self) -> Vec<msd_types::CanonicalTranscript> {
        match &self.backend {
            Backend::Memory(store) => store
                .list()
                .into_iter()
                .map(|stored| stored.transcript.clone())
                .collect(),
            Backend::Sqlite(store) => store
                .list()
                .unwrap_or_default()
                .into_iter()
                .map(|stored| stored.transcript)
                .collect(),
        }
    }

    pub fn load_chatbot(&self) -> Result<ChatbotRecord, String> {
        self.catalog
            .as_ref()
            .ok_or_else(|| "Chat profile is missing.".to_string())?
            .load_chatbot()
    }

    pub fn save_chatbot(&self, bot: &ChatbotRecord) -> Result<(), String> {
        self.catalog
            .as_ref()
            .ok_or_else(|| "Chat profile is missing.".to_string())?
            .save_chatbot(bot)
    }

    pub fn list_conversations(&self) -> Result<Vec<ConversationRecord>, String> {
        match &self.catalog {
            Some(catalog) => catalog.list_conversations(),
            None => Ok(Vec::new()),
        }
    }

    pub fn record_turn(
        &self,
        question: &str,
        answer: &str,
        citations: &str,
        confidence: &str,
    ) -> Result<ConversationRecord, String> {
        let catalog = self
            .catalog
            .as_ref()
            .ok_or_else(|| "Chats stay on this PC after the library opens.".to_string())?;
        let bot = catalog.load_chatbot()?;
        let chat = catalog.create_conversation(&bot.id, question)?;
        catalog.append_message(&chat.id, "user", question, "[]", "starter", confidence)?;
        catalog.append_message(
            &chat.id,
            "assistant",
            answer,
            citations,
            "starter",
            confidence,
        )?;
        Ok(chat)
    }

    pub fn conversation_messages(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<MessageRecord>, String> {
        match &self.catalog {
            Some(catalog) => catalog.messages(conversation_id),
            None => Ok(Vec::new()),
        }
    }

    pub fn delete_conversation(&self, conversation_id: &str) -> Result<(), String> {
        match &self.catalog {
            Some(catalog) => catalog.delete_conversation(conversation_id),
            None => Ok(()),
        }
    }

    fn reembed_all(&mut self) {
        let items: Vec<(String, Vec<IndexedChunk>)> = match &self.backend {
            Backend::Memory(store) => store
                .list()
                .into_iter()
                .map(|stored| (stored.transcript.title.clone(), stored.chunks.clone()))
                .collect(),
            Backend::Sqlite(store) => store
                .list()
                .unwrap_or_default()
                .into_iter()
                .map(|stored| (stored.transcript.title.clone(), stored.chunks.clone()))
                .collect(),
        };
        for (title, chunks) in items {
            self.embed_chunks(&chunks, &title);
        }
    }

    pub fn import_bytes(&mut self, file_name: &str, bytes: &[u8]) -> Result<IngestReport, String> {
        let outcome = ingest_bytes(file_name, bytes)?;
        let stored = match &mut self.backend {
            Backend::Memory(store) => store.upsert(outcome.transcript),
            Backend::Sqlite(store) => store.upsert(outcome.transcript)?,
        };
        if let Some(dir) = &self.sources_dir {
            let json =
                serde_json::to_vec_pretty(&stored.transcript).map_err(|err| err.to_string())?;
            std::fs::write(dir.join(format!("{}.json", stored.id)), json)
                .map_err(|err| err.to_string())?;
        }
        self.embed_chunks(&stored.chunks, stored.transcript.title.as_str());
        let mut report = outcome.report;
        report.chunk_count = stored.chunks.len();
        if let Some(max) = stored.chunks.iter().map(|chunk| chunk.est_tokens).max() {
            report.chunk_max_est_tokens = max;
        }
        report.chunk_p95_est_tokens = p95_tokens(
            &stored
                .chunks
                .iter()
                .map(|c| c.est_tokens)
                .collect::<Vec<_>>(),
        );
        if report.chunk_max_est_tokens > 400 {
            return Err("A chunk exceeded the 400-token cap.".to_string());
        }
        Ok(report)
    }

    pub fn search(&self, query: &str) -> SearchResponse {
        let hits = self.search_hits(query, 20);
        let top_coverage = hits.first().map(|hit| hit.term_coverage).unwrap_or(0.0);
        SearchResponse {
            results: hits
                .iter()
                .map(|hit| SearchHit {
                    id: hit.public_id.clone(),
                    transcript_id: hit.transcript_id.clone(),
                    timestamp: hit.timestamp.clone(),
                    text: hit.snippet.clone(),
                })
                .collect(),
            confidence: confidence_for(hits.len(), top_coverage).to_string(),
            search_mode: self.search_mode().to_string(),
        }
    }

    pub fn search_hits(&self, query: &str, limit: usize) -> Vec<RetrieveHit> {
        let keyword = self.keyword_hits(query, limit);
        if self.vectors.is_empty() {
            return keyword;
        }
        let dense = self.dense_hits(query, limit);
        rrf_fuse(&keyword, &dense, 60.0)
            .into_iter()
            .take(limit)
            .collect()
    }

    fn keyword_hits(&self, query: &str, limit: usize) -> Vec<RetrieveHit> {
        match &self.backend {
            Backend::Memory(store) => {
                let docs: Vec<Bm25Doc> = store
                    .list()
                    .into_iter()
                    .flat_map(|stored| {
                        stored.chunks.iter().cloned().map(|chunk| Bm25Doc {
                            title: stored.transcript.title.clone(),
                            duration_s: stored.transcript.duration_s.unwrap_or(0.0),
                            language: stored.transcript.language.clone(),
                            chunk,
                        })
                    })
                    .collect();
                search_bm25(&docs, query, limit)
            }
            Backend::Sqlite(store) => store
                .search_fts(query, limit)
                .unwrap_or_default()
                .into_iter()
                .map(|hit| {
                    hit_from_parts(
                        &hit.public_id,
                        &hit.transcript_id,
                        &hit.title,
                        hit.start_ms,
                        hit.end_ms,
                        hit.seg_from,
                        hit.duration_s,
                        &hit.text,
                        query,
                        hit.language.as_deref(),
                        hit.score,
                        &hit.speakers,
                    )
                })
                .collect(),
        }
    }

    fn dense_hits(&self, query: &str, limit: usize) -> Vec<RetrieveHit> {
        let encoded = encode_text(&query_prompt(query));
        let store: Vec<(String, Vec<i8>)> = self
            .vectors
            .iter()
            .map(|(id, embedding)| (id.clone(), embedding.v256.clone()))
            .collect();
        dense_search(&encoded.v256, &store, limit)
            .into_iter()
            .filter_map(|hit: DenseHit| {
                let chunk = self.fetch_chunk(&hit.public_id)?;
                Some(hit_from_parts(
                    &chunk.public_id,
                    &chunk.transcript_id,
                    &self.title_for(&chunk.transcript_id),
                    chunk.start_ms,
                    chunk.end_ms,
                    chunk.seg_from,
                    0.0,
                    &chunk.text,
                    query,
                    None,
                    hit.score as f64,
                    &chunk.speakers,
                ))
            })
            .collect()
    }

    fn embed_chunks(&mut self, chunks: &[IndexedChunk], title: &str) {
        for chunk in chunks {
            let encoded = encode_text(&document_prompt(Some(title), &chunk.text));
            if let Some(existing) = self
                .vectors
                .iter_mut()
                .find(|(id, _)| id == &chunk.public_id)
            {
                existing.1 = encoded;
            } else {
                self.vectors.push((chunk.public_id.clone(), encoded));
            }
        }
    }

    fn search_mode(&self) -> &'static str {
        if self.vectors.is_empty() {
            "keyword_only"
        } else {
            "hybrid"
        }
    }

    fn title_for(&self, transcript_id: &str) -> String {
        self.list_transcripts()
            .into_iter()
            .find(|item| item.0 == transcript_id)
            .map(|item| item.1)
            .unwrap_or_else(|| transcript_id.to_string())
    }

    pub fn transcript_count(&self) -> usize {
        match &self.backend {
            Backend::Memory(store) => store.list().len(),
            Backend::Sqlite(store) => store.transcript_count().unwrap_or(0),
        }
    }

    pub fn list_transcripts(&self) -> Vec<(String, String, Option<String>)> {
        match &self.backend {
            Backend::Memory(store) => store
                .list()
                .into_iter()
                .map(|stored| {
                    (
                        stored.id.clone(),
                        stored.transcript.title.clone(),
                        stored.transcript.language.clone(),
                    )
                })
                .collect(),
            Backend::Sqlite(store) => store
                .list()
                .unwrap_or_default()
                .into_iter()
                .map(|stored| {
                    (
                        stored.id,
                        stored.transcript.title,
                        stored.transcript.language,
                    )
                })
                .collect(),
        }
    }

    pub fn read_transcript(&self, transcript_id: &str) -> Option<Vec<CanonicalSegment>> {
        match &self.backend {
            Backend::Memory(store) => store
                .get(transcript_id)
                .map(|stored| stored.transcript.segments.clone()),
            Backend::Sqlite(store) => store
                .get(transcript_id)
                .ok()
                .flatten()
                .map(|stored| stored.transcript.segments),
        }
    }

    pub fn fetch_chunk(&self, public_id: &str) -> Option<IndexedChunk> {
        match &self.backend {
            Backend::Memory(store) => store
                .chunks()
                .into_iter()
                .find(|chunk| chunk.public_id == public_id),
            Backend::Sqlite(store) => store.fetch_chunk(public_id).ok().flatten(),
        }
    }
}

fn default_data_root() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("MuteScrollDesktop"))
}

fn p95_tokens(values: &[u32]) -> u32 {
    if values.is_empty() {
        return 0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let index = ((sorted.len() as f64) * 0.95).ceil() as usize;
    sorted[index.saturating_sub(1).min(sorted.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_then_search() {
        let mut engine = Engine::new();
        engine
            .import_bytes(
                "clip.txt",
                b"[00:12] We kept the words as they were said.\n[00:20] Weather is unrelated.\n",
            )
            .unwrap();
        let response = engine.search("kept the words");
        assert!(!response.results.is_empty());
        assert_eq!(response.search_mode, "hybrid");
        assert!(response.results[0].text.to_lowercase().contains("kept"));
    }

    #[test]
    fn sqlite_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "msd-engine-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        let mut engine = Engine::open(&dir).unwrap();
        engine
            .import_bytes(
                "clip.txt",
                b"[00:12] We kept the words as they were said.\n[00:20] Weather is unrelated.\n",
            )
            .unwrap();
        let response = engine.search("kept the words");
        assert!(!response.results.is_empty());
        let reopened = Engine::open(&dir).unwrap();
        assert_eq!(reopened.transcript_count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn catalog_persists_chat_turns() {
        let dir = std::env::temp_dir().join(format!(
            "msd-engine-chat-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        let engine = Engine::open(&dir).unwrap();
        let chat = engine
            .record_turn(
                "Where was it said?",
                "Every answer shows where it was said.",
                "[]",
                "medium",
            )
            .unwrap();
        let reopened = Engine::open(&dir).unwrap();
        let listed = reopened.list_conversations().unwrap();
        assert_eq!(listed.len(), 1);
        let messages = reopened.conversation_messages(&chat.id).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(reopened.load_chatbot().unwrap().name, "Ask my transcripts");
        let _ = std::fs::remove_dir_all(dir);
    }
}
