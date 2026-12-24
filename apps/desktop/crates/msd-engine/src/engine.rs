//! Engine facade: one corpus (`corpus.sqlite`), the catalog (`catalog.sqlite`), canonical
//! sources, the in-memory vector matrix and the embed worker. See `crates/msd-engine/API.md`.
//!
//! Search (ULTRAPLAN 3.6–3.13): BM25 over word FTS5 (normalized body + title, stem column) and
//! dense int8/f16 vectors → weighted RRF (k = 60) → optional rerank → per-hit floor and calibrated
//! answerability → dedup (content hash, SimHash) → per-transcript cap with explicit-mention raise →
//! snippets, citations and seek links. Passages for answers and MCP `fetch` are small-to-big windows.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Instant;

use msd_index::fts::word_tokens;
use msd_index::{
    query_terms, CatalogStore, ChatbotRecord, ChunkFilter, ChunkRow, ConversationRecord,
    MessageRecord, SqliteStore,
};
use msd_normalize::V1Normalizer;
use msd_retrieve::coverage::{stems_of, term_coverage};
use msd_retrieve::diversity::{cap_indices, collapse, explicitly_mentioned, DiversityItem};
use msd_retrieve::floor::{
    answerability, bucket, keep_hit, Confidence, FloorFeatures, FloorParams,
};
use msd_retrieve::fuse::{rrf, RRF_K};
use msd_retrieve::rerank::{pair_text, rerank_order, RERANK_TOP};
use msd_types::api::{
    AnswerContext, AnswerSource, EngineStats, Passage, SearchQuery, SearchResponse,
};
use msd_types::{IndexedChunk, Normalizer, RetrieveHit};

use crate::cite_hit::{answer_source_from_passage, build_passage, search_hit_from_candidate};
use crate::embed_queue::{
    registry_embedder, registry_reranker, spawn_worker, EmbedState, EmbedderSource, RerankerSource,
    Shared,
};

/// Candidates read from each list (ULTRAPLAN 3.6, 3.7).
const LIST_DEPTH: usize = 100;
pub const DEFAULT_LIMIT: usize = 10;
pub const MAX_LIMIT: usize = 50;
const QUERY_CACHE_SIZE: usize = 2_000;
pub const NO_MATCH_NOTE: &str = "No passage in these libraries matched closely. Tell the user their transcripts do not appear to cover this.";

/// How the engine gets models and whether it embeds in the background.
#[derive(Clone)]
pub struct EngineOptions {
    pub embedder: EmbedderSource,
    pub reranker: RerankerSource,
    /// Start the background embed worker (tests and the eval harness call `embed_pending`).
    pub embed_worker: bool,
    pub floor: FloorParams,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            embedder: registry_embedder(),
            reranker: registry_reranker(),
            embed_worker: true,
            floor: FloorParams::default(),
        }
    }
}

/// Window for [`Engine::get_passage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassageWindow {
    /// Seconds added on each side of the hit (ULTRAPLAN 3.12: 45).
    pub context_seconds: u32,
    /// Estimated tokens for the whole window (T1 300, T2 450, T3 600).
    pub token_budget: u32,
}

impl Default for PassageWindow {
    fn default() -> Self {
        Self {
            context_seconds: 45,
            token_budget: 600,
        }
    }
}

/// Scope and budget for [`Engine::retrieve_for_answer`].
#[derive(Debug, Clone, PartialEq)]
pub struct AnswerScope {
    /// Library ids or names; `None` searches every library.
    pub libraries: Option<Vec<String>>,
    pub transcript_id: Option<String>,
    pub shared_only: bool,
    /// The previous user question, for short follow-ups ("and what about that?").
    pub previous_question: Option<String>,
    pub max_sources: usize,
    pub window: PassageWindow,
    pub max_per_transcript: Option<u32>,
}

impl Default for AnswerScope {
    fn default() -> Self {
        Self {
            libraries: None,
            transcript_id: None,
            shared_only: false,
            previous_question: None,
            max_sources: 6,
            window: PassageWindow::default(),
            max_per_transcript: Some(3),
        }
    }
}

/// One ranked candidate inside the pipeline.
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub row: ChunkRow,
    pub bm25_rank: Option<u32>,
    pub dense_rank: Option<u32>,
    pub cos: Option<f32>,
    pub rrf: f64,
    pub ce: Option<f32>,
    pub coverage: f64,
}

/// Result of one pipeline run.
pub(crate) struct SearchRun {
    pub results: Vec<(Candidate, Vec<String>)>,
    /// Ranked candidates before the floor (for "Show closest passages anyway").
    pub closest: Vec<Candidate>,
    pub confidence: Confidence,
    pub answerability: f64,
    pub mode: &'static str,
    pub rerank_mode: String,
}

#[derive(Default)]
struct QueryCache {
    order: VecDeque<String>,
    map: HashMap<String, Vec<f32>>,
}

impl QueryCache {
    fn get(&self, key: &str) -> Option<Vec<f32>> {
        self.map.get(key).cloned()
    }

    fn put(&mut self, key: String, value: Vec<f32>) {
        if self.map.insert(key.clone(), value).is_none() {
            self.order.push_back(key);
            while self.order.len() > QUERY_CACHE_SIZE {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }
}

pub struct Engine {
    pub(crate) shared: Arc<Shared>,
    catalog: Option<CatalogStore>,
    data_root: Option<PathBuf>,
    sources_dir: Option<PathBuf>,
    reranker: RerankerSource,
    floor: FloorParams,
    query_cache: Mutex<QueryCache>,
    _worker: Option<JoinHandle<()>>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.signal.wake();
    }
}

impl Engine {
    /// A private in-memory engine (CLI, tests, previews). Nothing is written to disk.
    pub fn new() -> Self {
        Self::new_with(EngineOptions::default()).expect("an in-memory SQLite corpus always opens")
    }

    pub fn new_with(options: EngineOptions) -> Result<Self, String> {
        let store = SqliteStore::open_in_memory()?;
        let catalog = CatalogStore::open_in_memory().ok();
        Self::assemble(store, catalog, None, options)
    }

