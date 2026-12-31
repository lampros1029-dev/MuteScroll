//! Background embedding queue (ULTRAPLAN 3.7). Keyword search works the moment a file is
//! imported; this worker then embeds chunks in batches of up to 32 with the embedder published in
//! `msd_types::models()`, writes the vectors to `chunk_vec` with the model id, and adds them to
//! the in-memory matrix. A different model id makes every chunk pending again (re-embed); search
//! reports `partial_hybrid` until it finishes. The worker never holds the store lock while the
//! model runs, and exits when its engine is dropped.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use msd_index::{SqliteStore, VectorPlan, VectorRow};
use msd_retrieve::dense::{encode, EncodedVector, VectorIndex};
use msd_types::backend::paced_batch;
use msd_types::{Embedder, Reranker};

pub const EMBED_BATCH: usize = 32;
/// Passages in the first batch, and how long a batch may take: its vectors are saved when all of
/// it is done, so on a slow PC a large one would lose minutes of work when the app closes.
const FIRST_BATCH: usize = 2;
const BATCH_TARGET: Duration = Duration::from_secs(10);
/// `Shared::chunk_total` before the first count.
const CHUNKS_UNKNOWN: u64 = u64::MAX;
const IDLE_WAIT: Duration = Duration::from_secs(5);
const NO_MODEL_WAIT: Duration = Duration::from_secs(2);
const PAUSED_WAIT: Duration = Duration::from_secs(1);
const FAILURE_BACKOFF: Duration = Duration::from_secs(10);
/// Longest the worker waits for the start warm-up before loading vectors anyway.
const WARM_WAIT: Duration = Duration::from_secs(120);

/// Where the engine gets its models. The default reads `msd_types::models()`; tests inject fakes.
pub type EmbedderSource = Arc<dyn Fn() -> Option<Arc<dyn Embedder>> + Send + Sync>;
pub type RerankerSource = Arc<dyn Fn() -> Option<Arc<dyn Reranker>> + Send + Sync>;

pub fn registry_embedder() -> EmbedderSource {
    Arc::new(|| msd_types::models().embedder())
}

pub fn registry_reranker() -> RerankerSource {
    Arc::new(|| msd_types::models().reranker())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedState {
    Idle,
    WaitingForModel,
    Running,
    Paused,
    Failed,
    // States of the first queue version, kept for callers.
    Queued,
    Ready,
}

impl EmbedState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle | Self::Ready => "idle",
            Self::WaitingForModel => "waiting_for_model",
            Self::Running | Self::Queued => "running",
            Self::Paused => "paused",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EmbedStatus {
    pub state: EmbedState,
    pub error: Option<String>,
    pub embedded_total: u64,
    pub model_id: Option<String>,
}

impl Default for EmbedStatus {
    fn default() -> Self {
        Self {
            state: EmbedState::Idle,
            error: None,
            embedded_total: 0,
            model_id: None,
        }
    }
}

/// Wakes the worker early (after an import, a model change or a resume).
#[derive(Default)]
pub struct Signal {
    generation: Mutex<u64>,
    cv: Condvar,
}

impl Signal {
    pub fn wake(&self) {
        if let Ok(mut generation) = self.generation.lock() {
            *generation = generation.wrapping_add(1);
        }
        self.cv.notify_all();
    }

    /// How often it was woken so far.
    pub fn count(&self) -> u64 {
        self.generation.lock().map(|g| *g).unwrap_or(0)
    }

    /// Sleep until it is woken or `timeout` is over. `seen` is the [`Signal::count`] from before
    /// the caller looked for work: a wake-up since then returns at once, so none is lost.
    pub fn wait(&self, seen: u64, timeout: Duration) {
        let Ok(guard) = self.generation.lock() else {
            std::thread::sleep(timeout);
            return;
        };
        let _ = self
            .cv
            .wait_timeout_while(guard, timeout, |generation| *generation == seen);
    }
}

/// Where the serving vectors come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Live,
    Shadow,
}

