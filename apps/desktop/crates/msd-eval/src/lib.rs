//! Retrieval evaluation over the public fixtures (`apps/desktop/eval/public`): Recall@5, MRR@10,
//! refusal and false refusal for BM25-only (S1), hybrid (S3, when an embedding model is
//! reachable) and a BabylonMax-style baseline (B0-lite: trigram FTS5 cascade, no dense, no
//! cross-encoder). The private corpus and gold set stay outside the repo (ULTRAPLAN 3.16).

pub mod baseline;
pub mod bench;
pub mod http_embedder;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use msd_engine::{Engine, EngineOptions, EvalSwitches, FloorParams};
use msd_types::api::{SearchQuery, SearchResponse};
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

/// Questions from any file with the layout of `gold.json` (`--gold`).
pub fn load_gold_file(path: &Path) -> Result<GoldSet, String> {
    let raw = std::fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    serde_json::from_slice(&raw).map_err(|err| format!("{}: {err}", path.display()))
}

/// What `msd-eval run` reads and which stages it switches. The default is the app's behaviour
/// over `<fixtures>\gold.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunOptions {
    /// Questions from this file instead of `<fixtures>\gold.json` (`--gold FILE`). Keep it
    /// outside the fixture folder: every other `.json` there is read as a transcript.
    pub gold: Option<PathBuf>,
    /// Skip the MMR reordering (`--no-mmr`).
    pub no_mmr: bool,
    /// Passages kept per transcript instead of the app's 3 (`--cap N`).
    pub cap: Option<u32>,
}

impl RunOptions {
    pub fn load_gold(&self, root: &Path) -> Result<GoldSet, String> {
        match &self.gold {
            Some(path) => load_gold_file(path),
            None => load_gold(root),
        }
    }

    pub fn switches(&self) -> EvalSwitches {
        EvalSwitches {
            mmr: !self.no_mmr,
            ..EvalSwitches::default()
        }
    }

    /// `, MMR off, cap 5` for a report line; empty for the app's behaviour.
    pub fn label(&self) -> String {
        let mut out = String::new();
        if self.no_mmr {
            out.push_str(", MMR off");
        }
        if let Some(cap) = self.cap {
            out.push_str(&format!(", cap {cap} per transcript"));
        }
        if msd_types::models().reranker().is_some() {
            out.push_str(", reranked");
        }
        out
    }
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
    /// Evaluation switches [`FixtureEngine::answer`] searches with (default: the app's).
    pub switches: EvalSwitches,
    /// Per-transcript cap [`FixtureEngine::answer`] asks for (default: the app's 3).
    pub cap: Option<u32>,
    /// Answers in fused order because the reranker failed: their scores are not the reranker's.
    pub unranked: AtomicU32,
}

/// The engine kept the fused order because the reranker did not answer.
fn not_reranked(response: &SearchResponse) -> bool {
    response.rerank_mode == "fast mode"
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
            // `--rerank-url` publishes one the way the app's runtime does.
            reranker: Arc::new(|| msd_types::models().reranker()),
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
        Ok(Self {
            engine,
            files,
            switches: EvalSwitches::default(),
            cap: None,
            unranked: AtomicU32::new(0),
        })
    }

    /// The same engine answering with the run's switches (`--no-mmr`, `--cap`).
    pub fn with(mut self, options: &RunOptions) -> Self {
        self.switches = options.switches();
        self.cap = options.cap;
        self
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
            max_per_transcript: self.cap,
            ..Default::default()
        };
        let response = self.engine.eval_search(&request, &self.switches);
        if response.as_ref().is_ok_and(not_reranked) {
            self.unranked.fetch_add(1, Ordering::Relaxed);
        }
        match response {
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
    options: &RunOptions,
) -> Result<Vec<FeatureRow>, String> {
    let gold = options.load_gold(root)?;
    let has_dense = embedder.is_some();
    let engine = FixtureEngine::build(root, embedder, no_floor())?;
    if has_dense {
        engine.engine.embed_pending()?;
    }
    let mut rows = Vec::new();
    for q in &gold.questions {
        let response = engine
            .engine
            .eval_search(
                &SearchQuery {
                    query: q.query.clone(),
                    limit: Some(50),
                    max_per_transcript: Some(options.cap.unwrap_or(50)),
                    ..Default::default()
                },
                &options.switches(),
            )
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
        kw_bias: 50.0,
        bias: 50.0,
        ..FloorParams::default()
    }
}