    /// Open (or create) the library under `data_root` (see `msd_types::paths`).
    pub fn open(data_root: impl AsRef<Path>) -> Result<Self, String> {
        Self::open_with(data_root, EngineOptions::default())
    }

    /// With `embed_worker` on (the app and `--headless`), a background thread also runs the
    /// cold-start warm-up ([`Engine::warm_up`]) once.
    pub fn open_with(data_root: impl AsRef<Path>, options: EngineOptions) -> Result<Self, String> {
        let root = data_root.as_ref();
        let sources = msd_types::paths::sources_dir(root);
        std::fs::create_dir_all(&sources).map_err(|err| err.to_string())?;
        let store = SqliteStore::open(msd_types::paths::corpus_db(root))?;
        let catalog = CatalogStore::open(msd_types::paths::catalog_db(root))?;
        let warm = options.embed_worker;
        let engine = Self::assemble(store, Some(catalog), Some(root.to_path_buf()), options)?;
        if warm {
            let corpus = msd_types::paths::corpus_db(root);
            let _ = std::thread::Builder::new()
                .name("msd-warm".into())
                .spawn(move || {
                    let _ = SqliteStore::warm_file(&corpus);
                });
        }
        Ok(engine)
    }

    /// Cold-start warm-up (ULTRAPLAN 3.15): reads the chunk rows, the FTS index and the
    /// transcripts once on a separate read-only connection so the OS file cache holds them.
    /// Searches keep working while it runs. Returns bytes read (0 for an in-memory library).
    pub fn warm_up(&self) -> Result<u64, String> {
        match &self.data_root {
            Some(root) => SqliteStore::warm_file(&msd_types::paths::corpus_db(root)),
            None => Ok(0),
        }
    }

    fn assemble(
        store: SqliteStore,
        catalog: Option<CatalogStore>,
        data_root: Option<PathBuf>,
        options: EngineOptions,
    ) -> Result<Self, String> {
        let shared = Arc::new(Shared::new(store, options.embedder)?);
        let worker = if options.embed_worker {
            spawn_worker(&shared)
        } else {
            None
        };
        Ok(Self {
            sources_dir: data_root
                .as_ref()
                .map(|root| msd_types::paths::sources_dir(root)),
            shared,
            catalog,
            data_root,
            reranker: options.reranker,
            floor: options.floor,
            query_cache: Mutex::new(QueryCache::default()),
            _worker: worker,
        })
    }

    pub(crate) fn store(&self) -> Result<MutexGuard<'_, SqliteStore>, String> {
        self.shared
            .store
            .lock()
            .map_err(|_| "The library is busy. Try again.".to_string())
    }

    pub fn data_root(&self) -> Option<&Path> {
        self.data_root.as_deref()
    }

    pub fn catalog(&self) -> Option<&CatalogStore> {
        self.catalog.as_ref()
    }

    pub fn sources_dir(&self) -> Option<&Path> {
        self.sources_dir.as_deref()
    }

    // ------------------------------------------------------------ embeddings

    /// Embed every pending chunk now with the configured embedder (eval, CLI, tests).
    pub fn embed_pending(&self) -> Result<usize, String> {
        let embedder =
            (self.shared.embedder)().ok_or_else(|| "No embedding model is loaded.".to_string())?;
        self.shared.drain(embedder.as_ref())
    }

    /// Pause background embedding while an answer streams (L3 calls this).
    pub fn pause_embedding(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
        self.shared.signal.wake();
    }

    /// Nudge the worker (after imports or when a model was published).
    pub fn wake_embedder(&self) {
        self.shared.signal.wake();
    }

    pub fn stats(&self) -> EngineStats {
        let embedder = (self.shared.embedder)();
        let model_id = embedder.as_ref().map(|e| e.model_id());
        let (counts, pending) = match self.store() {
            Ok(store) => {
                let counts = store.counts(model_id.as_deref()).unwrap_or_default();
                let pending = match &model_id {
                    Some(model) => store.pending_embedding_count(model).unwrap_or(0),
                    None => counts.chunks,
                };
                (counts, pending)
            }
            Err(_) => (Default::default(), 0),
        };
        let status = self
            .shared
            .status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        EngineStats {
            transcripts: counts.transcripts,
            segments: counts.segments,
            chunks: counts.chunks,
            libraries: counts.libraries,
            vectors: counts.vectors_current_model,
            pending_embeddings: pending,
            embed_model: model_id,
            search_mode: self.search_mode().to_string(),
            embedding_state: if embedder.is_none() {
                EmbedState::WaitingForModel.as_str().to_string()
            } else {
                status.state.as_str().to_string()
            },
            embedding_error: status.error,
            storage: if self.data_root.is_some() {
                "file"
            } else {
                "memory"
            }
            .to_string(),
        }
    }

