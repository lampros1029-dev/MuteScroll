//! In-memory corpus used when no data root is open. Display text stays verbatim.

use std::collections::HashMap;

use msd_normalize::V1Normalizer;
use msd_types::{CanonicalTranscript, IndexedChunk, Normalizer};

use crate::chunk::chunk_transcript;
use crate::identity::{content_sha, identity_key, transcript_id};

#[derive(Debug, Clone)]
pub struct StoredTranscript {
    pub id: String,
    pub identity_key: String,
    pub content_sha: String,
    pub transcript: CanonicalTranscript,
    pub chunks: Vec<IndexedChunk>,
}

#[derive(Debug, Default)]
pub struct MemoryStore {
    transcripts: HashMap<String, StoredTranscript>,
    by_identity: HashMap<String, String>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn upsert(&mut self, transcript: CanonicalTranscript) -> StoredTranscript {
        let normalized = V1Normalizer
            .normalize_for_lang(&transcript.joined_text(), transcript.language.as_deref());
        let sha = content_sha(&normalized);
        let key = identity_key(
            transcript.job_id.as_deref(),
            transcript.source_url.as_deref(),
            &sha,
        );
        if let Some(existing_id) = self.by_identity.get(&key).cloned() {
            if let Some(existing) = self.transcripts.get(&existing_id) {
                if existing.content_sha == sha
                    && existing.transcript.format_rank <= transcript.format_rank
                {
                    return existing.clone();
                }
            }
            self.transcripts.remove(&existing_id);
        }
        let id = transcript_id(&key);
        let chunks = chunk_transcript(&id, &transcript);
        let stored = StoredTranscript {
            id: id.clone(),
            identity_key: key.clone(),
            content_sha: sha,
            transcript,
            chunks,
        };
        self.by_identity.insert(key, id.clone());
        self.transcripts.insert(id, stored.clone());
        stored
    }

    pub fn get(&self, id: &str) -> Option<&StoredTranscript> {
        self.transcripts.get(id)
    }

    pub fn list(&self) -> Vec<&StoredTranscript> {
        let mut items: Vec<_> = self.transcripts.values().collect();
        items.sort_by(|a, b| a.transcript.title.cmp(&b.transcript.title));
        items
    }

    pub fn chunks(&self) -> Vec<IndexedChunk> {
        self.transcripts
            .values()
            .flat_map(|item| item.chunks.clone())
            .collect()
    }

    pub fn title_of(&self, transcript_id: &str) -> String {
        self.transcripts
            .get(transcript_id)
            .map(|item| item.transcript.title.clone())
            .unwrap_or_else(|| transcript_id.to_string())
    }

    pub fn duration_of(&self, transcript_id: &str) -> f64 {
        self.transcripts
            .get(transcript_id)
            .and_then(|item| item.transcript.duration_s)
            .unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use msd_types::{CanonicalSegment, TimeQuality};

    #[test]
    fn stores_chunks_for_txt() {
        let transcript = CanonicalTranscript {
            schema_v: 1,
            title: "Clip".into(),
            creator: None,
            language: Some("en".into()),
            method: None,
            source_url: None,
            job_id: None,
            platform: None,
            content_type: None,
            duration_s: Some(2.0),
            source_format: "txt".into(),
            format_rank: 5,
            segments: vec![CanonicalSegment {
                idx: 0,
                start_ms: Some(1000),
                end_ms: Some(2000),
                speaker: None,
                text: "Hello from the library.".into(),
                time_quality: TimeQuality::Exact,
                uncertain: Vec::new(),
            }],
            uncertain_spans: Vec::new(),
        };
        let mut store = MemoryStore::new();
        let stored = store.upsert(transcript);
        assert!(stored.id.starts_with("tr_"));
        assert!(!stored.chunks.is_empty());
        assert_eq!(store.list().len(), 1);
    }
}