/// The model part of an embedder id: the file hash (8 hex digits) and the quantization tag
/// (`Q8_0`, `Q4_K_M`, `IQ4_XS`, `F16`, `BF16`, `F32`) are dropped, lower case.
/// `embeddinggemma-2-Q8_0-2188ac1d` → `embeddinggemma-2`.
pub fn base_model(id: &str) -> String {
    let mut parts: Vec<&str> = id.split('-').collect();
    let is_hash = |p: &str| p.len() == 8 && p.chars().all(|c| c.is_ascii_hexdigit());
    let is_quant = |p: &str| {
        let lower = p.to_ascii_lowercase();
        let digits_after = |prefix: &str| {
            lower
                .strip_prefix(prefix)
                .and_then(|rest| rest.chars().next())
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
        };
        matches!(lower.as_str(), "f16" | "bf16" | "f32") || digits_after("q") || digits_after("iq")
    };
    if parts.len() > 1 && parts.last().map(|p| is_hash(p)).unwrap_or(false) {
        parts.pop();
    }
    if parts.len() > 1 && parts.last().map(|p| is_quant(p)).unwrap_or(false) {
        parts.pop();
    }
    parts.join("-").to_ascii_lowercase()
}

/// Two embedder ids share a vector space when they name the same model and differ only in the
/// quantization or the file (a query embedded by one can search vectors of the other).
pub fn same_vector_space(a: &str, b: &str) -> bool {
    a == b || {
        let base = base_model(a);
        !base.is_empty() && base == base_model(b)
    }
}

/// Why background embedding is paused. Embedding runs only when no reason is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PauseReason {
    /// An answer is streaming (the chat model needs the CPU and memory).
    Answer,
    /// Safe mode: no background embedding (plan 7.7).
    SafeMode,
    /// On battery (plan 3.7: paused on battery by default).
    Battery,
    /// The user paused it.
    User,
}

impl PauseReason {
    pub const ALL: [PauseReason; 4] = [Self::Answer, Self::SafeMode, Self::Battery, Self::User];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Answer => "answer",
            Self::SafeMode => "safe_mode",
            Self::Battery => "battery",
            Self::User => "user",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value.trim())
    }

    fn bit(self) -> u8 {
        match self {
            Self::Answer => 1,
            Self::SafeMode => 2,
            Self::Battery => 4,
            Self::User => 8,
        }
    }
}

/// What [`crate::Engine::pause_embedding`] is asked to do. `true`/`false` (the first API) map to
/// pausing or resuming [`PauseReason::Answer`]; a reason adds that reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseRequest {
    Pause(PauseReason),
    Resume(PauseReason),
}

impl From<bool> for PauseRequest {
    fn from(paused: bool) -> Self {
        if paused {
            Self::Pause(PauseReason::Answer)
        } else {
            Self::Resume(PauseReason::Answer)
        }
    }
}

impl From<PauseReason> for PauseRequest {
    fn from(reason: PauseReason) -> Self {
        Self::Pause(reason)
    }
}

/// The set of active pause reasons (one bit each).
#[derive(Debug, Default)]
pub struct PauseSet(AtomicU8);

impl PauseSet {
    pub fn apply(&self, request: PauseRequest) {
        match request {
            PauseRequest::Pause(reason) => self.0.fetch_or(reason.bit(), Ordering::SeqCst),
            PauseRequest::Resume(reason) => self.0.fetch_and(!reason.bit(), Ordering::SeqCst),
        };
    }

    pub fn is_paused(&self) -> bool {
        self.0.load(Ordering::SeqCst) != 0
    }

    pub fn reasons(&self) -> Vec<PauseReason> {
        let bits = self.0.load(Ordering::SeqCst);
        PauseReason::ALL
            .into_iter()
            .filter(|reason| bits & reason.bit() != 0)
            .collect()
    }
}

/// A query's vector on its way to the `query_cache` table.
#[derive(Debug, Clone)]
pub struct QueryVector {
    pub key: String,
    pub model_id: String,
    pub vector: Vec<f32>,
}

/// Query vectors kept in the `query_cache` table (least recently used ones go first).
pub const QUERY_CACHE_SIZE: usize = 2_000;
/// Query vectors that wait to be saved; beyond this the oldest is not saved (it is only a cache).
const QUERY_VECTORS_WAITING: usize = 256;