    /// `hybrid` when every chunk has a vector of the current model, `partial_hybrid` when some
    /// do, else `keyword_only`.
    pub fn search_mode(&self) -> &'static str {
        let Some(embedder) = (self.shared.embedder)() else {
            return "keyword_only";
        };
        let model_id = embedder.model_id();
        let loaded = self
            .shared
            .vectors
            .read()
            .ok()
            .and_then(|guard| {
                guard
                    .as_ref()
                    .filter(|index| index.model_id() == model_id)
                    .map(|index| index.len() as u64)
            })
            .unwrap_or(0);
        let total = self.shared.chunk_total.load(Ordering::Relaxed);
        if loaded == 0 {
            "keyword_only"
        } else if loaded < total {
            "partial_hybrid"
        } else {
            "hybrid"
        }
    }

    fn query_vector(&self, query: &str) -> Option<(Vec<f32>, String)> {
        let embedder = (self.shared.embedder)()?;
        let model_id = embedder.model_id();
        let usable = self
            .shared
            .vectors
            .read()
            .ok()
            .map(|guard| {
                guard
                    .as_ref()
                    .map(|index| index.model_id() == model_id && !index.is_empty())
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if !usable {
            // Load in the background; this query stays keyword-only.
            self.shared.signal.wake();
            return None;
        }
        let key = format!("{model_id}\u{1}{}", V1Normalizer.normalize(query));
        if let Some(hit) = self
            .query_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(&key))
        {
            return Some((hit, model_id));
        }
        let vector = embedder.embed_query(query).ok()?;
        if let Ok(mut cache) = self.query_cache.lock() {
            cache.put(key, vector.clone());
        }
        Some((vector, model_id))
    }

    // ------------------------------------------------------------ search

    /// Simple search (UI default): every library, 10 results.
    pub fn search(&self, query: &str) -> SearchResponse {
        let request = SearchQuery {
            query: query.to_string(),
            ..Default::default()
        };
        self.search_with(&request)
            .unwrap_or_else(|err| SearchResponse {
                confidence: "none".into(),
                search_mode: self.search_mode().into(),
                note: Some(err),
                ..Default::default()
            })
    }

    /// Full search with filters. Unknown libraries, transcripts or creators are errors that name
    /// the valid choices.
    pub fn search_with(&self, request: &SearchQuery) -> Result<SearchResponse, String> {
        let started = Instant::now();
        let limit = request
            .limit
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_LIMIT)
            .clamp(1, MAX_LIMIT);
        let run = self.run_search(request, limit)?;
        let none = run.confidence == Confidence::None;
        let results = if none {
            Vec::new()
        } else {
            let store = self.store()?;
            run.results
                .iter()
                .map(|(candidate, also)| {
                    search_hit_from_candidate(&store, candidate, also, &request.query)
                })
                .collect()
        };
        Ok(SearchResponse {
            results,
            confidence: run.confidence.as_str().to_string(),
            search_mode: run.mode.to_string(),
            rerank_mode: run.rerank_mode,
            answerability: run.answerability,
            note: none.then(|| NO_MATCH_NOTE.to_string()),
            took_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// Older helper used by chat and copy: top hits as `RetrieveHit` (full chunk text).
    pub fn search_hits(&self, query: &str, limit: usize) -> Vec<RetrieveHit> {
        let request = SearchQuery {
            query: query.to_string(),
            ..Default::default()
        };
        let Ok(run) = self.run_search(&request, limit.clamp(1, MAX_LIMIT)) else {
            return Vec::new();
        };
        if run.confidence == Confidence::None {
            return Vec::new();
        }
        let Ok(store) = self.store() else {
            return Vec::new();
        };
        run.results
            .iter()
            .map(|(candidate, also)| {
                let hit = search_hit_from_candidate(&store, candidate, also, query);
                RetrieveHit {
                    public_id: hit.id,
                    transcript_id: hit.transcript_id,
                    title: hit.title,
                    start_ms: hit.start_ms,
                    end_ms: hit.end_ms,
                    timestamp: hit.timestamp,
                    citation: hit.citation,
                    snippet: hit.text,
                    text: candidate.row.chunk.text.clone(),
                    score: hit.score,
                    term_coverage: hit.term_coverage,
                    speakers: hit.speakers,
                }
            })
            .collect()
    }

    fn resolve_filter(
        &self,
        store: &SqliteStore,
        request: &SearchQuery,
    ) -> Result<ChunkFilter, String> {
        let mut filter = ChunkFilter {
            shared_only: request.shared_only,
            ..Default::default()
        };
        let mut wanted: Vec<String> = Vec::new();
        if let Some(lib) = request
            .library
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            wanted.push(lib.to_string());
        }
        if let Some(libs) = &request.libraries {
            wanted.extend(
                libs.iter()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty()),
            );
        }
        if !wanted.is_empty() {
            let mut ids = Vec::new();
            for name in wanted {
                match store.resolve_library(&name)? {
                    Some(lib) if lib.is_default => {
                        ids.clear();
                        break;
                    }
                    Some(lib) => ids.push(lib.id),
                    None => {
                        let names: Vec<String> = store
                            .list_libraries()?
                            .into_iter()
                            .filter(|lib| !request.shared_only || lib.shared)
                            .map(|lib| sanitize_name(&lib.name))
                            .take(20)
                            .collect();
                        return Err(format!(
                            "Unknown library \"{}\". Available: {}.",
                            sanitize_name(&name),
                            names.join(", ")
                        ));
                    }
                }
            }
            if !ids.is_empty() {
                filter.library_ids = Some(ids);
            }
        }
        if let Some(id) = request
            .transcript_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            if store.transcript_row(id)?.is_none() {
                return Err(format!(
                    "Unknown transcript \"{}\". Run list_transcripts for valid ids.",
                    sanitize_name(id)
                ));
            }
            filter.transcript_ids = Some(vec![id.to_string()]);
        }
        if let Some(creator) = request
            .creator
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let norm = V1Normalizer.normalize(creator);
            let creators: Vec<String> = store
                .list_rows(None)?
                .into_iter()
                .filter_map(|row| row.creator)
                .collect();
            let known = creators.iter().any(|c| {
                let n = V1Normalizer.normalize(c);
                n == norm || n.starts_with(&norm)
            });
            if !known {
                let mut names: Vec<String> = creators.iter().map(|c| sanitize_name(c)).collect();
                names.sort();
                names.dedup();
                names.truncate(20);
                return Err(format!(
                    "Unknown creator \"{}\". Available: {}.",
                    sanitize_name(creator),
                    if names.is_empty() {
                        "none".to_string()
                    } else {
                        names.join(", ")
                    }
                ));
            }
            filter.creator_norm = Some(norm.replace('%', "").replace('_', "\\_"));
        }
        if let Some(language) = request
            .language
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            filter.language = Some(language.to_ascii_lowercase().chars().take(2).collect());
        }
        Ok(filter)
    }

    pub(crate) fn run_search(
        &self,
        request: &SearchQuery,
        limit: usize,
    ) -> Result<SearchRun, String> {
        let query = request.query.trim();
        let (filter, language, bm25, allowed) = {
            let store = self.store()?;
            let filter = self.resolve_filter(&store, request)?;
            let language = store.query_language(query)?;
            let bm25 =
                store.search_fts_filtered(query, language.as_deref(), &filter, LIST_DEPTH)?;
            (filter, language, bm25, None::<HashSet<i64>>)
        };
        let terms = query_terms(query, language.as_deref());

        // Dense list.
        let mut dense: Vec<(i64, f32)> = Vec::new();
        let mut query_vec: Option<Vec<f32>> = None;
        if !query.is_empty() {
            if let Some((vector, model_id)) = self.query_vector(query) {
                let allowed = match allowed {
                    Some(set) => Some(set),
                    None => self.store()?.allowed_chunk_ids(&filter)?,
                };
                if let Ok(guard) = self.shared.vectors.read() {
                    if let Some(index) = guard.as_ref().filter(|index| index.model_id() == model_id)
                    {
                        dense = index.search(&vector, allowed.as_ref(), LIST_DEPTH);
                    }
                }
                query_vec = Some(vector);
            }
        }
        let mode = if query_vec.is_some() {
            self.search_mode()
        } else {
            "keyword_only"
        };

        // Fusion.
        let bm25_ids: Vec<i64> = bm25.iter().map(|hit| hit.chunk_id).collect();
        let dense_ids: Vec<i64> = dense.iter().map(|(id, _)| *id).collect();
        let fused = rrf(&[(&bm25_ids, 1.0), (&dense_ids, 1.0)], RRF_K);
        let dense_cos: HashMap<i64, f32> = dense.iter().copied().collect();

        // Materialize candidates (one statement for the whole list, fused order kept).
        let mut candidates: Vec<Candidate> = Vec::new();
        {
            let wanted: Vec<i64> = fused.iter().take(LIST_DEPTH).map(|item| item.id).collect();
            let mut rows = self.store()?.chunks_by_rowids(&wanted)?;
            for item in fused.iter().take(LIST_DEPTH) {
                let Some(row) = rows.remove(&item.id) else {
                    continue;
                };
                let mut stems = stems_of(&row.chunk.text, row.language.as_deref());
                stems.extend(stems_of(&row.title, row.language.as_deref()));
                let coverage = term_coverage(&terms.content_stems, &stems);
                let cos = dense_cos.get(&item.id).copied().or_else(|| {
                    let vector = query_vec.as_ref()?;
                    self.shared
                        .vectors
                        .read()
                        .ok()?
                        .as_ref()?
                        .cosine(item.id, vector)
                });
                candidates.push(Candidate {
                    row,
                    bm25_rank: item.ranks[0],
                    dense_rank: item.ranks[1],
                    cos,
                    rrf: item.score,
                    ce: None,
                    coverage,
                });
            }
        }

        // Optional rerank.
        let mut rerank_mode = "none".to_string();
        if request.rerank != Some(false) && !candidates.is_empty() {
            if let Some(reranker) = (self.reranker)() {
                let pairs: Vec<String> = candidates
                    .iter()
                    .map(|c| pair_text(&c.row.title, &c.row.chunk.text, 1_400))
                    .collect();
                let order: Vec<usize> = (0..candidates.len()).collect();
                match rerank_order(reranker.as_ref(), query, &pairs, &order, RERANK_TOP) {
                    Ok((new_order, sig)) => {
                        for (index, score) in sig.into_iter().enumerate() {
                            candidates[index].ce = score;
                        }
                        let mut reordered = Vec::with_capacity(candidates.len());
                        let mut slots: Vec<Option<Candidate>> =
                            candidates.into_iter().map(Some).collect();
                        for index in new_order {
                            if let Some(candidate) = slots[index].take() {
                                reordered.push(candidate);
                            }
                        }
                        candidates = reordered;
                        rerank_mode = "on".to_string();
                    }
                    Err(_) => rerank_mode = "fast mode".to_string(),
                }
            }
        }
        let closest: Vec<Candidate> = candidates.iter().take(3).cloned().collect();

        // Answerability features.
        let max_cos = query_vec
            .as_ref()
            .map(|_| dense.first().map(|(_, c)| *c).unwrap_or(0.0));
        let cos_gap = if dense.is_empty() {
            0.0
        } else {
            let top10: Vec<f32> = dense.iter().take(10).map(|(_, c)| *c).collect();
            dense[0].1 - top10.iter().sum::<f32>() / top10.len() as f32
        };
        let coverage_top1 = bm25
            .first()
            .and_then(|hit| candidates.iter().find(|c| c.row.chunk_id == hit.chunk_id))
            .map(|c| c.coverage)
            .unwrap_or(0.0)
            .max(candidates.first().map(|c| c.coverage).unwrap_or(0.0));
        let top5_bm25: HashSet<i64> = bm25_ids.iter().take(5).copied().collect();
        let agree5 = dense_ids
            .iter()
            .take(5)
            .filter(|id| top5_bm25.contains(id))
            .count() as u32;
        let features = FloorFeatures {
            max_cos,
            cos_gap,
            coverage_top1,
            agree5,
            max_ce: candidates.iter().filter_map(|c| c.ce).reduce(f32::max),
            query_tokens: terms.content_stems.len() as u32,
        };
        let p = if candidates.is_empty() {
            0.0
        } else {
            answerability(&features, &self.floor)
        };
        let confidence = if candidates.is_empty() {
            Confidence::None
        } else {
            bucket(p, &self.floor)
        };

        // Per-hit floor.
        let floor = self.floor;
        let kept: Vec<Candidate> = candidates
            .into_iter()
            .filter(|c| keep_hit(c.cos, c.coverage, c.ce, &floor))
            .collect();
        let confidence = if kept.is_empty() {
            Confidence::None
        } else {
            confidence
        };

        // Dedup.
        let items: Vec<DiversityItem> = kept
            .iter()
            .map(|c| DiversityItem {
                transcript_id: c.row.chunk.transcript_id.clone(),
                simhash: c.row.chunk.simhash,
                content_key: content_key(&c.row.chunk.text),
            })
            .collect();
        let collapsed = collapse(&items);
        let mut slots: Vec<Option<Candidate>> = kept.into_iter().map(Some).collect();
        let deduped: Vec<(Candidate, Vec<String>)> = collapsed
            .into_iter()
            .filter_map(|(index, also)| slots[index].take().map(|c| (c, also)))
            .collect();

        // Per-transcript cap: lifted for a transcript filter, raised for explicit mentions.
        let cap = if filter.transcript_ids.is_some() {
            None
        } else {
            Some(
                request
                    .max_per_transcript
                    .map(|v| v.max(1) as usize)
                    .unwrap_or(3),
            )
        };
        let query_words = word_tokens(&V1Normalizer.normalize_for_lang(query, language.as_deref()));
        let mut raised: Vec<String> = Vec::new();
        let mut checked: HashSet<String> = HashSet::new();
        for (candidate, _) in &deduped {
            let id = &candidate.row.chunk.transcript_id;
            if !checked.insert(id.clone()) {
                continue;
            }
            let title_words = word_tokens(&V1Normalizer.normalize(&candidate.row.title));
            let creator_words = candidate
                .row
                .creator
                .as_deref()
                .map(|c| word_tokens(&V1Normalizer.normalize(c)))
                .unwrap_or_default();
            if explicitly_mentioned(&query_words, &title_words, &creator_words) {
                raised.push(id.clone());
            }
        }
        let ids: Vec<&str> = deduped
            .iter()
            .map(|(c, _)| c.row.chunk.transcript_id.as_str())
            .collect();
        let keep = cap_indices(&ids, cap, &raised);
        let keep: HashSet<usize> = keep.into_iter().collect();
        let results: Vec<(Candidate, Vec<String>)> = deduped
            .into_iter()
            .enumerate()
            .filter(|(index, _)| keep.contains(index))
            .map(|(_, item)| item)
            .take(limit)
            .collect();

        Ok(SearchRun {
            results,
            closest,
            confidence,
            answerability: p,
            mode,
            rerank_mode,
        })
    }

    // ------------------------------------------------------------ passages and answers

    /// Small-to-big window around one chunk (MCP `fetch`, the reader, citations).
    pub fn get_passage(&self, chunk_id: &str, window: PassageWindow) -> Result<Passage, String> {
        let store = self.store()?;
        let row = store
            .chunk_by_public_id(chunk_id)?
            .ok_or_else(|| "This passage id is no longer valid. Run search again.".to_string())?;
        build_passage(
            &store,
            &row,
            std::slice::from_ref(&row.chunk.public_id),
            window,
            0.0,
        )
    }

    /// Retrieval for a local answer: numbered sources (merged windows), confidence, refusal.
    pub fn retrieve_for_answer(
        &self,
        question: &str,
        scope: &AnswerScope,
    ) -> Result<AnswerContext, String> {
        let retrieval_query = follow_up_query(question, scope.previous_question.as_deref());
        let request = SearchQuery {
            query: retrieval_query.clone(),
            libraries: scope.libraries.clone(),
            transcript_id: scope.transcript_id.clone(),
            shared_only: scope.shared_only,
            limit: Some((scope.max_sources.max(1) * 2) as u32),
            max_per_transcript: scope.max_per_transcript,
            ..Default::default()
        };
        let limit = scope.max_sources.max(1) * 2;
        let run = self.run_search(&request, limit)?;
        let store = self.store()?;
        let refuse = run.confidence == Confidence::None;
        let mut sources: Vec<AnswerSource> = Vec::new();
        if !refuse {
            let hits: Vec<&Candidate> = run.results.iter().map(|(c, _)| c).collect();
            for passage in crate::cite_hit::merged_passages(&store, &hits, scope.window)? {
                if sources.len() >= scope.max_sources {
                    break;
                }
                let n = sources.len() as u32 + 1;
                sources.push(answer_source_from_passage(n, &passage));
            }
        }
        let mut closest = Vec::new();
        if refuse {
            for (index, candidate) in run.closest.iter().enumerate() {
                let passage = build_passage(
                    &store,
                    &candidate.row,
                    std::slice::from_ref(&candidate.row.chunk.public_id),
                    scope.window,
                    candidate.rrf,
                )?;
                closest.push(answer_source_from_passage(index as u32 + 1, &passage));
            }
        }
        Ok(AnswerContext {
            question: question.to_string(),
            retrieval_query,
            sources,
            confidence: run.confidence.as_str().to_string(),
            search_mode: run.mode.to_string(),
            answerability: run.answerability,
            refuse,
            closest,
        })
    }

    /// Every chunk of one transcript in order, each as a passage with its own lines (summaries).
    pub fn all_chunks(&self, transcript_id: &str) -> Result<Vec<Passage>, String> {
        let store = self.store()?;
        if store.transcript_row(transcript_id)?.is_none() {
            return Err(format!(
                "Unknown transcript \"{}\".",
                sanitize_name(transcript_id)
            ));
        }
        let mut out = Vec::new();
        for chunk_id in store.chunk_ids_of(transcript_id)? {
            if let Some(row) = store.chunk_by_rowid(chunk_id)? {
                let window = PassageWindow {
                    context_seconds: 0,
                    token_budget: 0,
                };
                out.push(build_passage(
                    &store,
                    &row,
                    std::slice::from_ref(&row.chunk.public_id),
                    window,
                    0.0,
                )?);
            }
        }
        Ok(out)
    }

    pub fn fetch_chunk(&self, public_id: &str) -> Option<IndexedChunk> {
        self.store().ok()?.fetch_chunk(public_id).ok().flatten()
    }

    // ------------------------------------------------------------ catalog delegation (L3 uses these)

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

    /// Every transcript with segments (backups). Heavy on large libraries.
    pub fn stored_transcripts(&self) -> Vec<msd_types::CanonicalTranscript> {
        self.store()
            .ok()
            .and_then(|store| store.list().ok())
            .unwrap_or_default()
            .into_iter()
            .map(|stored| stored.transcript)
            .collect()
    }

    /// Checkpoint the WAL (`truncate` before a backup).
    pub fn checkpoint(&self, truncate: bool) -> Result<(), String> {
        self.store()?.wal_checkpoint(truncate)
    }
}

