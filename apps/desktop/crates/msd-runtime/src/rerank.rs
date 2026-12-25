//! `Reranker` on a supervised llama-server in rerank mode (`POST /v1/rerank`).
//!
//! Reranking improves the order of a search that already has results, so it may never hold one
//! up. While its server is not running, a call starts it in the background and returns an error
//! at once: the engine keeps the fused order and says "fast mode". A call that passes
//! [`DEADLINE`] is given up, and the reranker rests before it is tried again. How many passages
//! it is asked to read follows its measured speed on this PC.

use std::collections::hash_map::DefaultHasher;
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use msd_types::backend::Reranker;

use crate::http;
use crate::supervisor::{ManagedServer, ServerStatus};

/// The longest a search waits for the reranker.
pub const DEADLINE: Duration = Duration::from_secs(8);
/// How long one rerank should take; slower PCs read fewer passages.
pub const TARGET: Duration = Duration::from_millis(2_500);
/// Fewer passages than this change too little to be worth the wait.
pub const MIN_PASSAGES: usize = 8;
/// Rest after a call that failed or passed the deadline, and after a failed start.
const REST: Duration = Duration::from_secs(120);
/// Characters of a question the reranker reads.
const MAX_QUERY_CHARS: usize = 600;
/// Characters of a passage it reads: a whole passage fits (400 estimated tokens).
const MAX_PASSAGE_CHARS: usize = 2_400;
/// Scores remembered: a repeated search costs nothing, and callers can let the reranker read
/// before they take the library's lock (`msd_engine::RerankJob`), then search with its scores.
const REMEMBERED: usize = 2_000;

type Key = (u64, u64);

#[derive(Default)]
struct Pace {
    /// Seconds per passage, smoothed; `None` until the first call.
    secs_per_passage: Option<f64>,
    /// No calls before this time.
    rest_until: Option<Instant>,
}

pub struct LlamaReranker {
    server: Arc<ManagedServer>,
    model_id: String,
    deadline: Duration,
    pace: Mutex<Pace>,
    scores: Mutex<VecDeque<(Key, f32)>>,
}

fn clip(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((i, _)) => &text[..i],
        None => text,
    }
}

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl LlamaReranker {
    pub fn new(server: Arc<ManagedServer>, model_id: impl Into<String>) -> Self {
        Self::with_deadline(server, model_id, DEADLINE)
    }

    /// Same, with another deadline (tests).
    pub fn with_deadline(
        server: Arc<ManagedServer>,
        model_id: impl Into<String>,
        deadline: Duration,
    ) -> Self {
        Self {
            server,
            model_id: model_id.into(),
            deadline,
            pace: Mutex::new(Pace::default()),
            scores: Mutex::new(VecDeque::new()),
        }
    }

    fn pace(&self) -> std::sync::MutexGuard<'_, Pace> {
        self.pace.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn rest(&self) {
        self.pace().rest_until = Some(Instant::now() + REST);
    }

    fn remembered(&self, keys: &[Key]) -> Vec<Option<f32>> {
        let scores = self.scores.lock().unwrap_or_else(|e| e.into_inner());
        keys.iter()
            .map(|key| scores.iter().find(|(k, _)| k == key).map(|(_, s)| *s))
            .collect()
    }

    fn remember(&self, new: &[(Key, f32)]) {
        let mut scores = self.scores.lock().unwrap_or_else(|e| e.into_inner());
        for item in new {
            scores.push_front(*item);
        }
        scores.truncate(REMEMBERED);
    }

    fn request(&self, query: &str, passages: &[&str]) -> Result<Vec<f32>, String> {
        if self
            .pace()
            .rest_until
            .is_some_and(|until| Instant::now() < until)
        {
            return Err("The reranker is resting after a slow or failed call.".into());
        }
        // Starts the server on its own thread when it is not running, and never waits for it.
        let endpoint = match self.server.ensure_running_until(&|| true) {
            Ok(Some(endpoint)) => endpoint,
            Ok(None) => {
                if matches!(
                    self.server.status().0,
                    ServerStatus::Failed | ServerStatus::SearchOnly
                ) {
                    self.rest();
                }
                return Err("The reranker is still loading.".into());
            }
            Err(message) => {
                self.rest();
                return Err(message);
            }
        };
        let body = serde_json::json!({
            "model": self.model_id,
            "query": query,
            "documents": passages,
        });
        let started = Instant::now();
        let reply = http::post_json(
            endpoint.port,
            &endpoint.api_key,
            "/v1/rerank",
            &body,
            self.deadline,
        );
        // A quick failure says nothing about this PC's speed; an answer or a missed deadline does.
        let elapsed = started.elapsed();
        if reply.is_ok() || elapsed >= self.deadline {
            let took = elapsed.as_secs_f64() / passages.len().max(1) as f64;
            let mut pace = self.pace();
            pace.secs_per_passage = Some(match pace.secs_per_passage {
                Some(before) => 0.5 * before + 0.5 * took,
                None => took,
            });
        }
        match reply.and_then(|value| parse_scores(&value, passages.len())) {
            Ok(scores) => {
                self.server.touch();
                Ok(scores)
            }
            Err(message) => {
                self.server.report_failure(endpoint.generation);
                self.rest();
                Err(message)
            }
        }
    }
}

