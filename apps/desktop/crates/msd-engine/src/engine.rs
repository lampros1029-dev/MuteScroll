//! Engine facade: one corpus (`corpus.sqlite`), the catalog (`catalog.sqlite`), canonical
//! sources, the in-memory vector matrix and the embed worker. See `crates/msd-engine/API.md`.
//!
//! Search (ULTRAPLAN 3.6–3.13): BM25 over word FTS5 (normalized body + title, stem column) and
//! dense int8/f16 vectors → coverage-weighted rank fusion (k = 20) → optional rerank → per-hit floor and calibrated
//! answerability → dedup (content hash, SimHash) → per-transcript cap with explicit-mention raise →
//! snippets, citations and seek links. Passages for answers and MCP `fetch` are small-to-big windows.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use msd_index::fts::word_tokens;
use msd_index::{
    query_terms, query_terms_in, CatalogStore, ChatbotRecord, ChunkFilter, ChunkRow,
    ConversationRecord, FtsHit, MessageRecord, QueryTerms, SqliteStore,
};
use msd_normalize::V1Normalizer;
use msd_retrieve::coverage::{stems_of, term_coverage};
use msd_retrieve::diversity::{
    cap_indices, collapse, explicitly_mentioned, mmr_order, DiversityItem, MMR_LAMBDA,
};
use msd_retrieve::floor::{
    answerability, confidence as judge, keep_hit, keep_word_hit, Confidence, FloorFeatures,
    FloorParams,
};
use msd_retrieve::fuse::hybrid;
use msd_retrieve::rerank::{
    best_window, for_the_answer, rerank_head, tail_score, RERANK_CHARS, RERANK_TOP,
};
use msd_types::api::{
    AnswerContext, AnswerSource, EngineStats, Passage, SearchQuery, SearchResponse,
};
use msd_types::{Embedder, IndexedChunk, Normalizer, Reranker, RetrieveHit};

use crate::cite_hit::{answer_source_from_passage, build_passage, search_hit_from_candidate};
use crate::embed_queue::{
    registry_embedder, registry_reranker, spawn_worker, EmbedState, EmbedderSource, PauseReason,
    PauseRequest, QueryVector, RerankerSource, Shared, QUERY_CACHE_SIZE,
};

/// Candidates read from each list (ULTRAPLAN 3.6, 3.7).
const LIST_DEPTH: usize = 100;
pub const DEFAULT_LIMIT: usize = 10;
pub const MAX_LIMIT: usize = 50;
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
    /// What the list is ordered by: the fusion's score, or its mix with the reranker's order.
    pub score: f64,
    /// σ(cross-encoder score), for the passages the reranker read.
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
    /// The keyword search hit its deadline; its list is what it had scanned.
    pub keyword_partial: bool,
}

/// The first stages of one search ([`Engine::retrieve`]): the keyword list, the dense list and
/// their fusion, before reranking, the floor, de-duplication, MMR and the per-transcript cap.
pub(crate) struct Retrieved {
    pub filter: ChunkFilter,
    /// Detected query language.
    pub language: Option<String>,
    pub terms: QueryTerms,
    /// Keyword list in BM25 order (at most [`LIST_DEPTH`]).
    pub bm25: Vec<FtsHit>,
    /// Term coverage of each keyword hit, by chunk row id (its vote in the fusion).
    pub keyword_coverage: HashMap<i64, f64>,
    /// Dense list: chunk row id and cosine, best first (at most [`LIST_DEPTH`]).
    pub dense: Vec<(i64, f32)>,
    pub query_vec: Option<Vec<f32>>,
    /// Passages the dense list was taken from.
    pub passages: usize,
    pub mode: &'static str,
    /// The fused list in fused order (at most [`LIST_DEPTH`]).
    pub candidates: Vec<Candidate>,
    pub keyword_partial: bool,
}

/// Evaluation switches for one search (`msd-eval`). The default is what the app does; the app
/// itself never passes anything else. The per-transcript cap is already part of the request
/// (`SearchQuery::max_per_transcript`).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvalSwitches {
    /// Reorder the de-duplicated list by maximal marginal relevance (ULTRAPLAN 3.11).
    pub mmr: bool,
    /// Floor settings for this search instead of the engine's (`EngineOptions::floor`).
    pub floor: Option<FloorParams>,
}

impl Default for EvalSwitches {
    fn default() -> Self {
        Self {
            mmr: true,
            floor: None,
        }
    }
}

#[derive(Default)]
struct QueryCache {
    order: VecDeque<String>,
    map: HashMap<String, Vec<f32>>,
    /// The last question the model did not get to in time.
    missed: Option<(String, Instant)>,
    /// The last few questions read, for the searches that follow. An import that ends in between
    /// clears the rest, and a slow PC would have to read the question again.
    fresh: VecDeque<(String, Vec<f32>, Instant)>,
}

/// As many questions as may wait for the engine's lock at once, and for how long.
const FRESH_KEPT: usize = 4;
const FRESH_FOR: Duration = Duration::from_secs(60);

/// One search asks for its question's vector up to three times (the reading without the lock, the
/// reranker's candidates, the search itself). Within this time after a miss it goes by words
/// instead of waiting again.
const MISS_KEPT: Duration = Duration::from_secs(5);

impl QueryCache {
    fn just_missed(&self, key: &str) -> bool {
        self.missed
            .as_ref()
            .is_some_and(|(missed, at)| missed == key && at.elapsed() < MISS_KEPT)
    }

    fn get(&self, key: &str) -> Option<Vec<f32>> {
        self.map.get(key).cloned().or_else(|| {
            self.fresh
                .iter()
                .find(|(fresh, _, at)| fresh == key && at.elapsed() < FRESH_FOR)
                .map(|(_, vector, _)| vector.clone())
        })
    }

    /// Forget everything but the questions whose search is still to come.
    fn clear(&mut self) {
        self.order.clear();
        self.map.clear();
        self.fresh.retain(|(_, _, at)| at.elapsed() < FRESH_FOR);
    }

    fn just_read(&mut self, key: String, vector: Vec<f32>) {
        self.fresh.retain(|(fresh, _, _)| *fresh != key);
        self.fresh.push_back((key, vector, Instant::now()));
        if self.fresh.len() > FRESH_KEPT {
            self.fresh.pop_front();
        }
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
    query_cache: Arc<Mutex<QueryCache>>,
    /// Per-install secret the persisted query-cache keys are keyed with (R1-W3-10).
    query_secret: Vec<u8>,
    /// False until the first search (which gets the longer cold-cache FTS deadline).
    searched: AtomicBool,
    _worker: Option<JoinHandle<()>>,
}

/// `state\query-cache.key`: 32 random bytes in hex, made on first use. Kept on this PC only:
/// never in backups or diagnostics.
pub const QUERY_SECRET_FILE: &str = "query-cache.key";

fn random_secret() -> Vec<u8> {
    let mut secret = vec![0u8; 32];
    if getrandom::fill(&mut secret).is_err() {
        // No OS randomness: a cache keyed by this process only (it is just a cache).
        use sha2::{Digest, Sha256};
        let seed = format!("{:?}{}", std::time::SystemTime::now(), std::process::id());
        secret = Sha256::digest(seed.as_bytes()).to_vec();
    }
    secret
}

/// The install's query-cache secret, and whether it was made just now (then the persisted cache,
/// keyed some other way, is dropped).
fn load_query_secret(root: &Path) -> (Vec<u8>, bool) {
    let path = root.join("state").join(QUERY_SECRET_FILE);
    let parsed = std::fs::read_to_string(&path).ok().and_then(|text| {
        let text = text.trim();
        (text.len() == 64)
            .then(|| {
                (0..32)
                    .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok())
                    .collect::<Option<Vec<u8>>>()
            })
            .flatten()
    });
    if let Some(secret) = parsed {
        return (secret, false);
    }
    let secret = random_secret();
    let hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, hex);
    (secret, true)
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