/// State shared by the engine and its worker thread.
pub struct Shared {
    /// The connection that writes. A write can hold it for seconds: with other work on a hard
    /// disk (loading a 1.3 GB model) one flush took 10.9 s (25 Dec measurement).
    pub store: Mutex<SqliteStore>,
    /// A second connection that only reads, so nothing being written holds a search up
    /// (`None` for an in-memory library, which has a single connection).
    reader: Option<Mutex<SqliteStore>>,
    query_vectors: Mutex<Vec<QueryVector>>,
    /// Vectors of the model currently loaded (`None` until the first load).
    pub vectors: RwLock<Option<VectorIndex>>,
    pub status: Mutex<EmbedStatus>,
    pub signal: Signal,
    /// Active pause reasons; the worker waits while any is set.
    pub paused: PauseSet,
    /// Set when the start warm-up has read the file (or none runs). The worker loads vectors
    /// only after it: on a cold HDD the vector table read in key order took 66 s, after the
    /// sequential warm-up 0.5 s (24 Dec measurement).
    pub warmed: AtomicBool,
    pub stop: AtomicBool,
    /// Chunks in the corpus (kept in step by imports and deletes) for the search mode.
    pub chunk_total: AtomicU64,
    /// Passages in the next batch (see [`msd_types::backend::paced_batch`]).
    batch: AtomicUsize,
    pub embedder: EmbedderSource,
}

impl Shared {
    pub fn new(
        store: SqliteStore,
        reader: Option<SqliteStore>,
        embedder: EmbedderSource,
    ) -> Result<Self, String> {
        // Counted on first use, not here: a COUNT over a large library is thousands of random
        // reads on a cold HDD, and opening the library must stay fast (plan 3.15 cold start).
        let chunks = CHUNKS_UNKNOWN;
        Ok(Self {
            store: Mutex::new(store),
            reader: reader.map(Mutex::new),
            query_vectors: Mutex::new(Vec::new()),
            vectors: RwLock::new(None),
            status: Mutex::new(EmbedStatus::default()),
            signal: Signal::default(),
            paused: PauseSet::default(),
            warmed: AtomicBool::new(true),
            stop: AtomicBool::new(false),
            chunk_total: AtomicU64::new(chunks),
            batch: AtomicUsize::new(FIRST_BATCH),
            embedder,
        })
    }

