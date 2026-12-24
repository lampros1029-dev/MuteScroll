//! Background embedding queue (ULTRAPLAN 3.7). Keyword search works the moment a file is
//! imported; this worker then embeds chunks in batches of 32 with the embedder published in
//! `msd_types::models()`, writes the vectors to `chunk_vec` with the model id, and adds them to
//! the in-memory matrix. A different model id makes every chunk pending again (re-embed); search
//! reports `partial_hybrid` until it finishes. The worker never holds the store lock while the
//! model runs, and exits when its engine is dropped.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use msd_index::{SqliteStore, VectorRow};
use msd_retrieve::dense::{encode, EncodedVector, VectorIndex};
use msd_types::{Embedder, Reranker};

pub const EMBED_BATCH: usize = 32;
const IDLE_WAIT: Duration = Duration::from_secs(5);
const NO_MODEL_WAIT: Duration = Duration::from_secs(2);
const PAUSED_WAIT: Duration = Duration::from_secs(1);
const FAILURE_BACKOFF: Duration = Duration::from_secs(10);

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

    pub fn wait(&self, timeout: Duration) {
        let Ok(guard) = self.generation.lock() else {
            std::thread::sleep(timeout);
            return;
        };
        let start = *guard;
        let _ = self
            .cv
            .wait_timeout_while(guard, timeout, |generation| *generation == start);
    }
}

/// State shared by the engine and its worker thread.
pub struct Shared {
    pub store: Mutex<SqliteStore>,
    /// Vectors of the model currently loaded (`None` until the first load).
    pub vectors: RwLock<Option<VectorIndex>>,
    pub status: Mutex<EmbedStatus>,
    pub signal: Signal,
    pub paused: AtomicBool,
    pub stop: AtomicBool,
    /// Chunks in the corpus (kept in step by imports and deletes) for the search mode.
    pub chunk_total: AtomicU64,
    pub embedder: EmbedderSource,
}

impl Shared {
    pub fn new(store: SqliteStore, embedder: EmbedderSource) -> Result<Self, String> {
        let chunks = store.counts(None)?.chunks;
        Ok(Self {
            store: Mutex::new(store),
            vectors: RwLock::new(None),
            status: Mutex::new(EmbedStatus::default()),
            signal: Signal::default(),
            paused: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            chunk_total: AtomicU64::new(chunks),
            embedder,
        })
    }

    pub fn set_state(&self, state: EmbedState, error: Option<String>) {
        if let Ok(mut status) = self.status.lock() {
            status.state = state;
            status.error = error;
        }
    }

    /// Make sure the in-memory matrix holds `model_id`'s vectors (one sequential DB scan).
    pub fn ensure_loaded(&self, model_id: &str, dim: usize) -> Result<(), String> {
        let loaded = self
            .vectors
            .read()
            .map(|guard| {
                guard
                    .as_ref()
                    .map(|index| index.model_id() == model_id)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if loaded {
            return Ok(());
        }
        let rows = {
            let store = self
                .store
                .lock()
                .map_err(|_| "The library is busy.".to_string())?;
            store.load_vectors(model_id)?
        };
        let dim = rows.first().map(|row| row.dim as usize).unwrap_or(dim);
        let mut index = VectorIndex::new(model_id, dim);
        for row in rows {
            if let Some(vector) =
                EncodedVector::from_bytes(row.dim as usize, &row.v256, row.s256, &row.vfull)
            {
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
        if let Ok(store) = self.store.lock() {
            if let Ok(counts) = store.counts(None) {
                self.chunk_total.store(counts.chunks, Ordering::Relaxed);
            }
        }
    }

    /// Embed one batch. Returns how many chunks were embedded (0 when nothing is pending).
    pub fn run_batch(&self, embedder: &dyn Embedder) -> Result<usize, String> {
        let model_id = embedder.model_id();
        self.ensure_loaded(&model_id, embedder.dim())?;
        let pending = {
            let store = self
                .store
                .lock()
                .map_err(|_| "The library is busy.".to_string())?;
            store.pending_embeddings(&model_id, EMBED_BATCH)?
        };
        if pending.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = pending.iter().map(|chunk| chunk.text.clone()).collect();
        let vectors = embedder.embed_documents(&texts)?;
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
        let rows: Vec<VectorRow> = encoded
            .iter()
            .map(|(chunk_id, vector)| VectorRow {
                chunk_id: *chunk_id,
                dim: vector.dim as u32,
                v256: vector.v256_bytes(),
                s256: vector.s256,
                vfull: vector.vfull_bytes(),
            })
            .collect();
        {
            let mut store = self
                .store
                .lock()
                .map_err(|_| "The library is busy.".to_string())?;
            store.store_embeddings(&model_id, &rows)?;
            if let Ok(mut guard) = self.vectors.write() {
                let fits = guard
                    .as_ref()
                    .map(|index| index.model_id() == model_id && index.dim() == encoded[0].1.dim)
                    .unwrap_or(false);
                if !fits {
                    *guard = Some(VectorIndex::new(model_id.clone(), encoded[0].1.dim));
                }
                if let Some(index) = guard.as_mut() {
                    for (chunk_id, vector) in &encoded {
                        index.upsert(*chunk_id, vector);
                    }
                }
            }
            store.set_meta("embed_model_id", &model_id)?;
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

/// Start the worker thread. It holds only a weak reference, so dropping the engine stops it.
pub fn spawn_worker(shared: &Arc<Shared>) -> Option<JoinHandle<()>> {
    let weak: Weak<Shared> = Arc::downgrade(shared);
    std::thread::Builder::new()
        .name("msd-embed".into())
        .spawn(move || worker_loop(weak))
        .ok()
}

fn worker_loop(weak: Weak<Shared>) {
    loop {
        let Some(shared) = weak.upgrade() else {
            return;
        };
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        if shared.paused.load(Ordering::Relaxed) {
            shared.set_state(EmbedState::Paused, None);
            wait(shared, PAUSED_WAIT);
            continue;
        }
        let Some(embedder) = (shared.embedder)() else {
            shared.set_state(EmbedState::WaitingForModel, None);
            wait(shared, NO_MODEL_WAIT);
            continue;
        };
        shared.set_state(EmbedState::Running, None);
        match shared.run_batch(embedder.as_ref()) {
            Ok(0) => {
                shared.cleanup_old_vectors(&embedder.model_id());
                shared.set_state(EmbedState::Idle, None);
                drop(embedder);
                wait(shared, IDLE_WAIT);
            }
            Ok(_) => continue,
            Err(err) => {
                shared.set_state(EmbedState::Failed, Some(err));
                drop(embedder);
                wait(shared, FAILURE_BACKOFF);
            }
        }
    }
}

/// Sleep until woken or `timeout`; the strong reference ends with the wait.
fn wait(shared: Arc<Shared>, timeout: Duration) {
    shared.signal.wait(timeout);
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
        let started = std::time::Instant::now();
        let handle = std::thread::spawn(move || other.wait(Duration::from_secs(10)));
        std::thread::sleep(Duration::from_millis(50));
        signal.wake();
        handle.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