/// Run every available system.
pub fn run_all(
    root: &Path,
    embedder: Option<Arc<dyn Embedder>>,
    options: &RunOptions,
) -> Result<Vec<SystemReport>, String> {
    let gold = options.load_gold(root)?;
    let switched = options.label();
    let mut reports = Vec::new();
    // A table that says "reranked" holds reranked answers only.
    let reranked = |engine: &FixtureEngine| match engine.unranked.load(Ordering::Relaxed) {
        0 => Ok(()),
        n => Err(format!(
            "The reranker did not answer {n} searches; nothing was scored."
        )),
    };
    let s1 = FixtureEngine::build(root, None, FloorParams::default())?.with(options);
    reports.push(report(
        "S1",
        &format!("BM25 only (word FTS5, normalized + stemmed), calibrated floor on{switched}"),
        &gold,
        &mut |q| s1.answer(q),
    ));
    reranked(&s1)?;
    let s1_raw = FixtureEngine::build(root, None, no_floor())?.with(options);
    reports.push(report(
        "S1-raw",
        &format!("BM25 only, floor off (ranking only){switched}"),
        &gold,
        &mut |q| s1_raw.answer(q),
    ));
    reranked(&s1_raw)?;
    if let Some(embedder) = embedder {
        let model = embedder.model_id();
        for (name, floor, label) in [
            ("S3", FloorParams::default(), "floor on"),
            ("S3-raw", no_floor(), "floor off (ranking only)"),
        ] {
            let s3 = FixtureEngine::build(root, Some(embedder.clone()), floor)?.with(options);
            let embedded = s3.engine.embed_pending()?;
            let description =
                format!("Hybrid: BM25 + dense ({model}, {embedded} chunks) via coverage-weighted RRF k=20, {label}{switched}");
            reports.push(report(name, &description, &gold, &mut |q| s3.answer(q)));
            reranked(&s3)?;
        }
        let dup = FixtureEngine::build_with_near_copies(
            root,
            Some(embedder.clone()),
            FloorParams::default(),
        )?
        .with(options);
        let embedded = dup.engine.embed_pending()?;
        reports.push(report(
            "S3-dup",
            &format!("S3 over the fixtures plus a near copy of each (one line dropped, pasted as text; {embedded} chunks): the Dup@5 check{switched}"),
            &gold,
            &mut |q| dup.answer(q),
        ));
        reranked(&dup)?;
    }
    let s1_dup =
        FixtureEngine::build_with_near_copies(root, None, FloorParams::default())?.with(options);
    reports.push(report(
        "S1-dup",
        &format!(
            "S1 over the fixtures plus a near copy of each: the Dup@5 check without vectors{switched}"
        ),
        &gold,
        &mut |q| s1_dup.answer(q),
    ));
    reranked(&s1_dup)?;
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
    /// Chunk public id (joins with `--dump-chunks`).
    pub id: String,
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

/// The 50 best hybrid hits per question (floor off) with their keyword and dense ranks. These
/// are final results: de-duplicated, reordered by MMR (unless `--no-mmr`) and capped at 50 per
/// transcript (or `--cap`). [`candidates`] has the lists before those stages.
pub fn ranks(
    root: &Path,
    embedder: Arc<dyn Embedder>,
    options: &RunOptions,
) -> Result<Vec<RankedQuestion>, String> {
    let built = FixtureEngine::build(root, Some(embedder), no_floor())?;
    built.engine.embed_pending()?;
    let switches = options.switches();
    options
        .load_gold(root)?
        .questions
        .into_iter()
        .map(|question| {
            let response = built.engine.eval_search(
                &SearchQuery {
                    query: question.query.clone(),
                    limit: Some(50),
                    max_per_transcript: Some(options.cap.unwrap_or(50)),
                    ..Default::default()
                },
                &switches,
            )?;
            let hits = response
                .results
                .iter()
                .map(|hit| RankedHit {
                    id: hit.id.clone(),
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
    options: &RunOptions,
) -> Result<Vec<PooledQuestion>, String> {
    let gold = options.load_gold(root)?;
    let s1 = FixtureEngine::build(root, None, no_floor())?.with(options);
    let s3 = match embedder {
        Some(embedder) => {
            let built = FixtureEngine::build(root, Some(embedder), no_floor())?.with(options);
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

/// One keyword hit of [`CandidateQuestion`].
#[derive(Debug, Clone, Serialize)]
pub struct KeywordEntry {
    /// Passage public id (joins with `--dump-chunks`).
    pub id: String,
    pub file: String,
    pub transcript_id: String,
    /// 1-based place in the keyword list.
    pub rank: u32,
    /// SQLite FTS5 `bm25()` with the sign turned: higher is better.
    pub bm25: f64,
    /// Share of the query's content stems in the passage or its title (0 to 1).
    pub coverage: f64,
}

/// One dense hit of [`CandidateQuestion`].
#[derive(Debug, Clone, Serialize)]
pub struct DenseEntry {
    pub id: String,
    pub file: String,
    pub transcript_id: String,
    /// 1-based place in the dense list.
    pub rank: u32,
    pub cos: f32,
}

/// One fused candidate of [`CandidateQuestion`].
#[derive(Debug, Clone, Serialize)]
pub struct FusedEntry {
    pub id: String,
    pub file: String,
    pub transcript_id: String,
    pub keyword_rank: Option<u32>,
    pub dense_rank: Option<u32>,
    pub cos: Option<f32>,
    pub coverage: f64,
    /// The fused score the list is ordered by.
    pub score: f64,
}

/// The floor's features as the engine computed them.
#[derive(Debug, Clone, Serialize)]
pub struct FeatureEntry {
    pub max_cos: Option<f32>,
    pub cos_gap: f32,
    pub coverage_top1: f64,
    pub agree5: u32,
    pub query_tokens: u32,
    /// The question is in another language than its closest passage.
    pub foreign: bool,
    /// Passages the question was compared with.
    pub passages: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FinalHit {
    pub id: String,
    pub file: String,
}

/// What the engine answered after every stage: at most 10 passages, best first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FinalAnswer {
    /// Empty when `refused`.
    pub top: Vec<FinalHit>,
    /// `high`, `medium`, `low` or `none`.
    pub confidence: String,
    pub answerability: f64,
    /// `confidence` is `none`: the app says it found no confident match.
    pub refused: bool,
}

/// One question with the engine's candidate lists and final answers (`--candidates`).
#[derive(Debug, Clone, Serialize)]
pub struct CandidateQuestion {
    pub qid: String,
    pub query: String,
    pub category: String,
    pub answerable: bool,
    /// The first language the engine read the question in: its own, or, when its words do not tell,
    /// the most frequent of the library's (such a question is read in all of them).
    pub language: Option<String>,
    /// The query's distinct content stems (what term coverage counts).
    pub stems: Vec<String>,
    pub features: FeatureEntry,
    /// `hybrid`, `partial_hybrid` or `keyword_only`.
    pub search_mode: String,
    /// The keyword search hit its deadline, so the keyword list is incomplete.
    pub keyword_partial: bool,
    /// Keyword list, best first (at most 100).
    pub keyword: Vec<KeywordEntry>,
    /// Dense list, best first (at most 100).
    pub dense: Vec<DenseEntry>,
    /// Fused list in fused order (at most 100), before reranking, the floors, de-duplication,
    /// MMR and the per-transcript cap.
    pub fused: Vec<FusedEntry>,
    /// The app's answer: calibrated floor on.
    pub final_floor_on: FinalAnswer,
    /// Floor off (ranking only): what the report's `S3-raw` line scores.
    pub final_floor_off: FinalAnswer,
    /// Floor off and MMR off.
    pub final_mmr_off: FinalAnswer,
}

/// Every question of the gold file with the engine's keyword, dense and fused lists, the floor
/// features and three final answers. One engine answers all of it: the floor is switched per
/// search, which is the same as building the engine with that floor.
pub fn candidates(
    root: &Path,
    embedder: Option<Arc<dyn Embedder>>,
    options: &RunOptions,
) -> Result<Vec<CandidateQuestion>, String> {
    let gold = options.load_gold(root)?;
    let has_dense = embedder.is_some();
    let built = FixtureEngine::build(root, embedder, FloorParams::default())?;
    if has_dense {
        built.engine.embed_pending()?;
    }
    let file = |transcript_id: &str| built.files.get(transcript_id).cloned().unwrap_or_default();
    let floor_on = options.switches();
    let floor_off = EvalSwitches {
        floor: Some(no_floor()),
        ..floor_on
    };
    let mmr_off = EvalSwitches {
        mmr: false,
        floor: Some(no_floor()),
    };
    gold.questions
        .iter()
        .map(|question| {
            let request = SearchQuery {
                query: question.query.clone(),
                limit: Some(10),
                max_per_transcript: options.cap,
                ..Default::default()
            };
            let lists = built.engine.eval_candidates(&request)?;
            let answer = |switches: &EvalSwitches| -> Result<FinalAnswer, String> {
                let response = built.engine.eval_search(&request, switches)?;
                if not_reranked(&response) {
                    return Err(format!("{}: the reranker did not answer", question.qid));
                }
                Ok(FinalAnswer {
                    top: response
                        .results
                        .iter()
                        .map(|hit| FinalHit {
                            id: hit.id.clone(),
                            file: file(&hit.transcript_id),
                        })
                        .collect(),
                    refused: response.confidence == "none",
                    confidence: response.confidence,
                    answerability: response.answerability,
                })
            };
            Ok(CandidateQuestion {
                qid: question.qid.clone(),
                query: question.query.clone(),
                category: question.category.clone(),
                answerable: question.answerable,
                language: lists.language,
                stems: lists.content_stems,
                features: FeatureEntry {
                    max_cos: lists.features.max_cos,
                    cos_gap: lists.features.cos_gap,
                    coverage_top1: lists.features.coverage_top1,
                    agree5: lists.features.agree5,
                    query_tokens: lists.features.query_tokens,
                    foreign: lists.features.foreign,
                    passages: lists.features.passages,
                },
                search_mode: lists.search_mode,
                keyword_partial: lists.keyword_partial,
                keyword: lists
                    .keyword
                    .into_iter()
                    .map(|hit| KeywordEntry {
                        file: file(&hit.transcript_id),
                        id: hit.id,
                        transcript_id: hit.transcript_id,
                        rank: hit.rank,
                        bm25: hit.bm25,
                        coverage: hit.coverage,
                    })
                    .collect(),
                dense: lists
                    .dense
                    .into_iter()
                    .map(|hit| DenseEntry {
                        file: file(&hit.transcript_id),
                        id: hit.id,
                        transcript_id: hit.transcript_id,
                        rank: hit.rank,
                        cos: hit.cos,
                    })
                    .collect(),
                fused: lists
                    .fused
                    .into_iter()
                    .map(|hit| FusedEntry {
                        file: file(&hit.transcript_id),
                        id: hit.id,
                        transcript_id: hit.transcript_id,
                        keyword_rank: hit.keyword_rank,
                        dense_rank: hit.dense_rank,
                        cos: hit.cos,
                        coverage: hit.coverage,
                        score: hit.score,
                    })
                    .collect(),
                final_floor_on: answer(&floor_on)?,
                final_floor_off: answer(&floor_off)?,
                final_mmr_off: answer(&mmr_off)?,
            })
        })
        .collect()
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
    for lang in msd_types::Lang::ALL.map(msd_types::Lang::code) {
        if !reports.iter().any(|r| r.by_language.contains_key(lang)) {
            continue;
        }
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

    /// The invented Spanish, German, French and Portuguese talks (`eval/languages`), by words
    /// alone: the meaning search, which reads every language, only adds to this.
    #[test]
    fn keyword_engine_finds_answers_in_the_other_languages() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../eval/languages");
        let held_out = root.with_file_name("languages-held-out.json");
        let engine = FixtureEngine::build(&root, None, FloorParams::default()).unwrap();
        let mut gold = load_gold(&root).unwrap();
        // The held-out questions are for the final reading with the real search model: here only
        // their files are checked, so that no choice is ever made on them.
        let kept = load_gold_file(&held_out).unwrap();
        for q in gold.questions.iter().chain(&kept.questions) {
            for span in &q.gold {
                assert!(root.join(&span.file).is_file(), "{}: {}", q.qid, span.file);
            }
        }
        gold.questions.retain(|q| q.category != "cross_lingual");
        let report = report("S1", "", &gold, &mut |q| engine.answer(q));
        for (lang, own) in &report.by_language {
            // Without the search model a question must share words with its passage.
            assert!(own.recall_at_5 >= 0.5, "{lang}: {own:?}");
        }
        assert!(report.overall.refusal >= 0.5, "{:?}", report.overall);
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

    /// Bag-of-words embedder, so the hybrid path runs without a model.
    struct WordBag;

    fn bag(text: &str) -> Vec<f32> {
        let mut values = vec![0.0f32; 96];
        for word in text
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| word.chars().count() > 2)
        {
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            for b in word.to_lowercase().as_bytes() {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            values[(h % 96) as usize] += 1.0;
        }
        values
    }

    impl Embedder for WordBag {
        fn model_id(&self) -> String {
            "word-bag-96".into()
        }
        fn dim(&self) -> usize {
            96
        }
        fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            Ok(texts.iter().map(|text| bag(text)).collect())
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            Ok(bag(text))
        }
    }

    fn files_of(answer: &FinalAnswer) -> Vec<String> {
        answer.top.iter().map(|hit| hit.file.clone()).collect()
    }

    fn hit_files(answer: &Answer) -> Vec<String> {
        answer.hits.iter().map(|hit| hit.file.clone()).collect()
    }

    #[test]
    fn candidates_hold_the_lists_and_the_answers_the_report_scores() {
        let root = default_fixture_root();
        let gold = load_gold(&root).unwrap();
        let embedder: Arc<dyn Embedder> = Arc::new(WordBag);
        let rows = candidates(&root, Some(embedder.clone()), &RunOptions::default()).unwrap();
        assert_eq!(rows.len(), gold.questions.len());
        // The report's systems: S3 (floor on) and S3-raw (an engine built with the floor off).
        let s3 =
            FixtureEngine::build(&root, Some(embedder.clone()), FloorParams::default()).unwrap();
        s3.engine.embed_pending().unwrap();
        let s3_raw = FixtureEngine::build(&root, Some(embedder), no_floor()).unwrap();
        s3_raw.engine.embed_pending().unwrap();
        let no_mmr = RunOptions {
            no_mmr: true,
            ..Default::default()
        };
        let mut mmr_moved = 0;
        for (row, question) in rows.iter().zip(&gold.questions) {
            assert_eq!(row.qid, question.qid);
            assert_eq!(row.answerable, question.answerable);
            assert_eq!(row.search_mode, "hybrid", "{}", row.qid);
            assert!(!row.keyword_partial, "{}", row.qid);
            assert!(!row.dense.is_empty(), "{}", row.qid);
            assert!(row.fused.len() <= 100 && row.keyword.len() <= 100 && row.dense.len() <= 100);
            assert_eq!(row.features.query_tokens as usize, row.stems.len());
            // Every fused candidate comes from one of the two lists, with that list's numbers.
            for fused in &row.fused {
                assert!(!fused.file.is_empty(), "{}", row.qid);
                if let Some(rank) = fused.keyword_rank {
                    assert_eq!(row.keyword[rank as usize - 1].id, fused.id);
                }
                if let Some(rank) = fused.dense_rank {
                    assert_eq!(row.dense[rank as usize - 1].id, fused.id);
                }
                assert!(fused.keyword_rank.is_some() || fused.dense_rank.is_some());
            }
            for pair in row.fused.windows(2) {
                assert!(pair[0].score >= pair[1].score, "{}", row.qid);
            }
            // The final answers are the ones the report scores.
            let on = s3.answer(question);
            assert_eq!(row.final_floor_on.refused, on.refused, "{}", row.qid);
            assert_eq!(files_of(&row.final_floor_on), hit_files(&on), "{}", row.qid);
            let off = s3_raw.answer(question);
            assert!(!row.final_floor_off.refused || row.fused.is_empty());
            assert_eq!(
                files_of(&row.final_floor_off),
                hit_files(&off),
                "{}",
                row.qid
            );
            // MMR off: the fused order, less duplicates and the fourth passage of a transcript.
            let mut expected = Vec::new();
            for fused in &row.fused {
                if row.final_mmr_off.top.iter().any(|hit| hit.id == fused.id) {
                    expected.push(fused.id.clone());
                }
            }
            let got: Vec<String> = row.final_mmr_off.top.iter().map(|h| h.id.clone()).collect();
            assert_eq!(got, expected, "{}", row.qid);
            if row.final_mmr_off.top != row.final_floor_off.top {
                mmr_moved += 1;
            }
        }
        assert!(
            mmr_moved > 0,
            "MMR changes at least one top 10 of the public set"
        );
        // `--no-mmr` moves the two switched answers onto the MMR-off one.
        let again: Arc<dyn Embedder> = Arc::new(WordBag);
        let switched = candidates(&root, Some(again), &no_mmr).unwrap();
        for (row, plain) in switched.iter().zip(&rows) {
            assert_eq!(row.final_floor_off, plain.final_mmr_off, "{}", row.qid);
            assert_eq!(row.final_mmr_off, plain.final_mmr_off, "{}", row.qid);
        }
    }

    #[test]
    fn another_gold_file_and_another_cap() {
        let root = default_fixture_root();
        let gold = load_gold(&root).unwrap();
        let dir = std::env::temp_dir().join(format!("msd-eval-gold-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two-questions.json");
        let first_two: Vec<&Question> = gold
            .questions
            .iter()
            .filter(|q| q.answerable)
            .take(2)
            .collect();
        let two = serde_json::json!({ "version": gold.version, "questions": first_two });
        std::fs::write(&path, two.to_string()).unwrap();
        let options = RunOptions {
            gold: Some(path),
            cap: Some(1),
            ..Default::default()
        };
        assert_eq!(options.label(), ", cap 1 per transcript");
        assert_eq!(RunOptions::default().label(), "");
        let rows = candidates(&root, None, &options).unwrap();
        assert_eq!(rows.len(), 2);
        for row in &rows {
            assert_eq!(row.search_mode, "keyword_only");
            assert!(row.dense.is_empty());
            // Keyword only: the fused list is the keyword list.
            let keyword: Vec<&str> = row.keyword.iter().map(|k| k.id.as_str()).collect();
            let fused: Vec<&str> = row.fused.iter().map(|f| f.id.as_str()).collect();
            assert_eq!(keyword, fused);
            // Cap 1: no file twice.
            let mut seen = std::collections::HashSet::new();
            assert!(row.final_floor_off.top.iter().all(|h| seen.insert(&h.file)));
        }
        let reports = run_all(&root, None, &options).unwrap();
        assert_eq!(reports[0].overall.answerable, 2);
        assert!(reports[0].description.ends_with(", cap 1 per transcript"));
        assert!(load_gold_file(&dir.join("missing.json")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
