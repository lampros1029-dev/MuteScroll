//! Model backend contract shared by every lane (integrator-owned; additive changes only).
//!
//! `msd-runtime` implements these traits on top of supervised `llama-server` processes and
//! publishes them in [`models()`]. The engine (embeddings), `msd-llm` (answers, summaries) and
//! the MCP server read them from here, so none of them depends on how the runtime is built.
//! When a slot is `None` the caller degrades: search falls back to BM25 only, Ask explains
//! that the answer model is still downloading.

use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How many texts the next step takes, after `last` texts took `took`: as many as fit in
/// `target`, at most twice as many as before and never more than `max`. A slow PC reads one
/// text in 12 seconds, a graphics card a hundred in one, so the size has to be found out.
pub fn paced_batch(last: usize, took: Duration, target: Duration, max: usize) -> usize {
    let last = last.max(1);
    let each = took.as_secs_f64() / last as f64;
    let fits = if each > 0.0 {
        (target.as_secs_f64() / each) as usize
    } else {
        max
    };
    fits.min(last * 2).clamp(1, max.max(1))
}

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
    /// The same for a question that is worth waiting for (an answer, an assistant, the second
    /// reading of a search whose first results are on the screen already).
    fn embed_query_patiently(&self, text: &str) -> Result<Vec<f32>, String> {
        self.embed_query(text)
    }
}

/// Optional cross-encoder reranker. Returns one relevance score per passage, same order.
pub trait Reranker: Send + Sync {
    fn model_id(&self) -> String;
    fn rerank(&self, query: &str, passages: &[String]) -> Result<Vec<f32>, String>;
    /// How many passages it can read in reasonable time on this PC.
    fn max_passages(&self) -> usize {
        usize::MAX
    }
    /// The scores it can give without making anyone wait. A search asks for these while it holds
    /// the library, so a reranker that talks to a server answers from memory only, with `None`
    /// for a passage it has not read.
    fn ready_scores(&self, query: &str, passages: &[String]) -> Result<Vec<Option<f32>>, String> {
        Ok(self
            .rerank(query, passages)?
            .into_iter()
            .map(Some)
            .collect())
    }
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

    /// [`ChatModel::stream`] that can also be stopped before the first token (while the server
    /// still reads the prompt). Implementations poll `cancelled` at least every 250 ms while
    /// they wait, drop the request when it returns true, and report `cancelled: true`.
    ///
    /// The default calls [`ChatModel::stream`] and checks `cancelled` at each piece, so a
    /// model without a better hook still stops at its next token.
    fn stream_until(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        cancelled: &dyn Fn() -> bool,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String> {
        self.stream(messages, params, &mut |piece| {
            if cancelled() {
                return false;
            }
            on_delta(piece)
        })
    }

    /// [`ChatModel::stream_until`] that also calls `on_started` once, when the request reaches
    /// the model: after a model load and after any earlier generation it waited for. A caller
    /// counts its first-token limit from there, so a question asked while the model loads is not
    /// timed out by the load. The value is the extra first-token time this request needs because
    /// the model was just loaded (a GPU compiles its pipelines then); zero for a warm model. The
    /// default calls `on_started(Duration::ZERO)` at once.
    fn stream_until_started(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        cancelled: &dyn Fn() -> bool,
        on_started: &mut dyn FnMut(Duration),
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String> {
        on_started(Duration::ZERO);
        self.stream_until(messages, params, cancelled, on_delta)
    }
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

    struct Words;
    impl ChatModel for Words {
        fn model_id(&self) -> String {
            "words".into()
        }
        fn context_tokens(&self) -> u32 {
            4096
        }
        fn count_tokens(&self, text: &str) -> u32 {
            text.split_whitespace().count() as u32
        }
        fn stream(
            &self,
            _: &[ChatMessage],
            _: &GenParams,
            on_delta: &mut dyn FnMut(&str) -> bool,
        ) -> Result<GenOutcome, String> {
            let mut outcome = GenOutcome::default();
            for piece in ["a ", "b ", "c ", "d "] {
                if !on_delta(piece) {
                    outcome.cancelled = true;
                    break;
                }
                outcome.text.push_str(piece);
            }
            Ok(outcome)
        }
    }

    #[test]
    fn default_stream_until_stops_at_the_next_piece() {
        let model = Words;
        let all = model
            .stream_until(&[], &GenParams::default(), &|| false, &mut |_| true)
            .unwrap();
        assert_eq!(all.text, "a b c d ");
        assert!(!all.cancelled);
        let seen = std::cell::Cell::new(0);
        let stopped = model
            .stream_until(&[], &GenParams::default(), &|| seen.get() >= 2, &mut |_| {
                seen.set(seen.get() + 1);
                true
            })
            .unwrap();
        assert_eq!(stopped.text, "a b ");
        assert!(stopped.cancelled);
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

#[cfg(test)]
mod pace_tests {
    use super::paced_batch;
    use std::time::Duration;

    #[test]
    fn the_size_follows_the_speed_of_the_pc() {
        let (s, ms) = (Duration::from_secs, Duration::from_millis);
        // 12 s a text: one at a time, also when more were tried first.
        assert_eq!(paced_batch(1, s(12), s(2), 16), 1);
        assert_eq!(paced_batch(16, s(192), s(2), 16), 1);
        // A fast PC doubles up to the limit.
        assert_eq!(paced_batch(1, ms(10), s(2), 16), 2);
        assert_eq!(paced_batch(8, ms(80), s(2), 16), 16);
        assert_eq!(paced_batch(16, ms(160), s(2), 16), 16);
        // In between, what fits.
        assert_eq!(paced_batch(4, s(2), s(2), 16), 4);
        assert_eq!(paced_batch(0, s(0), s(2), 16), 2);
    }
}