/// The question's content stems, per language of the passage they are looked for in.
struct Asked<'a> {
    query: &'a str,
    /// The stems in the question's own language, or `None` when its words do not tell which.
    own: Option<&'a [String]>,
    by_language: HashMap<Option<String>, Vec<String>>,
}

impl<'a> Asked<'a> {
    fn new(query: &'a str, terms: &'a QueryTerms) -> Self {
        let known = msd_normalize::lang::detect_question(query).is_some();
        Self {
            query,
            own: known.then_some(terms.content_stems.as_slice()),
            by_language: HashMap::new(),
        }
    }

    /// Share of the question's content stems found in a passage or its transcript's title
    /// (0 to 1). A question of unknown language is read in the passage's.
    fn coverage(&mut self, row: &msd_index::ChunkRow) -> f64 {
        let language = row.language.as_deref();
        let mut stems = stems_of(&row.chunk.text, language);
        stems.extend(stems_of(&row.title, language));
        if let Some(own) = self.own {
            return term_coverage(own, &stems, language);
        }
        let query = self.query;
        let asked = self
            .by_language
            .entry(row.language.clone())
            .or_insert_with(|| query_terms(query, language).content_stems);
        term_coverage(asked, &stems, language)
    }
}

/// The answerability features of one search (ULTRAPLAN 3.10). `candidates` is the ranked list the
/// floor judges: the fused order.
pub(crate) fn floor_features(
    bm25: &[FtsHit],
    dense: &[(i64, f32)],
    dense_searched: bool,
    candidates: &[Candidate],
    query_tokens: usize,
    query: &str,
    passages: usize,
) -> FloorFeatures {
    let max_cos = dense_searched.then(|| dense.first().map(|(_, c)| *c).unwrap_or(0.0));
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
    let top5_bm25: HashSet<i64> = bm25.iter().take(5).map(|hit| hit.chunk_id).collect();
    let agree5 = dense
        .iter()
        .take(5)
        .filter(|(id, _)| top5_bm25.contains(id))
        .count() as u32;
    // The passage the best cosine belongs to decides whether question and talk share a language.
    let foreign = dense
        .first()
        .and_then(|(id, _)| candidates.iter().find(|c| c.row.chunk_id == *id))
        .and_then(|c| c.row.language.as_deref())
        .is_some_and(|talk| match msd_normalize::lang::detect_question(query) {
            Some(question) => talk != question,
            // "OKR 2026" says nothing about its language, only that it is not written in Greek.
            None => talk == "el" && query.chars().any(char::is_alphabetic),
        });
    FloorFeatures {
        max_cos,
        cos_gap,
        coverage_top1,
        agree5,
        query_tokens: query_tokens as u32,
        foreign,
        passages,
    }
}

/// The search behind one question ([`Engine::retrieve_for_answer`]).
pub(crate) fn answer_request(question: &str, scope: &AnswerScope) -> SearchQuery {
    SearchQuery {
        query: follow_up_query(question, scope.previous_question.as_deref()),
        libraries: scope.libraries.clone(),
        transcript_id: scope.transcript_id.clone(),
        shared_only: scope.shared_only,
        limit: Some((scope.max_sources.max(1) * 2) as u32),
        max_per_transcript: scope.max_per_transcript,
        ..Default::default()
    }
}

/// The parts of the first `count` candidates the reranker reads, in fused order.
fn rerank_parts(candidates: &[Candidate], content_stems: &[String], count: usize) -> Vec<String> {
    candidates
        .iter()
        .take(count.min(RERANK_TOP))
        .map(|c| {
            best_window(
                &c.row.chunk.text,
                content_stems,
                c.row.language.as_deref(),
                RERANK_CHARS,
            )
            .to_string()
        })
        .collect()
}

/// The reranker's reading for one search, taken from the engine and done without it.
///
/// Reading takes a second or two on a processor, and everything in the app shares one engine
/// behind a lock. So a caller takes the job under the lock, runs it without, then searches: the
/// reranker remembers its scores, and the search uses what it remembers and asks for nothing new.
pub struct RerankJob {
    reranker: Arc<dyn Reranker>,
    query: String,
    passages: Vec<String>,
}

impl RerankJob {
    /// A failure is not reported here: the search that follows keeps the fused order and says so.
    pub fn run(self) {
        let _ = self.reranker.rerank(&self.query, &self.passages);
    }
}

/// A question's vector, taken from the engine and made without it, for the same reason as
/// [`RerankJob`]: a slow PC that reads new transcripts can take seconds to get to the question.
/// The search that follows finds the vector ready, or goes by words at once when there is none.
pub struct QuestionJob {
    embedder: Arc<dyn Embedder>,
    model_id: String,
    query: String,
    key: String,
    patient: bool,
    cache: Arc<Mutex<QueryCache>>,
    shared: Arc<Shared>,
    save_now: bool,
}

impl QuestionJob {
    /// A failure is not reported here: the search that follows goes by words and says so.
    pub fn run(self) {
        let _ = self.read();
    }

    /// Like [`QuestionJob::run`], but gives control back within a moment of `cancelled`. False
    /// when it did: the reading then ends on its own thread, and its vector is kept.
    pub fn run_until(self, cancelled: &dyn Fn() -> bool) -> bool {
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let reading = std::thread::Builder::new()
            .name("msd-question".into())
            .spawn(move || {
                self.run();
                let _ = done.send(());
            });
        if reading.is_err() {
            return !cancelled();
        }
        loop {
            match wait.recv_timeout(Duration::from_millis(50)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if cancelled() {
                        return false;
                    }
                }
                _ => return true,
            }
        }
    }

    fn read(self) -> Option<Vec<f32>> {
        let made = if self.patient {
            self.embedder.embed_query_patiently(&self.query)
        } else {
            self.embedder.embed_query(&self.query)
        };
        let Ok(vector) = made else {
            if let Ok(mut cache) = self.cache.lock() {
                cache.missed = Some((self.key, Instant::now()));
            }
            return None;
        };
        if let Ok(mut cache) = self.cache.lock() {
            cache.just_read(self.key.clone(), vector.clone());
        }
        keep_question(
            &self.shared,
            &self.cache,
            self.key,
            self.model_id,
            vector.clone(),
            self.save_now,
        );
        Some(vector)
    }
}

/// Saved after the search, by the worker (`save_now`: there is none): a search never waits for
/// the disk.
fn keep_question(
    shared: &Shared,
    cache: &Mutex<QueryCache>,
    key: String,
    model_id: String,
    vector: Vec<f32>,
    save_now: bool,
) {
    shared.save_query_vector_later(QueryVector {
        key: key.clone(),
        model_id,
        vector: vector.clone(),
    });
    if save_now {
        shared.save_query_vectors();
    }
    if let Ok(mut cache) = cache.lock() {
        cache.put(key, vector);
    }
}

/// What the engine knows about a question before the model reads it.
enum Question {
    Known(Vec<f32>, String),
    Open(QuestionJob),
}

impl Engine {
    /// A private in-memory engine (CLI, tests, previews). Nothing is written to disk.
    pub fn new() -> Self {
        Self::new_with(EngineOptions::default()).expect("an in-memory SQLite corpus always opens")
    }