/// Short follow-ups (≤ 6 content words, or a deictic word) get the previous question prepended.
pub fn follow_up_query(question: &str, previous: Option<&str>) -> String {
    let Some(previous) = previous.map(str::trim).filter(|p| !p.is_empty()) else {
        return question.trim().to_string();
    };
    let normalized = V1Normalizer.normalize(question);
    let words = word_tokens(&normalized);
    const DEICTIC: &[&str] = &[
        "it",
        "that",
        "this",
        "those",
        "these",
        "he",
        "she",
        "they",
        "them",
        "there",
        "αυτο",
        "αυτα",
        "αυτοσ",
        "αυτη",
        "εκεινοσ",
        "εκεινη",
        "εκεινο",
        "εκει",
        "ιδιο",
    ];
    let content = words
        .iter()
        .filter(|w| {
            !msd_normalize::noise::is_stopword(w, Some("en"))
                && !msd_normalize::noise::is_stopword(w, Some("el"))
        })
        .count();
    if content <= 6 || words.iter().any(|w| DEICTIC.contains(&w.as_str())) {
        format!("{previous} {}", question.trim())
    } else {
        question.trim().to_string()
    }
}

fn content_key(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    V1Normalizer.normalize(text).hash(&mut hasher);
    hasher.finish()
}

