//! Retrieval evaluation over the public fixtures (`apps/desktop/eval/public`): Recall@5, MRR@10,
//! refusal and false refusal for BM25-only (S1), hybrid (S3, when an embedding model is
//! reachable) and a BabylonMax-style baseline (B0-lite: trigram FTS5 cascade, no dense, no
//! cross-encoder). The private corpus and gold set stay outside the repo (ULTRAPLAN 3.16).

pub mod baseline;
pub mod bench;
pub mod http_embedder;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use msd_engine::{Engine, EngineOptions, FloorParams};
use msd_types::api::SearchQuery;
use msd_types::Embedder;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GoldSpan {
    pub file: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Question {
    pub qid: String,
    pub lang: String,
    pub category: String,
    pub query: String,
    pub answerable: bool,
    pub gold: Vec<GoldSpan>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GoldSet {
    pub version: u32,
    #[serde(default)]
    pub note: String,
    pub questions: Vec<Question>,
}

pub fn default_fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../eval/public")
}

pub fn load_gold(root: &Path) -> Result<GoldSet, String> {
    let path = root.join("gold.json");
    let raw = std::fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    serde_json::from_slice(&raw).map_err(|err| format!("gold.json: {err}"))
}

/// Transcript files in the fixture folder (`*.txt`, `*.md`, `*.srt`, `*.vtt`, `*.json` except
/// the gold files, `*.docx`).
pub fn fixture_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(root)
        .map_err(|err| err.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            matches!(ext, "txt" | "md" | "srt" | "vtt" | "docx")
                || (ext == "json" && name != "gold.json" && name != "questions.json")
        })
        .collect();
    files.sort();
    Ok(files)
}

/// One ranked hit as the scorer sees it: a time span in one fixture file.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoredHit {
    pub file: String,
    pub start_s: f64,
    pub end_s: f64,
}

/// What a system returned for one question.
#[derive(Debug, Clone)]
pub struct Answer {
    pub hits: Vec<ScoredHit>,
    /// True when the system declined ("no confident match").
    pub refused: bool,
    /// True when two of the top 5 hits are the same passage (SimHash Hamming ≤ 3), Dup@5.
    pub dup5: bool,
}