    pub fn new_with(options: EngineOptions) -> Result<Self, String> {
        let store = SqliteStore::open_in_memory()?;
        let catalog = CatalogStore::open_in_memory().ok();
        Self::assemble(store, None, catalog, None, options)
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
        // After the line above, which creates or upgrades the file. Without a second connection
        // the library still works; searches then wait for what is being written.
        let reader = SqliteStore::open_reader(msd_types::paths::corpus_db(root)).ok();
        let catalog = CatalogStore::open(msd_types::paths::catalog_db(root))?;
        let warm = options.embed_worker;
        let engine = Self::assemble(
            store,
            reader,
            Some(catalog),
            Some(root.to_path_buf()),
            options,
        )?;
        if warm {
            let corpus = msd_types::paths::corpus_db(root);
            let shared = Arc::downgrade(&engine.shared);
            let spawned = std::thread::Builder::new()
                .name("msd-warm".into())
                .spawn(move || {
                    let _ = SqliteStore::warm_file(&corpus);
                    if let Some(shared) = shared.upgrade() {
                        shared.warmed.store(true, Ordering::Relaxed);
                        shared.signal.wake();
                    }
                });
            if spawned.is_err() {
                engine.shared.warmed.store(true, Ordering::Relaxed);
            }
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
        reader: Option<SqliteStore>,
        catalog: Option<CatalogStore>,
        data_root: Option<PathBuf>,
        options: EngineOptions,
    ) -> Result<Self, String> {
        let shared = Arc::new(Shared::new(store, reader, options.embedder)?);
        if options.embed_worker && data_root.is_some() {
            // `open_with` starts the warm-up thread, which sets this back (before the worker
            // starts, so it cannot load vectors ahead of the warm-up).
            shared.warmed.store(false, Ordering::Relaxed);
        }
        let query_secret = match &data_root {
            Some(root) => {
                let (secret, made) = load_query_secret(root);
                if made {
                    if let Ok(store) = shared.store.lock() {
                        let _ = store.query_cache_clear(None);
                    }
                }
                secret
            }
            None => random_secret(),
        };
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
            query_cache: Arc::new(Mutex::new(QueryCache::default())),
            query_secret,
            searched: AtomicBool::new(false),
            _worker: worker,
        })
    }

    /// The connection that writes. A write can wait seconds for a busy hard disk, so anything
    /// that only reads takes [`Self::read`].
    pub(crate) fn store(&self) -> Result<MutexGuard<'_, SqliteStore>, String> {
        self.shared
            .store
            .lock()
            .map_err(|_| "The library is busy. Try again.".to_string())
    }

    /// The connection that reads: no write holds it up, and it sees every finished write.
    pub(crate) fn read(&self) -> Result<MutexGuard<'_, SqliteStore>, String> {
        self.shared
            .read()
            .ok_or_else(|| "The library is busy. Try again.".to_string())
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

    /// Pause background embedding for a reason ([`PauseReason`]). The first API still works:
    /// `pause_embedding(true)` / `pause_embedding(false)` pause or resume
    /// [`PauseReason::Answer`]. Embedding runs only when no reason is left.
    pub fn pause_embedding(&self, request: impl Into<PauseRequest>) {
        self.shared.paused.apply(request.into());
        self.shared.signal.wake();
    }

    /// Remove one pause reason; embedding resumes when none is left.
    pub fn resume_embedding(&self, reason: PauseReason) {
        self.shared.paused.apply(PauseRequest::Resume(reason));
        self.shared.signal.wake();
    }

    /// Active pause reasons, in a fixed order.
    pub fn embedding_pause_reasons(&self) -> Vec<PauseReason> {
        self.shared.paused.reasons()
    }

    pub fn embedding_paused(&self) -> bool {
        self.shared.paused.is_paused()
    }

    /// Nudge the worker (after imports or when a model was published).
    pub fn wake_embedder(&self) {
        self.shared.signal.wake();
    }

    pub fn stats(&self) -> EngineStats {
        let embedder = (self.shared.embedder)();
        let model_id = embedder.as_ref().map(|e| e.model_id());
        let (counts, pending) = match self.read() {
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
        let reembed = self.shared.reembed_progress();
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
            pause_reasons: self
                .embedding_pause_reasons()
                .into_iter()
                .map(|reason| reason.as_str().to_string())
                .collect(),
            reembedding: reembed.is_some(),
            reembed_done: reembed.map(|(done, _)| done).unwrap_or(0),
            reembed_total: reembed.map(|(_, total)| total).unwrap_or(0),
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
            .serving_len(&model_id, embedder.dim())
            .unwrap_or(0) as u64;
        if loaded == 0 {
            return "keyword_only";
        }
        let total = self.shared.chunk_total();
        if loaded < total {
            "partial_hybrid"
        } else {
            "hybrid"
        }
    }

    fn query_vector(&self, query: &str) -> Option<(Vec<f32>, String)> {
        match self.question(query)? {
            Question::Known(vector, model_id) => Some((vector, model_id)),
            Question::Open(job) => {
                let missed = self
                    .query_cache
                    .lock()
                    .is_ok_and(|cache| cache.just_missed(&job.key));
                if missed {
                    return None;
                }
                let model_id = job.model_id.clone();
                job.read().map(|vector| (vector, model_id))
            }
        }
    }

    /// The reading of a search's question, to run without the engine's lock before the search
    /// (and before [`Engine::rerank_job`]). `None` when its vector is known or there is no search
    /// by meaning. A `patient` one waits longer while the model reads transcripts.
    pub fn question_job(&self, request: &SearchQuery, patient: bool) -> Option<QuestionJob> {
        let query = request.query.trim();
        if query.is_empty() {
            return None;
        }
        match self.question(query)? {
            Question::Known(..) => None,
            Question::Open(job) => Some(QuestionJob { patient, ..job }),
        }
    }

    fn question(&self, query: &str) -> Option<Question> {
        let embedder = (self.shared.embedder)()?;
        let model_id = embedder.model_id();
        let usable = self
            .shared
            .serving_len(&model_id, embedder.dim())
            .map(|len| len > 0)
            .unwrap_or(false);
        if !usable {
            // Load in the background; this query stays keyword-only.
            self.shared.signal.wake();
            return None;
        }
        // Plan 3.7: a hash of model key ‖ prompt version ‖ normalized query, keyed with this
        // install's secret (R1-W3-10); memory first, then the persisted `query_cache` table
        // (LRU 2,000). No readable query text is stored.
        let key = msd_index::query_cache_key_with(
            &self.query_secret,
            &model_id,
            msd_index::vectors::EMBED_PROMPT_V,
            &V1Normalizer.normalize(query),
        );
        if let Some(hit) = self
            .query_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(&key))
        {
            return Some(Question::Known(hit, model_id));
        }
        let save_now = self._worker.is_none();
        let stored = self
            .read()
            .ok()
            .and_then(|store| store.query_cache_get(&key).ok().flatten())
            .filter(|v| v.len() == embedder.dim());
        let Some(vector) = stored else {
            return Some(Question::Open(QuestionJob {
                embedder,
                model_id,
                query: query.to_string(),
                key,
                patient: false,
                cache: Arc::clone(&self.query_cache),
                shared: Arc::clone(&self.shared),
                save_now,
            }));
        };
        // Saved again, which marks it as used.
        keep_question(
            &self.shared,
            &self.query_cache,
            key,
            model_id.clone(),
            vector.clone(),
            save_now,
        );
        Some(Question::Known(vector, model_id))
    }

    /// Forget cached query vectors (plan 3.7: on import, delete, re-embed and model change).
    pub(crate) fn invalidate_query_cache(&self) {
        if let Ok(mut cache) = self.query_cache.lock() {
            cache.clear();
        }
        self.shared.forget_query_vectors();
    }

    /// Cached query vectors held in memory and on disk (tests, diagnostics counts).
    pub fn query_cache_len(&self) -> (usize, usize) {
        let memory = self.query_cache.lock().map(|c| c.map.len()).unwrap_or(0);
        let disk = self
            .read()
            .ok()
            .and_then(|store| store.query_cache_len().ok())
            .unwrap_or(0);
        (memory, disk)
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
        self.search_switched(request, &EvalSwitches::default())
    }

    /// [`Engine::search_with`] with evaluation switches (see [`Engine::eval_search`]).
    pub(crate) fn search_switched(
        &self,
        request: &SearchQuery,
        switches: &EvalSwitches,
    ) -> Result<SearchResponse, String> {
        let started = Instant::now();
        let limit = request
            .limit
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_LIMIT)
            .clamp(1, MAX_LIMIT);
        let run = self.run_search_switched(request, limit, switches)?;
        let none = run.confidence == Confidence::None;
        let (results, closest) = {
            // Released before the re-embedding check below, which takes the same lock.
            let store = self.read()?;
            let hit = |candidate: &Candidate, also: &[String]| {
                search_hit_from_candidate(&store, candidate, also, &request.query)
            };
            if none {
                let closest = run.closest.iter().map(|c| hit(c, &[])).collect();
                (Vec::new(), closest)
            } else {
                let results = run.results.iter().map(|(c, also)| hit(c, also)).collect();
                (results, Vec::new())
            }
        };
        Ok(SearchResponse {
            results,
            confidence: run.confidence.as_str().to_string(),
            search_mode: run.mode.to_string(),
            rerank_mode: run.rerank_mode,
            answerability: run.answerability,
            note: none.then(|| NO_MATCH_NOTE.to_string()),
            took_ms: started.elapsed().as_millis() as u64,
            keyword_partial: run.keyword_partial,
            reembedding: self.shared.reembed_progress().is_some(),
            closest,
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
        let Ok(store) = self.read() else {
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

    /// Stage one of every search: the keyword list, the dense list and their fusion. Shared by
    /// [`Engine::run_search`] and the evaluation export ([`Engine::eval_candidates`]), so the
    /// two cannot drift.
    pub(crate) fn retrieve(&self, request: &SearchQuery) -> Result<Retrieved, String> {
        let query = request.query.trim();
        let (filter, language, terms, mut bm25, mut keyword_partial) = {
            let store = self.read()?;
            let filter = self.resolve_filter(&store, request)?;
            let languages = store.query_languages(query)?;
            let terms = query_terms_in(query, &languages);
            // ULTRAPLAN 3.6: 1.5 s for the first query after start (cold cache), 250 ms after.
            let deadline = if self.searched.swap(true, Ordering::Relaxed) {
                msd_index::FTS_DEADLINE
            } else {
                msd_index::FTS_FIRST_DEADLINE
            };
            let (bm25, partial) = store.search_fts_terms(&terms, &filter, LIST_DEPTH, deadline)?;
            let language = languages.into_iter().next();
            (filter, language, terms, bm25, partial)
        };

        // Dense list.
        let mut dense: Vec<(i64, f32)> = Vec::new();
        let mut query_vec: Option<Vec<f32>> = None;
        let mut passages = 0usize;
        if !query.is_empty() {
            if let Some((vector, model_id)) = self.query_vector(query) {
                let allowed = self.read()?.allowed_chunk_ids(&filter)?;
                if let Ok(guard) = self.shared.vectors.read() {
                    // The current model's vectors, or during a shadow re-embed the previous
                    // model's when both share a vector space (ULTRAPLAN 3.7).
                    if let Some(index) = guard.as_ref().filter(|index| {
                        crate::embed_queue::same_vector_space(index.model_id(), &model_id)
                            && index.dim() == vector.len()
                    }) {
                        dense = index.search(&vector, allowed.as_ref(), LIST_DEPTH);
                        passages = allowed.as_ref().map_or(index.len(), HashSet::len);
                    }
                }
                query_vec = Some(vector);
            }
        }
        let mode = if query_vec.is_some() {
            self.search_mode()
        } else {
            // Words are all there is. A list cut short on a busy PC is read again with the time
            // the first search gets, or the passage that holds the words can be missing.
            if keyword_partial {
                (bm25, keyword_partial) = self.read()?.search_fts_terms(
                    &terms,
                    &filter,
                    LIST_DEPTH,
                    msd_index::FTS_FIRST_DEADLINE,
                )?;
            }
            "keyword_only"
        };

        // Fusion.
        let bm25_ids: Vec<i64> = bm25.iter().map(|hit| hit.chunk_id).collect();
        let dense_ids: Vec<i64> = dense.iter().map(|(id, _)| *id).collect();
        let dense_cos: HashMap<i64, f32> = dense.iter().copied().collect();
        // The keyword hits' rows come first: their vote is the share of the query they contain.
        let mut rows = self.read()?.chunks_by_rowids(&bm25_ids)?;
        let mut asked = Asked::new(query, &terms);
        let coverages: HashMap<i64, f64> = rows
            .iter()
            .map(|(id, row)| (*id, asked.coverage(row)))
            .collect();
        let vote = |id: i64| {
            if terms.content_stems.is_empty() {
                return 1.0;
            }
            coverages.get(&id).copied().unwrap_or(0.0)
        };
        let fused = hybrid(&bm25_ids, &vote, &dense_ids);

        // Materialize candidates (one statement for the meaning-only rest, fused order kept).
        let mut candidates: Vec<Candidate> = Vec::new();
        {
            let wanted: Vec<i64> = fused
                .iter()
                .take(LIST_DEPTH)
                .map(|item| item.id)
                .filter(|id| !rows.contains_key(id))
                .collect();
            rows.extend(self.read()?.chunks_by_rowids(&wanted)?);
            for item in fused.iter().take(LIST_DEPTH) {
                let Some(row) = rows.remove(&item.id) else {
                    continue;
                };
                let coverage = coverages
                    .get(&item.id)
                    .copied()
                    .unwrap_or_else(|| asked.coverage(&row));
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
                    score: item.score,
                    ce: None,
                    coverage,
                });
            }
        }
        Ok(Retrieved {
            filter,
            language,
            terms,
            bm25,
            keyword_coverage: coverages,
            dense,
            query_vec,
            passages,
            mode,
            candidates,
            keyword_partial,
        })
    }

    /// What the reranker would read for this search, or `None` when it would not run.
    pub fn rerank_job(&self, request: &SearchQuery) -> Option<RerankJob> {
        if request.rerank == Some(false) {
            return None;
        }
        let reranker = (self.reranker)()?;
        let found = self.retrieve(request).ok()?;
        let passages = rerank_parts(
            &found.candidates,
            &found.terms.content_stems,
            reranker.max_passages(),
        );
        (!passages.is_empty()).then(|| RerankJob {
            reranker,
            query: request.query.trim().to_string(),
            passages,
        })
    }

    pub(crate) fn run_search(
        &self,
        request: &SearchQuery,
        limit: usize,
    ) -> Result<SearchRun, String> {
        self.run_search_switched(request, limit, &EvalSwitches::default())
    }

    pub(crate) fn run_search_switched(
        &self,
        request: &SearchQuery,
        limit: usize,
        switches: &EvalSwitches,
    ) -> Result<SearchRun, String> {
        let query = request.query.trim();
        let Retrieved {
            filter,
            language,
            terms,
            bm25,
            dense,
            query_vec,
            passages,
            mode,
            mut candidates,
            keyword_partial,
            ..
        } = self.retrieve(request)?;

        // Answerability, judged on the fused order: the same with and without a reranker.
        let floor = switches.floor.unwrap_or(self.floor);
        let features = floor_features(
            &bm25,
            &dense,
            query_vec.is_some(),
            &candidates,
            terms.content_stems.len(),
            &request.query,
            passages,
        );
        let p = if candidates.is_empty() {
            0.0
        } else {
            answerability(&features, &floor)
        };
        let confidence = if candidates.is_empty() {
            Confidence::None
        } else {
            judge(&features, &floor)
        };

        // Optional rerank.
        let mut rerank_mode = "none".to_string();
        if request.rerank != Some(false) && !candidates.is_empty() {
            if let Some(reranker) = (self.reranker)() {
                let parts = rerank_parts(&candidates, &terms.content_stems, RERANK_TOP);
                match rerank_head(reranker.as_ref(), query, &parts) {
                    Ok(ranked) => {
                        let mut slots: Vec<Option<Candidate>> =
                            candidates.into_iter().map(Some).collect();
                        let mut reordered = Vec::with_capacity(slots.len());
                        for item in ranked {
                            if let Some(mut candidate) = slots[item.index].take() {
                                candidate.ce = Some(item.ce);
                                candidate.score = item.score;
                                reordered.push(candidate);
                            }
                        }
                        for (position, slot) in slots.into_iter().enumerate() {
                            if let Some(mut candidate) = slot {
                                candidate.score = tail_score(position);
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
        let mut told: HashSet<_> = HashSet::new();
        let closest: Vec<Candidate> = candidates
            .iter()
            .filter(|c| told.insert(content_key(&c.row.chunk.text)))
            .take(3)
            .cloned()
            .collect();

        // Per-hit floor.
        let kept: Vec<Candidate> = candidates
            .into_iter()
            .filter(|c| {
                if query_vec.is_some() {
                    keep_hit(c.cos, c.coverage, passages, &floor)
                } else {
                    keep_word_hit(c.coverage, &floor)
                }
            })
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

        // MMR (λ 0.75) on the 256-d prefixes over the post-rerank list (ULTRAPLAN 3.11).
        let deduped = if switches.mmr {
            self.mmr(deduped, query_vec.is_some())
        } else {
            deduped
        };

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
            keyword_partial,
        })
    }

    /// Reorder by maximal marginal relevance over the list's own score; hits without a vector are never penalized, so a keyword-only list keeps its
    /// order.
    fn mmr(
        &self,
        list: Vec<(Candidate, Vec<String>)>,
        dense: bool,
    ) -> Vec<(Candidate, Vec<String>)> {
        if !dense || list.len() <= 2 {
            return list;
        }
        let scores: Vec<f64> = list.iter().map(|(c, _)| c.score).collect();
        let vectors: Vec<Option<Vec<f32>>> = match self.shared.vectors.read() {
            Ok(guard) => list
                .iter()
                .map(|(c, _)| guard.as_ref()?.prefix_vector(c.row.chunk_id))
                .collect(),
            Err(_) => return list,
        };
        let order = mmr_order(&scores, &vectors, MMR_LAMBDA);
        let mut slots: Vec<Option<(Candidate, Vec<String>)>> = list.into_iter().map(Some).collect();
        order
            .into_iter()
            .filter_map(|index| slots[index].take())
            .collect()
    }

    // ------------------------------------------------------------ passages and answers

    /// Small-to-big window around one chunk (MCP `fetch`, the reader, citations).
    pub fn get_passage(&self, chunk_id: &str, window: PassageWindow) -> Result<Passage, String> {
        let store = self.read()?;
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
        let request = answer_request(question, scope);
        let retrieval_query = request.query.clone();
        let limit = scope.max_sources.max(1) * 2;
        let run = self.run_search(&request, limit)?;
        let store = self.read()?;
        let refuse = run.confidence == Confidence::None;
        let mut sources: Vec<AnswerSource> = Vec::new();
        if !refuse {
            let mut hits: Vec<&Candidate> = run.results.iter().map(|(c, _)| c).collect();
            // A question about one transcript has no other talk to be mixed up with.
            if scope.transcript_id.is_none() {
                let scores: Vec<Option<f32>> = hits.iter().map(|hit| hit.ce).collect();
                let mut keep = for_the_answer(&scores).into_iter();
                hits.retain(|_| keep.next().unwrap_or(true));
            }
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
                    candidate.score,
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
        let store = self.read()?;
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
        self.read().ok()?.fetch_chunk(public_id).ok().flatten()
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
        self.read()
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

    /// Free space inside `corpus.sqlite` (bytes). After the schema v3 upgrade of an older
    /// library this is the old vector space; [`Engine::compact`] gives it back to the disk.
    pub fn free_bytes(&self) -> Result<u64, String> {
        self.read()?.free_bytes()
    }

    /// `VACUUM` the corpus (idle time only: it blocks search while it runs).
    pub fn compact(&self) -> Result<(), String> {
        self.store()?.compact()
    }
}

/// Short follow-ups (≤ 6 content words, or a deictic word) get the previous question prepended.
pub fn follow_up_query(question: &str, previous: Option<&str>) -> String {
    let Some(previous) = previous.map(str::trim).filter(|p| !p.is_empty()) else {
        return question.trim().to_string();
    };
    use msd_normalize::noise::{is_stopword, refers_back};
    let words = word_tokens(&V1Normalizer.normalize(question));
    // English and Greek are read together, as people mix the two.
    let own = msd_normalize::lang::detect_latin(question).filter(|language| *language != "en");
    let content = words.iter().filter(|w| !is_stopword(w, own)).count();
    if content <= 6 || words.iter().any(|w| refers_back(w, own)) {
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
    use std::time::Duration;

    use msd_types::Embedder;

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
        let engine = Engine::assemble(store, None, None, None, options_with(Some(second))).unwrap();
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
        // One word of five ("weather") is no confident match, but a person may want to see it.
        assert_eq!(response.closest.len(), 1);
        let nothing = engine.search("zebra");
        assert_eq!(nothing.confidence, "none");
        assert!(nothing.closest.is_empty());
        let found = engine.search("kept the words");
        assert_eq!(found.confidence, "high");
        assert!(found.closest.is_empty());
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
        // Search shows both; the answer is written from the one that has to do with it.
        assert_eq!(response.results.len(), 2);
        let context = engine
            .answer_context("pricing", None, None, None, "t2", false)
            .unwrap();
        assert_eq!(context.sources.len(), 1);
        assert_eq!(context.sources[0].n, 1);
        assert!(context.sources[0].text.contains("second"));
        let mut no_rerank = SearchQuery {
            query: "pricing".into(),
            ..Default::default()
        };
        no_rerank.rerank = Some(false);
        assert_eq!(engine.search_with(&no_rerank).unwrap().rerank_mode, "none");
    }

    /// A reranker behind a server: remembers what it read, and reads `max` passages at first,
    /// all of them once it has found itself quick.
    struct Recorder {
        max: usize,
        read: Mutex<Vec<(String, Vec<String>)>>,
    }
    impl Reranker for Recorder {
        fn model_id(&self) -> String {
            "recorder".into()
        }
        fn rerank(&self, query: &str, passages: &[String]) -> Result<Vec<f32>, String> {
            self.read
                .lock()
                .unwrap()
                .push((query.to_string(), passages.to_vec()));
            Ok(vec![0.0; passages.len()])
        }
        fn max_passages(&self) -> usize {
            if self.read.lock().unwrap().is_empty() {
                self.max
            } else {
                usize::MAX
            }
        }
        fn ready_scores(
            &self,
            query: &str,
            passages: &[String],
        ) -> Result<Vec<Option<f32>>, String> {
            let read = self.read.lock().unwrap();
            Ok(passages
                .iter()
                .map(|p| {
                    read.iter()
                        .any(|(q, texts)| q == query && texts.contains(p))
                        .then_some(0.0)
                })
                .collect())
        }
    }

    #[test]
    fn a_search_reads_nothing_itself_and_uses_what_the_job_read() {
        let recorder = Arc::new(Recorder {
            max: 2,
            read: Mutex::new(Vec::new()),
        });
        let mut options = options_with(None);
        let source = Arc::clone(&recorder);
        options.reranker = Arc::new(move || Some(source.clone() as Arc<dyn Reranker>));
        let mut engine = Engine::new_with(options).unwrap();
        for (name, text) in [
            ("a.txt", "Pricing starts at ten."),
            ("b.txt", "Pricing for teams is thirty."),
            ("c.txt", "Pricing changed in the autumn."),
        ] {
            engine
                .import_bytes(name, format!("[00:01] {text}\n").as_bytes())
                .unwrap();
        }
        let request = SearchQuery {
            query: " pricing ".into(),
            ..Default::default()
        };
        // Nothing read yet: the search keeps its order and does not wait.
        assert_eq!(
            engine.search_with(&request).unwrap().rerank_mode,
            "fast mode"
        );
        // Taking the job reads nothing; running it needs no engine.
        let job = engine.rerank_job(&request).expect("a reranker is there");
        assert!(recorder.read.lock().unwrap().is_empty());
        job.run();
        let response = engine.search_with(&request).unwrap();
        assert_eq!(response.rerank_mode, "on");
        let scored = |r: &SearchResponse| {
            let hits = r.results.iter();
            hits.filter(|hit| hit.rerank_score.is_some()).count()
        };
        assert_eq!((response.results.len(), scored(&response)), (3, 2));
        {
            // Now it would read all three, and still the search asked for nothing.
            let read = recorder.read.lock().unwrap();
            assert_eq!(read.len(), 1);
            assert_eq!(read[0].1.len(), 2, "no more than this PC reads in time");
        }
        // The same for a question in the chat.
        let job = engine.answer_rerank_job("pricing?", None, None, None, "t2", false);
        job.expect("a reranker is there").run();
        engine
            .answer_context("pricing?", None, None, None, "t2", false)
            .unwrap();
        assert_eq!(recorder.read.lock().unwrap().len(), 2);
        // Nothing to read: no job.
        let off = SearchQuery {
            rerank: Some(false),
            ..request
        };
        assert!(engine.rerank_job(&off).is_none());
        let nothing = SearchQuery {
            query: "zebra".into(),
            ..Default::default()
        };
        assert!(engine.rerank_job(&nothing).is_none());
    }

    /// A search model that is busy reading transcripts: it gets to a question only when that
    /// waits patiently, if at all.
    struct BusyEmbedder {
        words: Arc<WordHashEmbedder>,
        quick: AtomicUsize,
        patient: AtomicUsize,
        patient_takes: Option<Duration>,
    }

    impl Embedder for BusyEmbedder {
        fn model_id(&self) -> String {
            self.words.model_id()
        }
        fn dim(&self) -> usize {
            self.words.dim()
        }
        fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            self.words.embed_documents(texts)
        }
        fn embed_query(&self, _: &str) -> Result<Vec<f32>, String> {
            self.quick.fetch_add(1, Ordering::Relaxed);
            Err("busy".into())
        }
        fn embed_query_patiently(&self, text: &str) -> Result<Vec<f32>, String> {
            self.patient.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(self.patient_takes.ok_or("busy")?);
            self.words.embed_query(text)
        }
    }

    fn busy_engine(patient_takes: Option<Duration>) -> (Engine, Arc<BusyEmbedder>) {
        let busy = Arc::new(BusyEmbedder {
            words: WordHashEmbedder::new("m-busy"),
            quick: AtomicUsize::new(0),
            patient: AtomicUsize::new(0),
            patient_takes,
        });
        let mut options = options_with(None);
        let source = Arc::clone(&busy);
        options.embedder = Arc::new(move || Some(source.clone() as Arc<dyn Embedder>));
        options.reranker = Arc::new(|| Some(Arc::new(CountingReranker) as Arc<dyn Reranker>));
        let mut engine = Engine::new_with(options).unwrap();
        for (name, text) in [
            ("a.txt", "Pricing starts at ten for small teams."),
            ("b.txt", "The harbor is quiet in the winter."),
        ] {
            engine
                .import_bytes(name, format!("[00:01] {text}\n").as_bytes())
                .unwrap();
        }
        engine.embed_pending().unwrap();
        (engine, busy)
    }

    /// Scores every passage the same.
    struct CountingReranker;

    impl Reranker for CountingReranker {
        fn model_id(&self) -> String {
            "same".into()
        }
        fn rerank(&self, _: &str, passages: &[String]) -> Result<Vec<f32>, String> {
            Ok(vec![0.0; passages.len()])
        }
    }

    #[test]
    fn a_search_waits_once_for_a_busy_model_and_a_patient_one_gets_the_meaning() {
        let (engine, busy) = busy_engine(Some(Duration::ZERO));
        let request = SearchQuery {
            query: "pricing for teams".into(),
            ..Default::default()
        };
        let counts = || {
            let (quick, patient) = (&busy.quick, &busy.patient);
            (
                quick.load(Ordering::Relaxed),
                patient.load(Ordering::Relaxed),
            )
        };
        engine.question_job(&request, false).expect("open").run();
        assert_eq!(counts(), (1, 0));
        // The reranker's candidates and the search itself both need the vector, and neither asks
        // the busy model again.
        engine.rerank_job(&request).expect("words found it").run();
        let words = engine.search_with(&request).unwrap();
        assert_eq!(words.search_mode, "keyword_only");
        assert_eq!(words.results.len(), 1);
        assert_eq!(counts(), (1, 0));
        // The second reading of the same search is worth waiting for, right after the miss.
        engine.question_job(&request, true).expect("open").run();
        assert_eq!(engine.search_with(&request).unwrap().search_mode, "hybrid");
        assert_eq!(counts(), (1, 1));
        assert!(engine.question_job(&request, true).is_none(), "known now");
        let blank = SearchQuery::default();
        assert!(engine.question_job(&blank, true).is_none());
    }

    #[test]
    fn an_import_between_reading_a_question_and_its_search_keeps_the_meaning() {
        let (mut engine, busy) = busy_engine(Some(Duration::ZERO));
        let request = SearchQuery {
            query: "pricing for teams".into(),
            ..Default::default()
        };
        engine.question_job(&request, true).expect("open").run();
        // The importer had the lock when the question was read, and clears the cache.
        engine
            .import_bytes("c.txt", b"[00:01] The lantern is made of copper.\n")
            .unwrap();
        assert_eq!(engine.query_cache_len(), (0, 0));
        let found = engine.search_with(&request).unwrap();
        assert_eq!(found.search_mode, "partial_hybrid");
        assert_eq!(busy.quick.load(Ordering::Relaxed), 0, "asked again");
    }

    #[test]
    fn a_question_for_the_answer_model_is_read_patiently_and_can_be_stopped() {
        let (engine, busy) = busy_engine(Some(Duration::from_secs(4)));
        let ask = || engine.answer_question_job("pricing for teams?", None);
        let started = Instant::now();
        assert!(!ask().expect("open").run_until(&|| true));
        assert!(started.elapsed() < Duration::from_secs(3), "Stop waited");
        // What was being read is kept for the next try.
        let until = Instant::now() + Duration::from_secs(60);
        while ask().is_some() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        let context = engine
            .answer_context("pricing for teams?", None, None, None, "t2", false)
            .unwrap();
        assert_eq!(context.search_mode, "hybrid");
        assert_eq!(busy.quick.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_search_by_words_alone_shows_weak_matches_and_calls_them_low() {
        // Found on a real laptop: with the search model busy, "budget de départ 145 euros" found
        // nothing although the talk says two of the words, because the cut that goes with a
        // cosine was used without one.
        let mut engine = Engine::new_with(options_with(None)).unwrap();
        engine
            .import_bytes("a.txt", b"[00:01] The harbor is quiet in the winter.\n")
            .unwrap();
        let weak = engine.search("harbor violin glacier");
        assert_eq!(weak.search_mode, "keyword_only");
        assert_eq!((weak.results.len(), weak.confidence.as_str()), (1, "low"));
        let none = engine.search("harbor violin glacier pepper lantern");
        assert_eq!((none.results.len(), none.confidence.as_str()), (0, "none"));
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

    #[test]
    fn pause_reasons_resume_only_when_none_is_left() {
        let engine = Engine::new_with(options_with(None)).unwrap();
        assert!(!engine.embedding_paused());
        engine.pause_embedding(PauseReason::SafeMode);
        engine.pause_embedding(true); // the first API: Answer
        engine.pause_embedding(PauseReason::Battery);
        assert_eq!(
            engine.embedding_pause_reasons(),
            vec![
                PauseReason::Answer,
                PauseReason::SafeMode,
                PauseReason::Battery
            ]
        );
        engine.pause_embedding(false); // the answer ended
        assert!(
            engine.embedding_paused(),
            "safe mode and battery still hold it"
        );
        engine.resume_embedding(PauseReason::Battery);
        assert!(engine.embedding_paused());
        assert_eq!(engine.stats().pause_reasons, vec!["safe_mode".to_string()]);
        engine.resume_embedding(PauseReason::SafeMode);
        assert!(!engine.embedding_paused());
        assert!(engine.stats().pause_reasons.is_empty());
        // Idempotent: twice paused, once resumed.
        engine.pause_embedding(PauseReason::User);
        engine.pause_embedding(PauseReason::User);
        engine.resume_embedding(PauseReason::User);
        assert!(!engine.embedding_paused());
        for reason in PauseReason::ALL {
            assert_eq!(PauseReason::parse(reason.as_str()), Some(reason));
        }
        assert_eq!(PauseReason::parse("nope"), None);
    }

    #[test]
    fn the_worker_waits_while_any_reason_is_set() {
        let root = temp_root("pause-worker");
        let embedder = WordHashEmbedder::new("m-pause");
        let mut options = options_with(Some(embedder.clone()));
        options.embed_worker = true;
        let mut engine = Engine::open_with(&root, options).unwrap();
        engine.pause_embedding(PauseReason::Battery);
        engine.import_bytes("interview.txt", INTERVIEW).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1_500));
        assert_eq!(
            engine.stats().vectors,
            0,
            "nothing embedded while on battery"
        );
        assert_eq!(engine.stats().embedding_state, "paused");
        engine.resume_embedding(PauseReason::Battery);
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        while engine.stats().pending_embeddings > 0 && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(engine.stats().pending_embeddings, 0);
        drop(engine);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn same_vector_space_ignores_quantization_and_file_hash() {
        use crate::embed_queue::{base_model, same_vector_space};
        assert_eq!(
            base_model("embeddinggemma-2-Q8_0-2188ac1d"),
            "embeddinggemma-2"
        );
        assert!(same_vector_space(
            "embeddinggemma-2-Q8_0-2188ac1d",
            "embeddinggemma-2-Q4_K_M-99aa00bb"
        ));
        assert!(same_vector_space(
            "embeddinggemma-2-F16",
            "embeddinggemma-2-Q8_0"
        ));
        assert!(!same_vector_space("embeddinggemma-2-Q8_0", "bge-m3-Q8_0"));
        assert!(!same_vector_space("m-a", "m-b"));
        assert!(same_vector_space("m-a", "m-a"));
    }

    /// Same words, other vector space for one of them: shifts every dimension by 7.
    struct Shifted(String);
    impl Embedder for Shifted {
        fn model_id(&self) -> String {
            self.0.clone()
        }
        fn dim(&self) -> usize {
            64
        }
        fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            Ok(texts.iter().map(|t| hash_vec(t)).collect())
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            Ok(hash_vec(text))
        }
    }

    fn engine_with(root: &Path, embedder: Arc<dyn Embedder>) -> Engine {
        Engine::open_with(
            root,
            EngineOptions {
                embedder: Arc::new(move || Some(embedder.clone())),
                reranker: Arc::new(|| None),
                embed_worker: false,
                floor: FloorParams::default(),
            },
        )
        .unwrap()
    }

    #[test]
    fn a_compatible_model_change_keeps_hybrid_search_until_the_atomic_swap() {
        let root = temp_root("shadow-compatible");
        {
            let mut engine = engine_with(&root, Arc::new(Shifted("gemma-Q8_0-11111111".into())));
            engine.import_bytes("interview.txt", INTERVIEW).unwrap();
            engine.embed_pending().unwrap();
            assert_eq!(engine.search_mode(), "hybrid");
        }
        // The same model in another quantization: the old vectors keep serving.
        let engine = engine_with(&root, Arc::new(Shifted("gemma-Q4_K_M-22222222".into())));
        // The worker (off in tests) loads the serving vectors at start.
        engine
            .shared
            .ensure_loaded("gemma-Q4_K_M-22222222", 64)
            .unwrap();
        let before = engine.stats();
        assert!(before.reembedding);
        assert_eq!(before.reembed_done, 0);
        assert!(before.reembed_total > 0);
        let response = engine.search("kept the words");
        assert_eq!(
            response.search_mode, "hybrid",
            "old vectors serve during the re-embed"
        );
        assert!(response.reembedding);
        assert!(response.results[0].dense_rank.is_some());
        // Embed into the shadow, then the swap happens when it is complete.
        engine.embed_pending().unwrap();
        let after = engine.stats();
        assert!(!after.reembedding, "swapped");
        assert_eq!(after.vectors, after.chunks);
        let response = engine.search("kept the words");
        assert_eq!(response.search_mode, "hybrid");
        assert!(!response.reembedding);
        let store = engine.store().unwrap();
        assert_eq!(
            store.live_model_id().unwrap().as_deref(),
            Some("gemma-Q4_K_M-22222222")
        );
        assert_eq!(store.shadow_progress("gemma-Q4_K_M-22222222").unwrap().0, 0);
        drop(store);
        drop(engine);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_incompatible_model_change_builds_a_shadow_and_keeps_the_old_vectors_on_disk() {
        let root = temp_root("shadow-other");
        {
            let mut engine = engine_with(&root, Arc::new(Shifted("model-a".into())));
            engine.import_bytes("interview.txt", INTERVIEW).unwrap();
            engine.embed_pending().unwrap();
        }
        let engine = engine_with(&root, Arc::new(Shifted("model-b".into())));
        // Another vector space: queries cannot use model-a's vectors.
        assert_eq!(engine.search("kept the words").search_mode, "keyword_only");
        assert!(engine.stats().reembedding);
        {
            let store = engine.store().unwrap();
            assert_eq!(store.live_model_id().unwrap().as_deref(), Some("model-a"));
        }
        engine.embed_pending().unwrap();
        assert_eq!(engine.search("kept the words").search_mode, "hybrid");
        assert!(!engine.stats().reembedding);
        let store = engine.store().unwrap();
        assert!(
            store.load_vectors("model-a").unwrap().is_empty(),
            "old vectors gone after the swap"
        );
        drop(store);
        drop(engine);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn query_vectors_are_cached_on_disk_and_dropped_on_import_and_delete() {
        let root = temp_root("query-cache");
        let embedder = WordHashEmbedder::new("m-cache");
        {
            let mut engine =
                Engine::open_with(&root, options_with(Some(embedder.clone()))).unwrap();
            engine.import_bytes("interview.txt", INTERVIEW).unwrap();
            engine.embed_pending().unwrap();
            engine.search("kept the words");
            engine.search("weather");
            assert_eq!(engine.query_cache_len(), (2, 2));
        }
        // The persisted keys are keyed with this install's secret (R1-W3-10): an unkeyed hash
        // of a guessed search finds nothing in corpus.sqlite.
        let secret_file = root.join("state").join(QUERY_SECRET_FILE);
        let secret = std::fs::read_to_string(&secret_file).unwrap();
        assert_eq!(secret.trim().len(), 64);
        let guess = msd_index::query_cache_key(
            "m-cache",
            msd_index::vectors::EMBED_PROMPT_V,
            &V1Normalizer.normalize("kept the words"),
        );
        {
            let store = SqliteStore::open(msd_types::paths::corpus_db(&root)).unwrap();
            assert_eq!(store.query_cache_get(&guess).unwrap(), None);
        }
        // A new start reads the persisted vectors (same secret).
        let mut engine = Engine::open_with(&root, options_with(Some(embedder.clone()))).unwrap();
        assert_eq!(std::fs::read_to_string(&secret_file).unwrap(), secret);
        engine.shared.ensure_loaded("m-cache", 64).unwrap();
        assert_eq!(engine.query_cache_len(), (0, 2));
        engine.search("kept the words");
        assert_eq!(engine.query_cache_len(), (1, 2));
        // An import clears it.
        engine
            .import_bytes("two.txt", b"Other talk\n[00:05] The harbour opened.\n")
            .unwrap();
        assert_eq!(engine.query_cache_len(), (0, 0));
        engine.search("harbour");
        assert_eq!(engine.query_cache_len().1, 1);
        // A delete too.
        let id = engine.list_transcripts()[0].0.clone();
        engine.delete_transcript(&id).unwrap();
        assert_eq!(engine.query_cache_len(), (0, 0));
        drop(engine);
        // A lost secret: rows keyed with the old one are dropped at the next start.
        {
            let store = SqliteStore::open(msd_types::paths::corpus_db(&root)).unwrap();
            store
                .query_cache_put("old-key", "m-cache", &[1.0], 8)
                .unwrap();
        }
        std::fs::remove_file(&secret_file).unwrap();
        let engine = Engine::open_with(&root, options_with(Some(embedder.clone()))).unwrap();
        assert_eq!(engine.query_cache_len(), (0, 0));
        assert_ne!(std::fs::read_to_string(&secret_file).unwrap(), secret);
        drop(engine);
        let _ = std::fs::remove_dir_all(root);
    }

    /// An engine with its worker, as the app has, and one embedded transcript.
    fn app_engine(root: &Path, model: &str) -> Engine {
        let options = EngineOptions {
            embed_worker: true,
            ..options_with(Some(WordHashEmbedder::new(model)))
        };
        let mut engine = Engine::open_with(root, options).unwrap();
        engine.import_bytes("interview.txt", INTERVIEW).unwrap();
        wait_until("the passages were not embedded", || {
            let stats = engine.stats();
            stats.vectors > 0 && stats.vectors == stats.chunks
        });
        engine
    }

    fn wait_until(what: &str, done: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < until, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// 25 Dec: on a hard disk that was reading a 1.3 GB model, one search waited 10.9 s for its
    /// own query vector to be saved, and an import or an embedding batch could hold it up the
    /// same way. Whatever is being written, reading the library does not wait for it.
    #[test]
    fn reading_the_library_never_waits_for_a_write() {
        let root = temp_root("read-while-writing");
        let engine = app_engine(&root, "m-read");
        let id = engine.list_transcripts()[0].0.clone();
        let shared = Arc::clone(&engine.shared);
        let writing = shared.store.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let response = engine.search("kept the words");
            let libraries = engine.list_libraries().map(|l| l.len());
            let transcripts = engine.transcripts(None).map(|t| t.len());
            let transcript = engine.transcript(&id).map(|t| t.is_some());
            let lines = engine.read_transcript(&id).map(|l| l.len());
            let chunks = engine.stats().chunks;
            let _ = tx.send((response, libraries, transcripts, transcript, lines, chunks));
            engine
        });
        let read = rx.recv_timeout(Duration::from_secs(20));
        drop(writing);
        let engine = reader.join().unwrap();
        let (response, libraries, transcripts, transcript, lines, chunks) =
            read.expect("a search waited for a write");
        assert_eq!(response.search_mode, "hybrid");
        assert!(!response.results.is_empty());
        assert_eq!(
            (libraries, transcripts, transcript),
            (Ok(1), Ok(1), Ok(true))
        );
        assert!(lines.is_some_and(|n| n > 0) && chunks > 0);
        drop((engine, shared));
        let _ = std::fs::remove_dir_all(root);
    }

    /// The worker saves the query vectors a search found; a search the library forgot since
    /// (an import or a delete drops them) is not saved after all.
    #[test]
    fn query_vectors_are_saved_after_the_search_and_not_once_forgotten() {
        let root = temp_root("query-later");
        let engine = app_engine(&root, "m-later");
        let on_disk = || engine.store().unwrap().query_cache_len().unwrap();
        engine.search("weather");
        wait_until("the query vector was not saved", || on_disk() == 1);
        {
            // Nothing can be written while this is held, so this one is still waiting.
            let _writing = engine.shared.store.lock().unwrap();
            engine.search("kept the words");
        }
        engine.invalidate_query_cache();
        engine.shared.save_query_vectors();
        assert_eq!(on_disk(), 0);
        drop(engine);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mmr_and_the_near_duplicate_prompt_work_through_the_engine() {
        let engine = Engine::new_with(options_with(Some(WordHashEmbedder::new("m-mmr")))).unwrap();
        let mut long = String::from("Harbour history\n");
        for i in 0..200 {
            long.push_str(&format!(
                "[{:02}:{:02}] Line {i} tells how the harbour grew with ships and nets number {i}.\n",
                (i * 5) / 60,
                (i * 5) % 60
            ));
        }
        let first = engine.import_file_bytes("harbour.txt", long.as_bytes(), None);
        assert_eq!(first.verdict, "imported");
        assert!(first.near_duplicate.is_none());
        // About 10% of the lines differ: imported, with the "same transcript?" verdict.
        let edited: String = long
            .lines()
            .enumerate()
            .map(|(i, line)| {
                if i % 20 == 0 && i > 0 {
                    format!(
                        "[{:02}:{:02}] A different line {i}.",
                        (i * 5) / 60,
                        (i * 5) % 60
                    )
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let second = engine.import_file_bytes("harbour copy.txt", edited.as_bytes(), None);
        assert_eq!(second.verdict, "imported");
        let near = second.near_duplicate.clone().expect("asks");
        assert_eq!(near.transcript_id, first.transcript.as_ref().unwrap().id);
        assert_eq!(near.title, "Harbour history");
        let second_id = second.transcript.as_ref().unwrap().id.clone();
        let first_id = near.transcript_id.clone();
        assert!(engine.keep_both(&first_id, &second_id).unwrap());
        assert!(engine.keep_both(&first_id, &first_id).is_err());
        // Merge folds the copy into the first.
        let kept = engine.merge_duplicate(&first_id, &second_id).unwrap();
        assert_eq!(kept.id, first_id);
        assert!(engine.transcript(&second_id).unwrap().is_none());
        // Rejections carry a stable kind.
        let rejected = engine.import_file_bytes("empty.txt", b"   ", None);
        assert_eq!(rejected.verdict, "rejected");
        assert_eq!(rejected.reason_kind.as_deref(), Some("empty"));
        // MMR keeps the best hit first.
        engine.embed_pending().unwrap();
        let plain = engine.search("harbour ships nets");
        assert!(!plain.results.is_empty());
        assert_eq!(plain.search_mode, "hybrid");
    }

    static INIT_RAN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn count_init() {
        INIT_RAN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    #[test]
    fn the_background_embed_thread_runs_the_app_init_first() {
        crate::set_background_thread_init(Some(count_init));
        let root = temp_root("thread-init");
        let mut options = options_with(None);
        options.embed_worker = true;
        let engine = Engine::open_with(&root, options).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while INIT_RAN.load(std::sync::atomic::Ordering::SeqCst) == 0
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        crate::set_background_thread_init(None);
        assert!(INIT_RAN.load(std::sync::atomic::Ordering::SeqCst) >= 1);
        drop(engine);
        let _ = std::fs::remove_dir_all(&root);
    }
}
