//! `Embedder` on a supervised llama-server in embeddings mode (`POST /v1/embeddings`).
//!
//! EmbeddingGemma-2 prompts (model card, retrieval): queries are sent as
//! `task: search result | query: {query}` and documents as `title: {title | none} | text: {text}`.

use std::sync::Arc;
use std::time::Duration;

use msd_types::backend::Embedder;

use crate::http;
use crate::supervisor::ManagedServer;

pub const QUERY_PREFIX: &str = "task: search result | query: ";
pub const DOC_PREFIX_UNTITLED: &str = "title: none | text: ";

/// Inputs per request.
const BATCH: usize = 16;
/// Characters per input; the server runs a 2,048-token window (Greek costs about 1.7× English).
const MAX_CHARS: usize = 3000;

pub fn query_text(query: &str) -> String {
    format!("{QUERY_PREFIX}{}", clip(query))
}

pub fn document_text(title: Option<&str>, text: &str) -> String {
    match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => format!("title: {} | text: {}", t.replace('|', "/"), clip(text)),
        None => format!("{DOC_PREFIX_UNTITLED}{}", clip(text)),
    }
}

fn clip(text: &str) -> &str {
    match text.char_indices().nth(MAX_CHARS) {
        Some((i, _)) => &text[..i],
        None => text,
    }
}

pub struct LlamaEmbedder {
    server: Arc<ManagedServer>,
    model_id: String,
    dim: usize,
}

impl LlamaEmbedder {
    pub fn new(server: Arc<ManagedServer>, model_id: impl Into<String>, dim: usize) -> Self {
        Self {
            server,
            model_id: model_id.into(),
            dim,
        }
    }

    /// Documents with real titles (`title: {title} | text: {text}`).
    pub fn embed_titled(
        &self,
        items: &[(Option<String>, String)],
    ) -> Result<Vec<Vec<f32>>, String> {
        let inputs: Vec<String> = items
            .iter()
            .map(|(title, text)| document_text(title.as_deref(), text))
            .collect();
        self.embed_inputs(inputs)
    }

    fn embed_inputs(&self, inputs: Vec<String>) -> Result<Vec<Vec<f32>>, String> {
        let mut out = Vec::with_capacity(inputs.len());
        for batch in inputs.chunks(BATCH) {
            out.extend(self.request(batch)?);
        }
        Ok(out)
    }

    fn request(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let body = serde_json::json!({
            "input": inputs,
            "model": self.model_id,
            "encoding_format": "float",
        });
        let mut last = String::new();
        for _ in 0..2 {
            let ep = self.server.ensure_running()?;
            match http::post_json(
                ep.port,
                &ep.api_key,
                "/v1/embeddings",
                &body,
                Duration::from_secs(180),
            ) {
                Ok(value) => {
                    self.server.touch();
                    return parse_embeddings(&value, inputs.len(), self.dim);
                }
                Err(e) => {
                    self.server.report_failure(ep.generation);
                    last = e;
                }
            }
        }
        Err(last)
    }
}

impl Embedder for LlamaEmbedder {
    fn model_id(&self) -> String {
        self.model_id.clone()
    }

    fn dim(&self) -> usize {
        self.dim
    }

    fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        self.embed_inputs(texts.iter().map(|t| document_text(None, t)).collect())
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        self.request(&[query_text(text)])?
            .pop()
            .ok_or_else(|| "no embedding returned".to_string())
    }
}

/// `{"data":[{"index":0,"embedding":[...]}, ...]}` → vectors in input order.
pub fn parse_embeddings(
    value: &serde_json::Value,
    expected: usize,
    dim: usize,
) -> Result<Vec<Vec<f32>>, String> {
    let data = value
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| "embedding reply has no data".to_string())?;
    let mut out: Vec<Option<Vec<f32>>> = vec![None; expected];
    for (pos, item) in data.iter().enumerate() {
        let index = item
            .get("index")
            .and_then(|i| i.as_u64())
            .map(|i| i as usize)
            .unwrap_or(pos);
        let vector: Vec<f32> = item
            .get("embedding")
            .and_then(|e| e.as_array())
            .ok_or_else(|| "embedding missing".to_string())?
            .iter()
            .map(|x| x.as_f64().unwrap_or(0.0) as f32)
            .collect();
        if dim > 0 && vector.len() != dim {
            return Err(format!(
                "embedding has {} values, expected {dim}",
                vector.len()
            ));
        }
        if index < expected {
            out[index] = Some(vector);
        }
    }
    out.into_iter()
        .map(|v| v.ok_or_else(|| "embedding reply is missing an input".to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_follow_the_model_card() {
        assert_eq!(
            query_text("τι είπε;"),
            "task: search result | query: τι είπε;"
        );
        assert_eq!(document_text(None, "hello"), "title: none | text: hello");
        assert_eq!(
            document_text(Some("Talk | 2"), "hi"),
            "title: Talk / 2 | text: hi"
        );
        let long = "α".repeat(5000);
        assert_eq!(
            document_text(None, &long).chars().count(),
            DOC_PREFIX_UNTITLED.len() + MAX_CHARS
        );
    }

    #[test]
    fn parses_out_of_order_replies() {
        let v = serde_json::json!({"data": [
            {"index": 1, "embedding": [0.0, 1.0]},
            {"index": 0, "embedding": [1.0, 0.0]}
        ]});
        let out = parse_embeddings(&v, 2, 2).unwrap();
        assert_eq!(out, vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
        assert!(parse_embeddings(&v, 2, 3).is_err());
        assert!(parse_embeddings(&v, 3, 2).is_err());
    }
}