/// Relevance (ULTRAPLAN 3.16): overlap ≥ 30% of the shorter interval, same file. A gold span with
/// `end <= start` names the whole file: transcripts without timestamps have no interval to overlap.
pub fn relevant(hit: &ScoredHit, gold: &[GoldSpan]) -> bool {
    gold.iter().any(|span| {
        if span.file != hit.file {
            return false;
        }
        if span.end <= span.start {
            return true;
        }
        let overlap = (hit.end_s.min(span.end) - hit.start_s.max(span.start)).max(0.0);
        let shorter = (hit.end_s - hit.start_s)
            .min(span.end - span.start)
            .max(1.0);
        overlap / shorter >= 0.3
    })
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Metrics {
    pub answerable: usize,
    pub unanswerable: usize,
    pub recall_at_5: f64,
    pub mrr_at_10: f64,
    /// Share of unanswerable questions the system declined.
    pub refusal: f64,
    /// Share of answerable questions the system declined.
    pub false_refusal: f64,
    /// Share of questions whose top 5 holds the same passage twice (ULTRAPLAN 3.11 gate: 0).
    pub dup_at_5: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuestionResult {
    pub qid: String,
    pub category: String,
    pub lang: String,
    pub answerable: bool,
    /// 1-based rank of the first relevant hit in the top 10.
    pub first_relevant: Option<usize>,
    pub refused: bool,
    pub dup5: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemReport {
    pub system: String,
    pub description: String,
    pub overall: Metrics,
    pub by_category: BTreeMap<String, Metrics>,
    pub by_language: BTreeMap<String, Metrics>,
    pub questions: Vec<QuestionResult>,
}

pub fn score(results: &[QuestionResult]) -> Metrics {
    let answerable: Vec<&QuestionResult> = results.iter().filter(|r| r.answerable).collect();
    let unanswerable: Vec<&QuestionResult> = results.iter().filter(|r| !r.answerable).collect();
    let n = answerable.len().max(1) as f64;
    let recall = answerable
        .iter()
        .filter(|r| r.first_relevant.map(|rank| rank <= 5).unwrap_or(false))
        .count() as f64
        / n;
    let mrr = answerable
        .iter()
        .map(|r| {
            r.first_relevant
                .map(|rank| 1.0 / rank as f64)
                .unwrap_or(0.0)
        })
        .sum::<f64>()
        / n;
    let refusal = if unanswerable.is_empty() {
        0.0
    } else {
        unanswerable.iter().filter(|r| r.refused).count() as f64 / unanswerable.len() as f64
    };
    let false_refusal = answerable.iter().filter(|r| r.refused).count() as f64 / n;
    Metrics {
        answerable: answerable.len(),
        unanswerable: unanswerable.len(),
        recall_at_5: if answerable.is_empty() { 0.0 } else { recall },
        mrr_at_10: if answerable.is_empty() { 0.0 } else { mrr },
        refusal,
        false_refusal: if answerable.is_empty() {
            0.0
        } else {
            false_refusal
        },
        dup_at_5: if results.is_empty() {
            0.0
        } else {
            results.iter().filter(|r| r.dup5).count() as f64 / results.len() as f64
        },
    }
}

pub fn report(
    system: &str,
    description: &str,
    gold: &GoldSet,
    answer: &mut dyn FnMut(&Question) -> Answer,
) -> SystemReport {
    let mut results = Vec::new();
    for question in &gold.questions {
        let got = answer(question);
        let first_relevant = got
            .hits
            .iter()
            .take(10)
            .position(|hit| relevant(hit, &question.gold))
            .map(|i| i + 1);
        results.push(QuestionResult {
            qid: question.qid.clone(),
            category: question.category.clone(),
            lang: question.lang.clone(),
            answerable: question.answerable,
            first_relevant,
            refused: got.refused,
            dup5: got.dup5,
        });
    }
    let mut by_category: BTreeMap<String, Vec<QuestionResult>> = BTreeMap::new();
    let mut by_language: BTreeMap<String, Vec<QuestionResult>> = BTreeMap::new();
    for result in &results {
        by_category
            .entry(result.category.clone())
            .or_default()
            .push(result.clone());
        by_language
            .entry(result.lang.clone())
            .or_default()
            .push(result.clone());
    }
    SystemReport {
        system: system.to_string(),
        description: description.to_string(),
        overall: score(&results),
        by_category: by_category
            .into_iter()
            .map(|(k, v)| (k, score(&v)))
            .collect(),
        by_language: by_language
            .into_iter()
            .map(|(k, v)| (k, score(&v)))
            .collect(),
        questions: results,
    }
}

/// An engine over the fixtures, with the file → transcript id map.
pub struct FixtureEngine {
    pub engine: Engine,
    pub files: BTreeMap<String, String>,
}

impl FixtureEngine {
    pub fn build(
        root: &Path,
        embedder: Option<Arc<dyn Embedder>>,
        floor: FloorParams,
    ) -> Result<Self, String> {
        let options = EngineOptions {
            embedder: match embedder {
                Some(e) => Arc::new(move || Some(e.clone())),
                None => Arc::new(|| None),
            },
            reranker: Arc::new(|| None),
            embed_worker: false,
            floor,
        };
        let engine = Engine::new_with(options)?;
        let mut files = BTreeMap::new();
        for path in fixture_files(root)? {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let bytes = std::fs::read(&path).map_err(|err| err.to_string())?;
            let item = engine.import_file_bytes(&name, &bytes, None);
            let transcript = item
                .transcript
                .ok_or_else(|| format!("{name}: {}", item.reason.unwrap_or_default()))?;
            files.insert(transcript.id, name);
        }
        Ok(Self { engine, files })
    }

    /// [`FixtureEngine::build`] plus a near copy of every fixture (one line dropped, another
    /// title, pasted as text: a second transcript with the same passages), so Dup@5 has
    /// duplicates to catch. Hits on a copy count for its original's gold spans.
    pub fn build_with_near_copies(
        root: &Path,
        embedder: Option<Arc<dyn Embedder>>,
        floor: FloorParams,
    ) -> Result<Self, String> {
        let mut built = Self::build(root, embedder, floor)?;
        let originals: Vec<(String, String)> = built
            .files
            .iter()
            .map(|(id, name)| (id.clone(), name.clone()))
            .collect();
        for (id, name) in originals {
            let Some(segments) = built.engine.read_transcript(&id) else {
                continue;
            };
            if segments.len() < 3 {
                continue;
            }
            let drop_at = segments.len() / 2;
            let text: String = segments
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != drop_at)
                .map(|(_, s)| {
                    let secs = s.start_ms.unwrap_or(0) / 1000;
                    format!("[{:02}:{:02}] {}", secs / 60, secs % 60, s.text)
                })
                .collect::<Vec<_>>()
                .join("\n");
            let item = built
                .engine
                .import_paste(&text, Some(&format!("Copy of {name}")), None);
            if let Some(copy) = item.transcript {
                if copy.id != id {
                    built.files.insert(copy.id, name);
                }
            }
        }
        Ok(built)
    }

    /// Two of the top 5 hits are the same passage (SimHash Hamming ≤ 3, or equal text).
    fn duplicate_in_top5(&self, ids: &[String]) -> bool {
        let chunks: Vec<_> = ids
            .iter()
            .take(5)
            .filter_map(|id| self.engine.fetch_chunk(id))
            .collect();
        for (i, a) in chunks.iter().enumerate() {
            for b in &chunks[i + 1..] {
                if a.text == b.text || (a.simhash ^ b.simhash).count_ones() <= 3 {
                    return true;
                }
            }
        }
        false
    }

    pub fn answer(&self, question: &Question) -> Answer {
        let request = SearchQuery {
            query: question.query.clone(),
            limit: Some(10),
            ..Default::default()
        };
        match self.engine.search_with(&request) {
            Ok(response) => Answer {
                refused: response.confidence == "none",
                dup5: self.duplicate_in_top5(
                    &response
                        .results
                        .iter()
                        .map(|hit| hit.id.clone())
                        .collect::<Vec<_>>(),
                ),
                hits: response
                    .results
                    .iter()
                    .map(|hit| ScoredHit {
                        file: self
                            .files
                            .get(&hit.transcript_id)
                            .cloned()
                            .unwrap_or_default(),
                        start_s: hit.start_ms.unwrap_or(0) as f64 / 1000.0,
                        end_s: hit.end_ms.or(hit.start_ms).unwrap_or(0) as f64 / 1000.0,
                    })
                    .collect(),
            },
            Err(_) => Answer {
                hits: Vec::new(),
                refused: true,
                dup5: false,
            },
        }
    }
}

/// Raw floor features per question (floor off), for calibrating `FloorParams`.
#[derive(Debug, Clone, Serialize)]
pub struct FeatureRow {
    pub qid: String,
    pub category: String,
    pub answerable: bool,
    pub max_cos: Option<f32>,
    pub cos_gap: f32,
    pub coverage_top1: f64,
    pub agree5: u32,
    pub hits: usize,
}

pub fn features(
    root: &Path,
    embedder: Option<Arc<dyn Embedder>>,
) -> Result<Vec<FeatureRow>, String> {
    let gold = load_gold(root)?;
    let has_dense = embedder.is_some();
    let engine = FixtureEngine::build(root, embedder, no_floor())?;
    if has_dense {
        engine.engine.embed_pending()?;
    }
    let mut rows = Vec::new();
    for q in &gold.questions {
        let response = engine
            .engine
            .search_with(&SearchQuery {
                query: q.query.clone(),
                limit: Some(50),
                max_per_transcript: Some(50),
                ..Default::default()
            })
            .map_err(|e| e.to_string())?;
        let mut cos: Vec<f32> = response
            .results
            .iter()
            .filter_map(|h| h.dense_cosine)
            .collect();
        cos.sort_by(|a, b| b.total_cmp(a));
        let max_cos = if has_dense {
            Some(cos.first().copied().unwrap_or(0.0))
        } else {
            None
        };
        let top10: Vec<f32> = cos.iter().take(10).copied().collect();
        let cos_gap = if top10.is_empty() {
            0.0
        } else {
            top10[0] - top10.iter().sum::<f32>() / top10.len() as f32
        };
        let coverage_top1 = response
            .results
            .iter()
            .find(|h| h.bm25_rank == Some(1))
            .map(|h| h.term_coverage)
            .unwrap_or(0.0)
            .max(
                response
                    .results
                    .first()
                    .map(|h| h.term_coverage)
                    .unwrap_or(0.0),
            );
        let agree5 = response
            .results
            .iter()
            .filter(|h| {
                h.bm25_rank.map(|r| r <= 5).unwrap_or(false)
                    && h.dense_rank.map(|r| r <= 5).unwrap_or(false)
            })
            .count() as u32;
        rows.push(FeatureRow {
            qid: q.qid.clone(),
            category: q.category.clone(),
            answerable: q.answerable,
            max_cos,
            cos_gap,
            coverage_top1,
            agree5,
            hits: response.results.len(),
        });
    }
    Ok(rows)
}

/// Floor settings that keep every candidate (ranking quality without the refusal decision).
pub fn no_floor() -> FloorParams {
    FloorParams {
        tau: 0.0,
        tau_cos: -1.0,
        tau_ce: -1.0,
        kw_bias: 50.0,
        bias: 50.0,
        ..FloorParams::default()
    }
}

/// Run every available system.
pub fn run_all(
    root: &Path,
    embedder: Option<Arc<dyn Embedder>>,
) -> Result<Vec<SystemReport>, String> {
    let gold = load_gold(root)?;
    let mut reports = Vec::new();
    let s1 = FixtureEngine::build(root, None, FloorParams::default())?;
    reports.push(report(
        "S1",
        "BM25 only (word FTS5, normalized + stemmed), calibrated floor on",
        &gold,
        &mut |q| s1.answer(q),
    ));
    let s1_raw = FixtureEngine::build(root, None, no_floor())?;
    reports.push(report(
        "S1-raw",
        "BM25 only, floor off (ranking only)",
        &gold,
        &mut |q| s1_raw.answer(q),
    ));
    if let Some(embedder) = embedder {
        let model = embedder.model_id();
        for (name, floor, label) in [
            ("S3", FloorParams::default(), "floor on"),
            ("S3-raw", no_floor(), "floor off (ranking only)"),
        ] {
            let s3 = FixtureEngine::build(root, Some(embedder.clone()), floor)?;
            let embedded = s3.engine.embed_pending()?;
            let description =
                format!("Hybrid: BM25 + dense ({model}, {embedded} chunks) via coverage-weighted RRF k=20, {label}");
            reports.push(report(name, &description, &gold, &mut |q| s3.answer(q)));
        }
        let dup = FixtureEngine::build_with_near_copies(
            root,
            Some(embedder.clone()),
            FloorParams::default(),
        )?;
        let embedded = dup.engine.embed_pending()?;
        reports.push(report(
            "S3-dup",
            &format!("S3 over the fixtures plus a near copy of each (one line dropped, pasted as text; {embedded} chunks): the Dup@5 check"),
            &gold,
            &mut |q| dup.answer(q),
        ));
    }
    let s1_dup = FixtureEngine::build_with_near_copies(root, None, FloorParams::default())?;
    reports.push(report(
        "S1-dup",
        "S1 over the fixtures plus a near copy of each: the Dup@5 check without vectors",
        &gold,
        &mut |q| s1_dup.answer(q),
    ));
    let b0 = baseline::TrigramBaseline::build(root)?;
    reports.push(report(
        "B0-lite",
        "BabylonMax-style: trigram FTS5 cascade (phrase, AND, OR), 1,400-char chunks, cap 2 per transcript, no cross-encoder, no dense",
        &gold,
        &mut |q| b0.answer(q),
    ));
    Ok(reports)
}

/// The files each system returns in its top 5 for one question, for judging (pooling): a judge
/// sees the union without knowing which system found what, so the gold favours none of them.
#[derive(Debug, Clone, Serialize)]
pub struct PooledQuestion {
    pub qid: String,
    pub query: String,
    pub files: Vec<String>,
}

/// One hybrid hit with its rank in each list, for studying the fusion outside the engine.
#[derive(Debug, Clone, Serialize)]
pub struct RankedHit {
    pub file: String,
    pub start_s: f64,
    pub end_s: f64,
    pub bm25: Option<u32>,
    pub dense: Option<u32>,
    pub cos: Option<f32>,
    pub coverage: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RankedQuestion {
    pub question: Question,
    pub hits: Vec<RankedHit>,
}

/// The 50 best hybrid hits per question (floor off) with their keyword and dense ranks.
pub fn ranks(root: &Path, embedder: Arc<dyn Embedder>) -> Result<Vec<RankedQuestion>, String> {
    let built = FixtureEngine::build(root, Some(embedder), no_floor())?;
    built.engine.embed_pending()?;
    load_gold(root)?
        .questions
        .into_iter()
        .map(|question| {
            let response = built.engine.search_with(&SearchQuery {
                query: question.query.clone(),
                limit: Some(50),
                max_per_transcript: Some(50),
                ..Default::default()
            })?;
            let hits = response
                .results
                .iter()
                .map(|hit| RankedHit {
                    file: built
                        .files
                        .get(&hit.transcript_id)
                        .cloned()
                        .unwrap_or_default(),
                    start_s: hit.start_ms.unwrap_or(0) as f64 / 1000.0,
                    end_s: hit.end_ms.or(hit.start_ms).unwrap_or(0) as f64 / 1000.0,
                    bm25: hit.bm25_rank,
                    dense: hit.dense_rank,
                    cos: hit.dense_cosine,
                    coverage: hit.term_coverage,
                })
                .collect();
            Ok(RankedQuestion { question, hits })
        })
        .collect()
}

/// Top-5 union of S1-raw, S3-raw (with an embedder) and B0-lite, in file-name order.
pub fn pool(
    root: &Path,
    embedder: Option<Arc<dyn Embedder>>,
) -> Result<Vec<PooledQuestion>, String> {
    let gold = load_gold(root)?;
    let s1 = FixtureEngine::build(root, None, no_floor())?;
    let s3 = match embedder {
        Some(embedder) => {
            let built = FixtureEngine::build(root, Some(embedder), no_floor())?;
            built.engine.embed_pending()?;
            Some(built)
        }
        None => None,
    };
    let b0 = baseline::TrigramBaseline::build(root)?;
    Ok(gold
        .questions
        .iter()
        .map(|q| {
            let mut answers = vec![s1.answer(q), b0.answer(q)];
            answers.extend(s3.as_ref().map(|s| s.answer(q)));
            let files: std::collections::BTreeSet<String> = answers
                .into_iter()
                .flat_map(|a| a.hits.into_iter().take(5).map(|h| h.file))
                .filter(|f| !f.is_empty())
                .collect();
            PooledQuestion {
                qid: q.qid.clone(),
                query: q.query.clone(),
                files: files.into_iter().collect(),
            }
        })
        .collect())
}

/// Markdown table for the results document.
pub fn markdown(reports: &[SystemReport], gold: &GoldSet) -> String {
    let mut out = String::new();
    let answerable = gold.questions.iter().filter(|q| q.answerable).count();
    out.push_str(&format!(
        "Questions: {} ({} answerable, {} unanswerable).\n\n",
        gold.questions.len(),
        answerable,
        gold.questions.len() - answerable
    ));
    out.push_str("| System | Recall@5 | MRR@10 | Refusal (unanswerable) | False refusal (answerable) | Dup@5 | What it is |\n|---|---|---|---|---|---|---|\n");
    for r in reports {
        out.push_str(&format!(
            "| {} | {:.3} | {:.3} | {:.3} | {:.3} | {:.3} | {} |\n",
            r.system,
            r.overall.recall_at_5,
            r.overall.mrr_at_10,
            r.overall.refusal,
            r.overall.false_refusal,
            r.overall.dup_at_5,
            r.description
        ));
    }
    let mut categories: Vec<String> = reports
        .iter()
        .flat_map(|r| r.by_category.keys().cloned())
        .filter(|c| c != "unanswerable")
        .collect();
    categories.sort();
    categories.dedup();
    out.push_str("\nRecall@5 by category (answerable questions):\n\n| Category | n |");
    for r in reports {
        out.push_str(&format!(" {} |", r.system));
    }
    out.push_str("\n|---|---|");
    for _ in reports {
        out.push_str("---|");
    }
    out.push('\n');
    for category in categories {
        let n = reports
            .first()
            .and_then(|r| r.by_category.get(&category))
            .map(|m| m.answerable)
            .unwrap_or(0);
        out.push_str(&format!("| {category} | {n} |"));
        for r in reports {
            let value = r
                .by_category
                .get(&category)
                .map(|m| m.recall_at_5)
                .unwrap_or(0.0);
            out.push_str(&format!(" {value:.3} |"));
        }
        out.push('\n');
    }
    out.push_str("\nBy language (Recall@5 / MRR@10):\n\n| Language |");
    for r in reports {
        out.push_str(&format!(" {} |", r.system));
    }
    out.push_str("\n|---|");
    for _ in reports {
        out.push_str("---|");
    }
    out.push('\n');
    for lang in ["en", "el"] {
        out.push_str(&format!("| {lang} |"));
        for r in reports {
            let m = r.by_language.get(lang).cloned().unwrap_or_default();
            out.push_str(&format!(" {:.3} / {:.3} |", m.recall_at_5, m.mrr_at_10));
        }
        out.push('\n');
    }
    out.push_str("\nMisses (answerable questions without a relevant hit in the top 5):\n\n");
    for r in reports {
        let misses: Vec<String> = r
            .questions
            .iter()
            .filter(|q| q.answerable && q.first_relevant.map(|rank| rank > 5).unwrap_or(true))
            .map(|q| {
                if q.refused {
                    format!("{} (declined)", q.qid)
                } else {
                    q.qid.clone()
                }
            })
            .collect();
        out.push_str(&format!(
            "- {}: {}\n",
            r.system,
            if misses.is_empty() {
                "none".to_string()
            } else {
                misses.join(", ")
            }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_fixtures_exist_and_parse() {
        let root = default_fixture_root();
        let gold = load_gold(&root).unwrap();
        assert!(gold.questions.len() >= 40);
        let files = fixture_files(&root).unwrap();
        assert!(files.len() >= 8);
        for q in &gold.questions {
            for span in &q.gold {
                assert!(root.join(&span.file).is_file(), "{}: {}", q.qid, span.file);
                assert!(span.end > span.start, "{}", q.qid);
            }
            assert_eq!(q.answerable, !q.gold.is_empty(), "{}", q.qid);
        }
    }

    #[test]
    fn relevance_needs_thirty_percent_overlap() {
        let gold = vec![GoldSpan {
            file: "a.txt".into(),
            start: 10.0,
            end: 20.0,
        }];
        let hit = |s: f64, e: f64| ScoredHit {
            file: "a.txt".into(),
            start_s: s,
            end_s: e,
        };
        assert!(relevant(&hit(0.0, 60.0), &gold));
        assert!(relevant(&hit(17.0, 40.0), &gold));
        assert!(!relevant(&hit(19.0, 40.0), &gold));
        assert!(!relevant(
            &ScoredHit {
                file: "b.txt".into(),
                start_s: 0.0,
                end_s: 60.0
            },
            &gold
        ));
        // Untimed transcripts: a gold span without a length names the whole file, only that file.
        let whole = vec![GoldSpan {
            file: "a.txt".into(),
            start: 0.0,
            end: 0.0,
        }];
        assert!(relevant(&hit(0.0, 0.0), &whole));
        assert!(!relevant(
            &ScoredHit {
                file: "b.txt".into(),
                start_s: 0.0,
                end_s: 0.0
            },
            &whole
        ));
    }

    #[test]
    fn keyword_engine_meets_the_public_floor() {
        // Regression gate for the public set (BM25 only; numbers are in eval-results-2026-12-23.md).
        let root = default_fixture_root();
        let gold = load_gold(&root).unwrap();
        let s1 = FixtureEngine::build(&root, None, FloorParams::default()).unwrap();
        let report = report("S1", "", &gold, &mut |q| s1.answer(q));
        assert!(report.overall.recall_at_5 >= 0.75, "{:?}", report.overall);
        assert!(report.overall.refusal >= 0.5, "{:?}", report.overall);
        let b0 = baseline::TrigramBaseline::build(&root).unwrap();
        let baseline = report_for(&gold, &b0);
        assert!(
            report.overall.recall_at_5 >= baseline.overall.recall_at_5,
            "S1 {:?} vs B0 {:?}",
            report.overall,
            baseline.overall
        );
    }

    #[test]
    fn near_copies_never_fill_the_top_five_twice() {
        // ULTRAPLAN 3.11 gate: Dup@5 = 0, here with a near copy of every fixture imported.
        let root = default_fixture_root();
        let gold = load_gold(&root).unwrap();
        let dup =
            FixtureEngine::build_with_near_copies(&root, None, FloorParams::default()).unwrap();
        assert!(
            dup.files.len() > fixture_files(&root).unwrap().len(),
            "the copies were kept as their own transcripts"
        );
        let with_copies = report("S1-dup", "", &gold, &mut |q| dup.answer(q));
        assert_eq!(
            with_copies.overall.dup_at_5, 0.0,
            "{:?}",
            with_copies.overall
        );
        assert!(
            with_copies.overall.recall_at_5 >= 0.75,
            "{:?}",
            with_copies.overall
        );
    }

    fn report_for(gold: &GoldSet, b0: &baseline::TrigramBaseline) -> SystemReport {
        report("B0", "", gold, &mut |q| b0.answer(q))
    }
}