/// What the scores of these passages are remembered under.
fn keys(query: &str, passages: &[String]) -> Vec<Key> {
    let asked = hash(clip(query.trim(), MAX_QUERY_CHARS));
    passages
        .iter()
        .map(|p| (asked, hash(clip(p, MAX_PASSAGE_CHARS))))
        .collect()
}

impl Reranker for LlamaReranker {
    fn model_id(&self) -> String {
        self.model_id.clone()
    }

    fn rerank(&self, query: &str, passages: &[String]) -> Result<Vec<f32>, String> {
        let query = clip(query.trim(), MAX_QUERY_CHARS);
        let texts: Vec<&str> = passages
            .iter()
            .map(|p| clip(p, MAX_PASSAGE_CHARS))
            .collect();
        let keys = keys(query, passages);
        let mut scores = self.remembered(&keys);
        let missing: Vec<usize> = (0..texts.len()).filter(|i| scores[*i].is_none()).collect();
        if !missing.is_empty() {
            let unread: Vec<&str> = missing.iter().map(|i| texts[*i]).collect();
            let fresh = self.request(query, &unread)?;
            let mut new = Vec::with_capacity(fresh.len());
            for (i, score) in missing.into_iter().zip(fresh) {
                scores[i] = Some(score);
                new.push((keys[i], score));
            }
            self.remember(&new);
        }
        Ok(scores.into_iter().map(|s| s.unwrap_or(0.0)).collect())
    }

    fn ready_scores(&self, query: &str, passages: &[String]) -> Result<Vec<Option<f32>>, String> {
        Ok(self.remembered(&keys(query, passages)))
    }

    fn max_passages(&self) -> usize {
        match self.pace().secs_per_passage {
            Some(secs) if secs > 0.0 => ((TARGET.as_secs_f64() / secs) as usize).max(MIN_PASSAGES),
            _ => usize::MAX,
        }
    }
}

/// `{"results":[{"index":0,"relevance_score":1.5}, ...]}` (best first) → scores in input order.
pub fn parse_scores(value: &serde_json::Value, expected: usize) -> Result<Vec<f32>, String> {
    let results = value
        .get("results")
        .and_then(|r| r.as_array())
        .ok_or_else(|| "the rerank reply has no results".to_string())?;
    let mut out: Vec<Option<f32>> = vec![None; expected];
    for item in results {
        let index = item
            .get("index")
            .and_then(|i| i.as_u64())
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| *i < expected)
            .ok_or_else(|| "the rerank reply names an unknown passage".to_string())?;
        let score = item
            .get("relevance_score")
            .and_then(|s| s.as_f64())
            .filter(|s| s.is_finite())
            .ok_or_else(|| "the rerank reply has a passage without a score".to_string())?;
        out[index] = Some(score as f32);
    }
    out.into_iter()
        .collect::<Option<Vec<f32>>>()
        .ok_or_else(|| "the rerank reply is missing a passage".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_come_back_in_input_order_and_bad_replies_are_errors() {
        let good = serde_json::json!({"results": [
            {"index": 1, "relevance_score": 3.5},
            {"index": 0, "relevance_score": -2.0},
        ]});
        assert_eq!(parse_scores(&good, 2).unwrap(), vec![-2.0, 3.5]);
        assert!(parse_scores(&good, 3).is_err(), "one passage is missing");
        assert!(parse_scores(&good, 1).is_err(), "an unknown passage");
        let odd = serde_json::json!({"results": [{"index": 0, "relevance_score": null}]});
        assert!(parse_scores(&odd, 1).is_err());
        assert!(parse_scores(&serde_json::json!({"error": "x"}), 1).is_err());
    }

    #[test]
    fn long_text_is_cut_at_a_character() {
        assert_eq!(clip("αβγδ", 2), "αβ");
        assert_eq!(clip("ab", 9), "ab");
    }
}