    /// The connection for reading: see [`Self::reader`]. It sees every finished write.
    pub fn read(&self) -> Option<MutexGuard<'_, SqliteStore>> {
        self.reader.as_ref().unwrap_or(&self.store).lock().ok()
    }

    /// Hand a query's vector to the worker, which saves it ([`Self::save_query_vectors`]).
    pub fn save_query_vector_later(&self, vector: QueryVector) {
        if let Ok(mut waiting) = self.query_vectors.lock() {
            waiting.retain(|v| v.key != vector.key);
            if waiting.len() >= QUERY_VECTORS_WAITING {
                waiting.remove(0);
            }
            waiting.push(vector);
        }
    }

    /// Save the query vectors that wait. They are taken only once this can write, so
    /// [`Self::forget_query_vectors`] never misses one that is on its way.
    pub fn save_query_vectors(&self) {
        let some = self.query_vectors.lock().is_ok_and(|v| !v.is_empty());
        if !some {
            return;
        }
        let Ok(store) = self.store.lock() else {
            return;
        };
        let waiting = self
            .query_vectors
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default();
        for v in waiting {
            let _ = store.query_cache_put(&v.key, &v.model_id, &v.vector, QUERY_CACHE_SIZE);
        }
    }

    /// Drop every cached query vector: those that wait and those on disk.
    pub fn forget_query_vectors(&self) {
        let Ok(store) = self.store.lock() else {
            return;
        };
        if let Ok(mut waiting) = self.query_vectors.lock() {
            waiting.clear();
        }
        let _ = store.query_cache_clear(None);
    }

    pub fn set_state(&self, state: EmbedState, error: Option<String>) {
        if let Ok(mut status) = self.status.lock() {
            status.state = state;
            status.error = error;
        }
    }

    /// Which vectors serve searches for `model_id` right now (ULTRAPLAN 3.7 shadow re-embed):
    /// `(table, model)`. The live vectors of `model_id`; during a model change the old live
    /// vectors when the two models share a vector space (same model, other quantization or
    /// file), else the new model's shadow vectors as they arrive.
    fn serving_source(
        &self,
        store: &SqliteStore,
        model_id: &str,
        dim: usize,
    ) -> Result<(Source, String), String> {
        Ok(match store.vector_plan(model_id)? {
            VectorPlan::Live => (Source::Live, model_id.to_string()),
            VectorPlan::Shadow { live } => {
                let live_dim = store
                    .load_vectors_dim(&live)?
                    .map(|d| d as usize)
                    .unwrap_or(dim);
                if same_vector_space(&live, model_id) && live_dim == dim {
                    (Source::Live, live)
                } else {
                    (Source::Shadow, model_id.to_string())
                }
            }
        })
    }

    /// Make sure the in-memory matrix holds the vectors that serve `model_id` (one sequential
    /// DB scan when that changes).
    pub fn ensure_loaded(&self, model_id: &str, dim: usize) -> Result<(), String> {
        self.load(model_id, dim, false)
    }

    fn load(&self, model_id: &str, dim: usize, force: bool) -> Result<(), String> {
        let (rows, source_model) = {
            let store = self
                .store
                .lock()
                .map_err(|_| "The library is busy.".to_string())?;
            let (source, source_model) = self.serving_source(&store, model_id, dim)?;
            let loaded = self
                .vectors
                .read()
                .map(|guard| {
                    guard
                        .as_ref()
                        .map(|index| index.model_id() == source_model)
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if loaded && !force {
                return Ok(());
            }
            let rows = match source {
                Source::Live => store.load_vectors(&source_model)?,
                Source::Shadow => store.load_shadow_vectors(&source_model)?,
            };
            (rows, source_model)
        };
        let dim = rows.first().map(|row| row.dim as usize).unwrap_or(dim);
        let mut index = VectorIndex::new(source_model.clone(), dim);
        for row in rows {
            if let Some(vector) = EncodedVector::from_stored(row.dim as usize, &row.v, row.scale) {
                index.upsert(row.chunk_id, &vector);
            }
        }
        if let Ok(mut guard) = self.vectors.write() {
            *guard = Some(index);
        }
        if let Ok(mut status) = self.status.lock() {
            status.model_id = Some(model_id.to_string());
        }
        Ok(())
    }

    /// Vectors in memory that can answer a query embedded by `model_id` (`dim` dimensions):
    /// how many, or `None` when none can.
    pub fn serving_len(&self, model_id: &str, dim: usize) -> Option<usize> {
        let guard = self.vectors.read().ok()?;
        let index = guard.as_ref()?;
        let fits = index.model_id() == model_id
            || (same_vector_space(index.model_id(), model_id) && index.dim() == dim);
        fits.then(|| index.len())
    }

    /// `(done, total)` while a shadow re-embed runs.
    pub fn reembed_progress(&self) -> Option<(u64, u64)> {
        let embedder = (self.embedder)()?;
        let model_id = embedder.model_id();
        let store = self.read()?;
        match store.vector_plan(&model_id).ok()? {
            VectorPlan::Shadow { .. } => store.shadow_progress(&model_id).ok(),
            VectorPlan::Live => None,
        }
    }

    pub fn forget_chunks(&self, chunk_ids: &[i64]) {
        if chunk_ids.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.vectors.write() {
            if let Some(index) = guard.as_mut() {
                for id in chunk_ids {
                    index.remove(*id);
                }
            }
        }
    }

    pub fn refresh_chunk_total(&self) {
        if let Some(store) = self.read() {
            if let Ok(chunks) = store.chunk_count() {
                self.chunk_total.store(chunks, Ordering::Relaxed);
            }
        }
    }

    /// Chunks in the corpus, counted the first time it is needed.
    pub fn chunk_total(&self) -> u64 {
        let total = self.chunk_total.load(Ordering::Relaxed);
        if total != CHUNKS_UNKNOWN {
            return total;
        }
        self.refresh_chunk_total();
        match self.chunk_total.load(Ordering::Relaxed) {
            CHUNKS_UNKNOWN => 0,
            total => total,
        }
    }

    /// Embed one batch. Returns how many chunks were embedded (0 when nothing is pending).
    pub fn run_batch(&self, embedder: &dyn Embedder) -> Result<usize, String> {
        let model_id = embedder.model_id();
        self.ensure_loaded(&model_id, embedder.dim())?;
        let size = self.batch.load(Ordering::Relaxed).clamp(1, EMBED_BATCH);
        let (pending, plan) = {
            let store = self
                .store
                .lock()
                .map_err(|_| "The library is busy.".to_string())?;
            (
                store.pending_embeddings(&model_id, size)?,
                store.vector_plan(&model_id)?,
            )
        };
        if pending.is_empty() {
            if matches!(plan, VectorPlan::Shadow { .. }) {
                // The new model's vectors are complete: swap them in, in one transaction.
                let moved = {
                    let mut store = self
                        .store
                        .lock()
                        .map_err(|_| "The library is busy.".to_string())?;
                    let moved = store.swap_shadow(&model_id)?;
                    if moved > 0 {
                        let _ = store.query_cache_clear(Some(&model_id));
                    }
                    moved
                };
                if moved > 0 {
                    self.load(&model_id, embedder.dim(), true)?;
                }
            }
            return Ok(0);
        }
        let texts: Vec<String> = pending.iter().map(|chunk| chunk.text.clone()).collect();
        let started = Instant::now();
        let vectors = embedder.embed_documents(&texts).inspect_err(|_| {
            // Too much for this PC right now: less the next time, or the same passages could
            // time out again and again.
            self.batch.store((size / 2).max(1), Ordering::Relaxed);
        })?;
        if texts.len() == size {
            let next = paced_batch(size, started.elapsed(), BATCH_TARGET, EMBED_BATCH);
            self.batch.store(next, Ordering::Relaxed);
        }
        if vectors.len() != texts.len() {
            return Err(format!(
                "The embedding model returned {} vectors for {} passages.",
                vectors.len(),
                texts.len()
            ));
        }
        let encoded: Vec<(i64, EncodedVector)> = pending
            .iter()
            .zip(vectors.iter())
            .map(|(chunk, values)| (chunk.chunk_id, encode(values)))
            .collect();
        let rows: Vec<(String, VectorRow)> = pending
            .iter()
            .zip(encoded.iter())
            .map(|(chunk, (chunk_id, vector))| {
                let row = VectorRow {
                    chunk_id: *chunk_id,
                    dim: vector.dim as u32,
                    scale: vector.sfull,
                    v: vector.stored_bytes(),
                };
                (chunk.public_id.clone(), row)
            })
            .collect();
        {
            let mut store = self
                .store
                .lock()
                .map_err(|_| "The library is busy.".to_string())?;
            let plan = store.vector_plan(&model_id)?;
            let written = store.store_embeddings(&model_id, &rows)?;
            if let Ok(mut guard) = self.vectors.write() {
                // The in-memory matrix takes these vectors only when it holds this model (the
                // live table, or the shadow of a model in another vector space). While the old
                // model's vectors serve during a shadow re-embed, they stay as they are.
                let serves_old = guard
                    .as_ref()
                    .map(|index| index.model_id() != model_id)
                    .unwrap_or(false)
                    && matches!(plan, VectorPlan::Shadow { .. });
                if !serves_old {
                    let fits = guard
                        .as_ref()
                        .map(|index| {
                            index.model_id() == model_id && index.dim() == encoded[0].1.dim
                        })
                        .unwrap_or(false);
                    if !fits {
                        *guard = Some(VectorIndex::new(model_id.clone(), encoded[0].1.dim));
                    }
                    if let Some(index) = guard.as_mut() {
                        // A passage deleted while the model worked is not here any more.
                        for (chunk_id, vector) in &encoded {
                            if written.contains(chunk_id) {
                                index.upsert(*chunk_id, vector);
                            }
                        }
                    }
                }
            }
            if plan == VectorPlan::Live {
                store.set_meta("embed_model_id", &model_id)?;
            }
        }
        if let Ok(mut status) = self.status.lock() {
            status.embedded_total += encoded.len() as u64;
            status.model_id = Some(model_id);
        }
        Ok(encoded.len())
    }

    /// Embed everything pending now (tests, CLI, eval). Stops at the first error.
    pub fn drain(&self, embedder: &dyn Embedder) -> Result<usize, String> {
        let mut total = 0;
        loop {
            let done = self.run_batch(embedder)?;
            if done == 0 {
                break;
            }
            total += done;
        }
        Ok(total)
    }

    fn cleanup_old_vectors(&self, model_id: &str) {
        if let Ok(store) = self.store.lock() {
            let _ = store.delete_vectors_except(model_id);
        }
    }
}

static BACKGROUND_THREAD_INIT: std::sync::RwLock<Option<fn()>> = std::sync::RwLock::new(None);

/// Run `init` first on every background embedding thread the engine starts. The app passes
/// `msd_runtime::host::lower_current_thread` (below-normal priority and EcoQoS, plan 4.3); this
/// crate does not depend on the runtime.
pub fn set_background_thread_init(init: Option<fn()>) {
    if let Ok(mut slot) = BACKGROUND_THREAD_INIT.write() {
        *slot = init;
    }
}

/// Start the worker thread. It holds only a weak reference, so dropping the engine stops it.
pub fn spawn_worker(shared: &Arc<Shared>) -> Option<JoinHandle<()>> {
    let weak: Weak<Shared> = Arc::downgrade(shared);
    let init = BACKGROUND_THREAD_INIT.read().ok().and_then(|slot| *slot);
    std::thread::Builder::new()
        .name("msd-embed".into())
        .spawn(move || {
            if let Some(init) = init {
                init();
            }
            worker_loop(weak)
        })
        .ok()
}

fn worker_loop(weak: Weak<Shared>) {
    let started = std::time::Instant::now();
    loop {
        let Some(shared) = weak.upgrade() else {
            return;
        };
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        let seen = shared.signal.count();
        shared.save_query_vectors();
        if !shared.warmed.load(Ordering::Relaxed) && started.elapsed() < WARM_WAIT {
            wait(shared, seen, Duration::from_millis(200));
            continue;
        }
        if shared.paused.is_paused() {
            shared.set_state(EmbedState::Paused, None);
            wait(shared, seen, PAUSED_WAIT);
            continue;
        }
        let Some(embedder) = (shared.embedder)() else {
            shared.set_state(EmbedState::WaitingForModel, None);
            wait(shared, seen, NO_MODEL_WAIT);
            continue;
        };
        shared.set_state(EmbedState::Running, None);
        match shared.run_batch(embedder.as_ref()) {
            Ok(0) => {
                shared.cleanup_old_vectors(&embedder.model_id());
                shared.set_state(EmbedState::Idle, None);
                drop(embedder);
                wait(shared, seen, IDLE_WAIT);
            }
            Ok(_) => continue,
            Err(err) => {
                shared.set_state(EmbedState::Failed, Some(err));
                drop(embedder);
                // Not woken early by what came in meanwhile: the model has just failed.
                let seen = shared.signal.count();
                wait(shared, seen, FAILURE_BACKOFF);
            }
        }
    }
}

/// Sleep until woken or `timeout`; the strong reference ends with the wait.
fn wait(shared: Arc<Shared>, seen: u64, timeout: Duration) {
    shared.signal.wait(seen, timeout);
}

/// First queue version: counts only. Kept for callers.
#[derive(Debug, Clone)]
pub struct EmbedQueue {
    pub pending: usize,
    pub done: usize,
    pub state: EmbedState,
}

impl Default for EmbedQueue {
    fn default() -> Self {
        Self {
            pending: 0,
            done: 0,
            state: EmbedState::Idle,
        }
    }
}

impl EmbedQueue {
    pub fn enqueue(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        self.pending = self.pending.saturating_add(count);
        if self.state != EmbedState::Running {
            self.state = EmbedState::Queued;
        }
    }

    pub fn start(&mut self) {
        if self.pending > 0 {
            self.state = EmbedState::Running;
        }
    }

    pub fn complete_one(&mut self) {
        if self.pending == 0 {
            return;
        }
        self.pending -= 1;
        self.done = self.done.saturating_add(1);
        self.state = if self.pending == 0 {
            EmbedState::Ready
        } else {
            EmbedState::Running
        };
    }

    pub fn fail(&mut self) {
        self.state = EmbedState::Failed;
    }

    pub fn embeddings_enabled(&self) -> bool {
        matches!(self.state, EmbedState::Ready) && self.done > 0
    }
}

/// True when an embedder is published in the process registry.
pub fn embeddings_enabled() -> bool {
    msd_types::models().embedder().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_reaches_ready_without_blocking_keyword_search() {
        let mut queue = EmbedQueue::default();
        queue.enqueue(2);
        queue.start();
        queue.complete_one();
        assert_eq!(queue.state, EmbedState::Running);
        queue.complete_one();
        assert!(queue.embeddings_enabled());
    }

    #[test]
    fn signal_wakes_a_waiter() {
        let signal = Arc::new(Signal::default());
        let other = signal.clone();
        let seen = signal.count();
        let started = std::time::Instant::now();
        let handle = std::thread::spawn(move || other.wait(seen, Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(50));
        signal.wake();
        handle.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn a_wake_up_before_the_wait_is_not_lost() {
        // An import that ended between "nothing to do" and the sleep waited 5 s for its turn.
        let signal = Signal::default();
        let seen = signal.count();
        signal.wake();
        let started = std::time::Instant::now();
        signal.wait(seen, Duration::from_secs(60));
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