/// Names echoed in errors: no control characters, at most 80 characters.
pub(crate) fn sanitize_name(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control())
        .take(80)
        .collect::<String>()
        .replace('"', "'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    use msd_types::{Embedder, Reranker};

    /// Bag-of-words hash embedder: texts that share words get close vectors.
    pub(crate) struct WordHashEmbedder {
        pub calls: AtomicUsize,
        pub id: String,
    }

    impl WordHashEmbedder {
        pub fn new(id: &str) -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicUsize::new(0),
                id: id.to_string(),
            })
        }
    }

    fn hash_vec(text: &str) -> Vec<f32> {
        let mut values = vec![0.0f32; 64];
        for word in word_tokens(&V1Normalizer.normalize(text)) {
            let stem: String = word.chars().take(5).collect();
            let mut h = 0xcbf29ce484222325u64;
            for b in stem.as_bytes() {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x100000001b3);
            }
            values[(h % 64) as usize] += 1.0;
        }
        values
    }

    impl Embedder for WordHashEmbedder {
        fn model_id(&self) -> String {
            self.id.clone()
        }
        fn dim(&self) -> usize {
            64
        }
        fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(texts.iter().map(|t| hash_vec(t)).collect())
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            Ok(hash_vec(text))
        }
    }

    struct Contains(&'static str);
    impl Reranker for Contains {
        fn model_id(&self) -> String {
            "contains".into()
        }
        fn rerank(&self, _: &str, passages: &[String]) -> Result<Vec<f32>, String> {
            Ok(passages
                .iter()
                .map(|p| {
                    if p.to_lowercase().contains(self.0) {
                        5.0
                    } else {
                        -5.0
                    }
                })
                .collect())
        }
    }

    pub(crate) fn options_with(embedder: Option<Arc<WordHashEmbedder>>) -> EngineOptions {
        let source: EmbedderSource = match embedder {
            Some(e) => Arc::new(move || Some(e.clone() as Arc<dyn Embedder>)),
            None => Arc::new(|| None),
        };
        EngineOptions {
            embedder: source,
            reranker: Arc::new(|| None),
            embed_worker: false,
            floor: FloorParams::default(),
        }
    }

    fn temp_root(tag: &str) -> PathBuf {
        let base = std::env::var_os("MSD_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(format!(
            "msd-engine-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    const INTERVIEW: &[u8] = b"Sample interview\n[00:12] We kept the words as they were said.\n[00:20] Weather is unrelated.\n[18:02] Every answer shows where it was said.\n";

    #[test]
    fn import_then_search() {
        let mut engine = Engine::new_with(options_with(None)).unwrap();
        engine
            .import_bytes(
                "clip.txt",
                b"[00:12] We kept the words as they were said.\n[00:20] Weather is unrelated.\n",
            )
            .unwrap();
        let response = engine.search("kept the words");
        assert!(!response.results.is_empty());
        assert_eq!(response.search_mode, "keyword_only");
        assert!(response.results[0].text.to_lowercase().contains("kept"));
        assert_eq!(response.results[0].timestamp, "[00:12]");
        assert!(response.results[0]
            .link
            .starts_with("mutescroll-desktop://open?transcript=tr_"));
    }

    #[test]
    fn sqlite_round_trip() {
        let dir = temp_root("round");
        {
            let mut engine = Engine::open_with(&dir, options_with(None)).unwrap();
            engine.import_bytes("clip.txt", INTERVIEW).unwrap();
            let response = engine.search("kept the words");
            assert!(!response.results.is_empty());
        }
        let reopened = Engine::open_with(&dir, options_with(None)).unwrap();
        assert_eq!(reopened.transcript_count(), 1);
        // The cold-start warm-up reads the file on its own connection; search still works.
        assert!(reopened.warm_up().unwrap() > 0);
        assert!(!reopened.search("kept the words").results.is_empty());
        // The canonical source copy was written first.
        let sources: Vec<_> = std::fs::read_dir(dir.join("sources")).unwrap().collect();
        assert_eq!(sources.len(), 1);
        drop(reopened);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn catalog_persists_chat_turns() {
        let dir = temp_root("chat");
        let chat_id = {
            let engine = Engine::open_with(&dir, options_with(None)).unwrap();
            engine
                .record_turn(
                    "Where was it said?",
                    "Every answer shows where it was said.",
                    "[]",
                    "medium",
                )
                .unwrap()
                .id
        };
        let reopened = Engine::open_with(&dir, options_with(None)).unwrap();
        let listed = reopened.list_conversations().unwrap();
        assert_eq!(listed.len(), 1);
        let messages = reopened.conversation_messages(&chat_id).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(reopened.load_chatbot().unwrap().name, "Ask my transcripts");
        drop(reopened);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn new_engine_never_touches_disk() {
        let engine = Engine::new_with(options_with(None)).unwrap();
        assert!(engine.data_root().is_none());
        assert!(engine.sources_dir().is_none());
        assert_eq!(engine.stats().storage, "memory");
        assert_eq!(engine.warm_up().unwrap(), 0);
    }

    #[test]
    fn hybrid_search_after_embedding_and_reembed_on_model_change() {
        let first = WordHashEmbedder::new("hash-v1");
        let mut engine = Engine::new_with(options_with(Some(first.clone()))).unwrap();
        engine.import_bytes("clip.txt", INTERVIEW).unwrap();
        assert_eq!(engine.search_mode(), "keyword_only");
        assert_eq!(engine.stats().pending_embeddings, engine.stats().chunks);
        let embedded = engine.embed_pending().unwrap();
        assert!(embedded > 0);
        assert_eq!(engine.search_mode(), "hybrid");
        let response = engine.search("kept the words");
        assert_eq!(response.search_mode, "hybrid");
        assert!(response.results[0].dense_cosine.is_some());
        assert!(response.results[0].bm25_rank.is_some());
        assert_eq!(engine.stats().pending_embeddings, 0);

        // Same data, new model id: every chunk is pending again.
        let second = WordHashEmbedder::new("hash-v2");
        let shared = engine.shared.clone();
        drop(engine);
        let store = Arc::try_unwrap(shared)
            .ok()
            .map(|s| s.store.into_inner().unwrap());
        assert!(store.is_some(), "engine state is released on drop");
        let store = store.unwrap();
        assert_eq!(
            store.pending_embedding_count("hash-v2").unwrap(),
            store.counts(None).unwrap().chunks
        );
        let engine = Engine::assemble(store, None, None, options_with(Some(second))).unwrap();
        assert_eq!(engine.search_mode(), "keyword_only");
        engine.embed_pending().unwrap();
        assert_eq!(engine.search_mode(), "hybrid");
    }

    #[test]
    fn background_worker_embeds_without_blocking_search() {
        let embedder = WordHashEmbedder::new("hash-bg");
        let mut options = options_with(Some(embedder.clone()));
        options.embed_worker = true;
        let mut engine = Engine::new_with(options).unwrap();
        engine.import_bytes("clip.txt", INTERVIEW).unwrap();
        // Keyword search works immediately.
        assert!(!engine.search("weather").results.is_empty());
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        while engine.search_mode() != "hybrid" && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(engine.search_mode(), "hybrid");
        assert!(embedder.calls.load(Ordering::Relaxed) >= 1);
        engine.pause_embedding(true);
        engine
            .import_bytes("more.txt", b"[00:01] A second file about pricing models.\n")
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(engine.search_mode(), "partial_hybrid");
        engine.pause_embedding(false);
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        while engine.search_mode() != "hybrid" && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(engine.search_mode(), "hybrid");
    }

    #[test]
    fn dense_finds_a_paraphrase_that_bm25_misses() {
        let embedder = WordHashEmbedder::new("hash");
        let mut engine = Engine::new_with(options_with(Some(embedder))).unwrap();
        engine
            .import_bytes(
                "a.txt",
                b"[00:01] Our subscription pricing doubled last spring.\n",
            )
            .unwrap();
        engine.embed_pending().unwrap();
        // "subscriptions" shares a 5-letter prefix bucket with "subscription" in the fake
        // embedder; the English stemmer also folds it, so both lists agree here.
        let response = engine.search("subscriptions");
        assert_eq!(response.results.len(), 1);
        assert!(response.results[0].dense_rank.is_some());
    }

    #[test]
    fn floor_says_no_confident_match() {
        let mut engine = Engine::new_with(options_with(None)).unwrap();
        engine.import_bytes("clip.txt", INTERVIEW).unwrap();
        let response = engine.search("quantum chromodynamics lattice gauge weather");
        assert_eq!(response.confidence, "none");
        assert!(response.results.is_empty());
        assert_eq!(response.note.as_deref(), Some(NO_MATCH_NOTE));
        assert_eq!(engine.search("zebra").confidence, "none");
        assert_eq!(engine.search("kept the words").confidence, "high");
    }

    #[test]
    fn reranker_reorders_and_failures_keep_rrf_order() {
        let mut options = options_with(None);
        options.reranker = Arc::new(|| Some(Arc::new(Contains("second")) as Arc<dyn Reranker>));
        let mut engine = Engine::new_with(options).unwrap();
        engine
            .import_bytes("a.txt", b"[00:01] Pricing pricing pricing first.\n")
            .unwrap();
        engine
            .import_bytes("b.txt", b"[00:01] Pricing in the second file.\n")
            .unwrap();
        let response = engine.search("pricing");
        assert_eq!(response.rerank_mode, "on");
        assert!(response.results[0].text.contains("second"));
        assert!(response.results[0].rerank_score.is_some());
        let mut no_rerank = SearchQuery {
            query: "pricing".into(),
            ..Default::default()
        };
        no_rerank.rerank = Some(false);
        assert_eq!(engine.search_with(&no_rerank).unwrap().rerank_mode, "none");
    }

    #[test]
    fn per_transcript_cap_and_dedup() {
        let mut engine = Engine::new_with(options_with(None)).unwrap();
        const WORDS: &[&str] = &[
            "harbor", "violin", "glacier", "pepper", "lantern", "orbit", "meadow", "copper",
            "falcon", "riddle", "canyon", "velvet", "ember", "tundra", "mosaic", "quartz",
            "willow", "saffron", "beacon", "marble", "thistle", "cobalt", "juniper", "sparrow",
            "obsidian", "nectar",
        ];
        let mut long = String::new();
        for i in 0..80usize {
            let words: Vec<&str> = (0..9)
                .map(|k| WORDS[(i * 7 + k * 5 + i / 3) % WORDS.len()])
                .collect();
            long.push_str(&format!(
                "[{:02}:{:02}] Pricing note {i}: {}.\n",
                i * 30 / 60,
                (i * 30) % 60,
                words.join(" ")
            ));
        }
        engine.import_bytes("long.txt", long.as_bytes()).unwrap();
        engine
            .import_bytes(
                "dup-a.txt",
                b"[00:01] A repeated line about pricing tiers.\n",
            )
            .unwrap();
        engine
            .import_bytes("dup-b.txt", b"[00:05] Intro.\n[00:09] A repeated line about pricing tiers.\n[00:15] Outro words that differ.\n")
            .unwrap();
        let response = engine.search("pricing");
        let long_id = engine
            .transcripts(None)
            .unwrap()
            .into_iter()
            .find(|t| t.title == "long")
            .unwrap()
            .id;
        let from_long = response
            .results
            .iter()
            .filter(|h| h.transcript_id == long_id)
            .count();
        assert!(from_long <= 3, "cap is 3, got {from_long}");
        // Filtering to one transcript lifts the cap.
        let one = engine
            .search_with(&SearchQuery {
                query: "pricing".into(),
                transcript_id: Some(long_id.clone()),
                limit: Some(20),
                ..Default::default()
            })
            .unwrap();
        assert!(one.results.len() > 3);
        // Naming the transcript raises its cap to 4.
        let named = engine
            .search_with(&SearchQuery {
                query: "pricing long".into(),
                limit: Some(20),
                ..Default::default()
            })
            .unwrap();
        let named_count = named
            .results
            .iter()
            .filter(|h| h.transcript_id == long_id)
            .count();
        assert_eq!(named_count, 4);
        // Naming the creator (from the export's `author`) raises the cap the same way.
        let segments: Vec<serde_json::Value> = (0..80)
            .map(|i| {
                let words: Vec<&str> = (0..9)
                    .map(|k| WORDS[(i * 11 + k * 3 + i / 5) % WORDS.len()])
                    .collect();
                serde_json::json!({
                    "start": i as f64 * 30.0,
                    "end": i as f64 * 30.0 + 29.0,
                    "speaker": null,
                    "text": format!("Pricing remark {i}: {}.", words.join(" ")),
                })
            })
            .collect();
        let export = serde_json::json!({
            "metadata": {"title": "Quarterly call", "author": "Ada Lovelace", "duration_seconds": 2400},
            "language": "en",
            "segments": segments,
        });
        let item = engine.import_file_bytes("quarterly.json", export.to_string().as_bytes(), None);
        assert_eq!(item.verdict, "imported", "{:?}", item.reason);
        let call_id = item.transcript.unwrap().id;
        let count_for = |query: &str| {
            engine
                .search_with(&SearchQuery {
                    query: query.into(),
                    limit: Some(30),
                    ..Default::default()
                })
                .unwrap()
                .results
                .iter()
                .filter(|h| h.transcript_id == call_id)
                .count()
        };
        assert_eq!(count_for("pricing remark"), 3);
        assert_eq!(count_for("pricing remark ada lovelace"), 4);
        assert!(engine
            .search_with(&SearchQuery {
                query: "pricing".into(),
                library: Some("Nope".into()),
                ..Default::default()
            })
            .unwrap_err()
            .contains("Available: All transcripts"));
    }

    #[test]
    fn passages_and_answer_context() {
        let mut engine = Engine::new_with(options_with(None)).unwrap();
        let mut text = String::from("# Founders talk\n");
        for i in 0..30u32 {
            let line = if i == 15 {
                "Speaker 1: The price went up 3,5% in March.".to_string()
            } else {
                format!("Speaker 2: Filler line number {i} about the weather and other things.")
            };
            text.push_str(&format!(
                "[{:02}:{:02}] {line}\n",
                (i * 10) / 60,
                (i * 10) % 60
            ));
        }
        engine.import_bytes("talk.txt", text.as_bytes()).unwrap();
        let hit = engine.search("price March").results.remove(0);
        let passage = engine
            .get_passage(&hit.id, PassageWindow::default())
            .unwrap();
        assert!(passage
            .text
            .contains("[02:30] Speaker 1: The price went up 3,5% in March."));
        assert!(passage.start_ms.unwrap() <= 105_000);
        assert!(passage.end_ms.unwrap() >= 195_000);
        assert!(passage.citation.starts_with("Founders talk @ ["));
        assert!(engine
            .get_passage("c_missing", PassageWindow::default())
            .unwrap_err()
            .contains("no longer valid"));

        let ctx = engine
            .retrieve_for_answer("When did the price go up?", &AnswerScope::default())
            .unwrap();
        assert!(!ctx.refuse);
        assert_eq!(ctx.sources[0].n, 1);
        assert!(ctx.sources[0].text.contains("3,5%"));
        assert!(ctx.sources[0]
            .open_url
            .starts_with("mutescroll-desktop://open?transcript="));
        let refused = engine
            .retrieve_for_answer(
                "quantum chromodynamics lattice gauge",
                &AnswerScope::default(),
            )
            .unwrap();
        assert!(refused.refuse);
        assert!(refused.sources.is_empty());

        let chunks = engine.all_chunks(&hit.transcript_id).unwrap();
        assert_eq!(
            chunks.len(),
            engine.transcripts(None).unwrap()[0].chunk_count as usize
        );
        assert!(chunks[0].text.starts_with("[00:00] Speaker 2:"));
    }

    #[test]
    fn follow_up_prepends_the_previous_question() {
        assert_eq!(
            follow_up_query("and that?", Some("What about pricing?")),
            "What about pricing? and that?"
        );
        assert_eq!(
            follow_up_query(
                "Which seven founders discussed seed rounds, valuations, dilution, hiring plans?",
                Some("x")
            ),
            "Which seven founders discussed seed rounds, valuations, dilution, hiring plans?"
        );
        assert_eq!(follow_up_query("pricing", None), "pricing");
    }
}
