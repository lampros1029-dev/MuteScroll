//! Model backend contract shared by every lane (integrator-owned; additive changes only).
//!
//! `msd-runtime` implements these traits on top of supervised `llama-server` processes and
//! publishes them in [`models()`]. The engine (embeddings), `msd-llm` (answers, summaries) and
//! the MCP server read them from here, so none of them depends on how the runtime is built.
//! When a slot is `None` the caller degrades: search falls back to BM25 only, Ask explains
//! that the answer model is still downloading.

use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

/// Text embeddings for retrieval.
pub trait Embedder: Send + Sync {
    /// Stable id stored in each library so a model change triggers a re-embed.
    fn model_id(&self) -> String;
    /// Output dimension of [`Embedder::embed_documents`] vectors (before any truncation).
    fn dim(&self) -> usize;
    /// Embed transcript chunks. Implementations add the model's document prompt prefix.
    fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String>;
    /// Embed one search query. Implementations add the model's query prompt prefix.
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String>;
}

/// Optional cross-encoder reranker. Returns one relevance score per passage, same order.
pub trait Reranker: Send + Sync {
    fn model_id(&self) -> String;
    fn rerank(&self, query: &str, passages: &[String]) -> Result<Vec<f32>, String>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenParams {
    pub max_tokens: u32,
    pub temperature: f32,
    /// Stop strings, if any.
    #[serde(default)]
    pub stop: Vec<String>,
}

impl Default for GenParams {
    fn default() -> Self {
        Self {
            max_tokens: 600,
            temperature: 0.2,
            stop: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GenOutcome {
    pub text: String,
    pub prompt_tokens: Option<u32>,
    pub completion_tokens: Option<u32>,
    /// True when `on_delta` returned false (user pressed Stop) and generation was cancelled.
    pub cancelled: bool,
    /// True when generation stopped because `max_tokens` was reached.
    pub truncated: bool,
}

/// Streaming chat completion with a local (or user-selected) model.
pub trait ChatModel: Send + Sync {
    fn model_id(&self) -> String;
    /// Context window the server was started with, in tokens.
    fn context_tokens(&self) -> u32;
    /// Rough token count for budget checks (may be an estimate).
    fn count_tokens(&self, text: &str) -> u32;
    /// Stream a reply. `on_delta` receives each text piece; returning `false` cancels.
    fn stream(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String>;
}

/// Process-wide slots filled by the runtime when components are ready.
#[derive(Default)]
pub struct ModelRegistry {
    embedder: RwLock<Option<Arc<dyn Embedder>>>,
    chat: RwLock<Option<Arc<dyn ChatModel>>>,
    reranker: RwLock<Option<Arc<dyn Reranker>>>,
}

impl ModelRegistry {
    pub fn embedder(&self) -> Option<Arc<dyn Embedder>> {
        self.embedder.read().ok().and_then(|g| g.clone())
    }
    pub fn set_embedder(&self, value: Option<Arc<dyn Embedder>>) {
        if let Ok(mut g) = self.embedder.write() {
            *g = value;
        }
    }
    pub fn chat(&self) -> Option<Arc<dyn ChatModel>> {
        self.chat.read().ok().and_then(|g| g.clone())
    }
    pub fn set_chat(&self, value: Option<Arc<dyn ChatModel>>) {
        if let Ok(mut g) = self.chat.write() {
            *g = value;
        }
    }
    pub fn reranker(&self) -> Option<Arc<dyn Reranker>> {
        self.reranker.read().ok().and_then(|g| g.clone())
    }
    pub fn set_reranker(&self, value: Option<Arc<dyn Reranker>>) {
        if let Ok(mut g) = self.reranker.write() {
            *g = value;
        }
    }
}

/// The one registry for this process.
pub fn models() -> &'static ModelRegistry {
    static REGISTRY: OnceLock<ModelRegistry> = OnceLock::new();
    REGISTRY.get_or_init(ModelRegistry::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Embedder for Fixed {
        fn model_id(&self) -> String {
            "fixed".into()
        }
        fn dim(&self) -> usize {
            2
        }
        fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            Ok(texts.iter().map(|_| vec![1.0, 0.0]).collect())
        }
        fn embed_query(&self, _: &str) -> Result<Vec<f32>, String> {
            Ok(vec![1.0, 0.0])
        }
    }

    #[test]
    fn registry_slots_start_empty_and_can_be_set() {
        let reg = ModelRegistry::default();
        assert!(reg.embedder().is_none());
        reg.set_embedder(Some(Arc::new(Fixed)));
        assert_eq!(
            reg.embedder().map(|e| e.model_id()),
            Some("fixed".to_string())
        );
        reg.set_embedder(None);
        assert!(reg.embedder().is_none());
    }
}
