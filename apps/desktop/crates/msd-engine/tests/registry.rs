//! The default engine (`Engine::open`) reads its models from the process-wide registry
//! (`msd_types::models()`), which lane L2 fills after startup, possibly long after the engine
//! opened. This file is its own test binary because the registry is global.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use msd_engine::Engine;
use msd_types::{models, Embedder, Reranker};

/// Letter-frequency vectors: deterministic, no model file needed.
struct Letters;

fn letters(text: &str) -> Vec<f32> {
    let mut v = vec![0.0f32; 26];
    for c in text.to_lowercase().chars() {
        if c.is_ascii_lowercase() {
            v[(c as u8 - b'a') as usize] += 1.0;
        }
    }
    v
}

impl Embedder for Letters {
    fn model_id(&self) -> String {
        "letters-v1".into()
    }
    fn dim(&self) -> usize {
        26
    }
    fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        Ok(texts.iter().map(|t| letters(t)).collect())
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(letters(text))
    }
}

/// Puts passages that mention the weather first.
struct WeatherFirst;

impl Reranker for WeatherFirst {
    fn model_id(&self) -> String {
        "weather-first".into()
    }
    fn rerank(&self, _query: &str, passages: &[String]) -> Result<Vec<f32>, String> {
        Ok(passages
            .iter()
            .map(|p| {
                if p.to_lowercase().contains("weather") {
                    4.0
                } else {
                    -4.0
                }
            })
            .collect())
    }
}

fn temp_root() -> PathBuf {
    let base = std::env::var_os("MSD_TEST_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(format!(
        "msd-engine-registry-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn wait_for_mode(engine: &Engine, mode: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if engine.search_mode() == mode {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn models_published_after_open_turn_search_hybrid_and_back() {
    let root = temp_root();
    models().set_embedder(None);
    models().set_reranker(None);
    let engine = Engine::open(&root).unwrap();
    engine.import_file_bytes(
        "clip.txt",
        b"[00:12] We kept the words as they were said.\n[00:20] The weather was unrelated to pricing.\n[01:05] Pricing went up in March.\n",
        None,
    );
    // No model yet: keyword search works and says so.
    let before = engine.search("pricing");
    assert_eq!(before.search_mode, "keyword_only");
    assert!(!before.results.is_empty());
    assert_eq!(engine.stats().embedding_state, "waiting_for_model");

    // L2 publishes the embedder later; the background worker picks it up without a restart.
    models().set_embedder(Some(Arc::new(Letters)));
    engine.wake_embedder();
    assert!(
        wait_for_mode(&engine, "hybrid"),
        "worker never embedded: {:?}",
        engine.stats()
    );
    let hybrid = engine.search("pricing");
    assert_eq!(hybrid.search_mode, "hybrid");
    assert_eq!(hybrid.rerank_mode, "none");
    assert!(hybrid.results.iter().any(|h| h.dense_cosine.is_some()));
    assert_eq!(engine.stats().embed_model.as_deref(), Some("letters-v1"));
    assert_eq!(engine.stats().pending_embeddings, 0);

    // A reranker published in the registry is used on the next search.
    models().set_reranker(Some(Arc::new(WeatherFirst)));
    let reranked = engine.search("pricing");
    assert_eq!(reranked.rerank_mode, "on");
    assert!(reranked.results[0].text.to_lowercase().contains("weather"));
    assert!(reranked.results[0].rerank_score.is_some());

    // Models go away (runtime stopped): search degrades to keyword only, nothing fails.
    models().set_embedder(None);
    models().set_reranker(None);
    let after = engine.search("pricing");
    assert_eq!(after.search_mode, "keyword_only");
    assert!(!after.results.is_empty());

    // Vectors were persisted with the model id: reopening with the model present is hybrid at once.
    drop(engine);
    models().set_embedder(Some(Arc::new(Letters)));
    let reopened = Engine::open(&root).unwrap();
    assert_eq!(reopened.stats().pending_embeddings, 0);
    assert!(wait_for_mode(&reopened, "hybrid"));
    models().set_embedder(None);
    drop(reopened);
    let _ = std::fs::remove_dir_all(root);
}
