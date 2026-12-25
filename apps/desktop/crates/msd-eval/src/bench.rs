//! Latency benchmark (ULTRAPLAN 3.15): a synthetic corpus of N chunks in a file-backed library
//! (WAL, on the given drive), searched warm with keyword-only and hybrid settings. Query
//! embedding time is excluded (a deterministic stand-in embedder answers instantly), so the hybrid
//! figure covers BM25 + the int8/f16 vector scan + fusion + floor + dedup + snippets.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use msd_engine::{Engine, EngineOptions, FloorParams};
use msd_index::SqliteStore;
use msd_types::api::SearchQuery;
use msd_types::{CanonicalSegment, CanonicalTranscript, Embedder, TimeQuality};
use serde::Serialize;

/// Segments per synthetic transcript and words per segment (≈ 60 chunks per transcript).
const SEGMENTS: usize = 600;
const WORDS: usize = 16;

#[derive(Debug, Clone, Serialize)]
pub struct Latency {
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    pub queries: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    pub chunks: u64,
    pub transcripts: u64,
    pub build_s: f64,
    pub embed_s: f64,
    /// The engine's own cold-start warm-up (`Engine::warm_up`), run once before timing.
    pub warm_s: f64,
    pub warm_bytes: u64,
    pub keyword: Latency,
    pub hybrid: Latency,
    pub corpus_bytes: u64,
    /// Bytes per table and index (SQLite `dbstat`, pages × page size), largest first.
    #[serde(default)]
    pub table_bytes: Vec<(String, u64)>,
}

/// Where the bytes of a corpus file go: `dbstat` page sizes summed per table or index (FTS5
/// shadow tables such as `chunk_fts_data` are listed on their own), largest first.
pub fn table_bytes(path: &Path) -> Result<Vec<(String, u64)>, String> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT name, SUM(pgsize) FROM dbstat GROUP BY name ORDER BY 2 DESC")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?.max(0) as u64,
            ))
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// Zipf-like index in `0..n` (small indices are common words).
    fn zipf(&mut self, n: usize) -> usize {
        let u = (self.next() % 1_000_000) as f64 / 1_000_000.0;
        ((n as f64).powf(u) - 1.0).max(0.0) as usize % n
    }
}

fn vocabulary(size: usize) -> Vec<String> {
    const SYLLABLES: &[&str] = &[
        "ka", "lo", "mi", "ne", "ro", "ta", "vi", "so", "pe", "du", "ra", "zi", "fo", "ge", "hu",
        "li", "ma", "no", "pi", "qu", "se", "tu", "wa", "xe", "yo", "be", "ci", "da", "el", "fa",
    ];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut words = Vec::with_capacity(size);
    while words.len() < size {
        let parts = 2 + (rng.next() % 3) as usize;
        let word: String = (0..parts)
            .map(|_| SYLLABLES[(rng.next() % SYLLABLES.len() as u64) as usize])
            .collect();
        words.push(word);
    }
    words.sort();
    words.dedup();
    words
}

fn transcript(index: usize, vocab: &[String], rng: &mut Rng) -> CanonicalTranscript {
    let segments = (0..SEGMENTS)
        .map(|i| {
            let text = (0..WORDS)
                .map(|_| vocab[rng.zipf(vocab.len())].as_str())
                .collect::<Vec<_>>()
                .join(" ")
                + ".";
            CanonicalSegment {
                idx: i as u32,
                start_ms: Some(i as u64 * 6_000),
                end_ms: Some(i as u64 * 6_000 + 5_500),
                speaker: None,
                text,
                time_quality: TimeQuality::Exact,
                uncertain: Vec::new(),
            }
        })
        .collect();
    CanonicalTranscript {
        schema_v: 1,
        title: format!("Synthetic talk {index}"),
        creator: None,
        language: Some("en".into()),
        method: Some("asr".into()),
        source_url: None,
        job_id: Some(format!("job_{index:08x}-0000-4000-8000-000000000000")),
        platform: None,
        content_type: None,
        duration_s: Some(SEGMENTS as f64 * 6.0),
        source_format: "export_json".into(),
        format_rank: 2,
        segments,
        uncertain_spans: Vec::new(),
    }
}

/// Instant stand-in embedder (768-d, hashed words) so the benchmark measures search, not a model.
struct HashEmbedder;

fn hash_vector(text: &str) -> Vec<f32> {
    let mut v = vec![0.0f32; 768];
    for word in text.split_whitespace() {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in word.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        v[(h % 768) as usize] += 1.0;
        v[((h >> 20) % 768) as usize] -= 0.5;
    }
    v
}

impl Embedder for HashEmbedder {
    fn model_id(&self) -> String {
        "bench-hash-768".into()
    }
    fn dim(&self) -> usize {
        768
    }
    fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        Ok(texts.iter().map(|t| hash_vector(t)).collect())
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(hash_vector(text))
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((sorted.len() as f64) * p).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

fn time_queries(engine: &Engine, queries: &[String]) -> Latency {
    // Warm-up.
    for query in queries.iter().take(10) {
        let _ = engine.search(query);
    }
    let mut times: Vec<f64> = queries
        .iter()
        .map(|query| {
            let request = SearchQuery {
                query: query.clone(),
                limit: Some(10),
                ..Default::default()
            };
            let started = Instant::now();
            let _ = engine.search_with(&request);
            started.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(|a, b| a.total_cmp(b));
    Latency {
        p50_ms: percentile(&times, 0.50),
        p95_ms: percentile(&times, 0.95),
        max_ms: times.last().copied().unwrap_or(0.0),
        queries: times.len(),
    }
}

/// Build (or reuse) a corpus of at least `chunks` chunks under `dir`, then time `queries` searches.
pub fn run(dir: &Path, chunks: u64, queries: usize) -> Result<BenchReport, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let vocab = vocabulary(6_000);
    let started = Instant::now();
    {
        let mut store = SqliteStore::open(msd_types::paths::corpus_db(dir))?;
        let mut have = store.counts(None)?.chunks;
        let mut rng = Rng(0x1234_5678_9ABC_DEF1 ^ have);
        let mut index = store.counts(None)?.transcripts as usize;
        while have < chunks {
            let batch: Vec<CanonicalTranscript> = (0..20)
                .map(|i| transcript(index + i, &vocab, &mut rng))
                .collect();
            index += batch.len();
            store.bulk_upsert(batch)?;
            have = store.counts(None)?.chunks;
        }
        store.wal_checkpoint(true)?;
    }
    let build_s = started.elapsed().as_secs_f64();
    let options = EngineOptions {
        embedder: Arc::new(|| Some(Arc::new(HashEmbedder) as Arc<dyn Embedder>)),
        reranker: Arc::new(|| None),
        embed_worker: false,
        floor: FloorParams::default(),
    };
    let embed_started = Instant::now();
    let hybrid = Engine::open_with(dir, options)?;
    hybrid.embed_pending()?;
    let embed_s = embed_started.elapsed().as_secs_f64();
    // "Warm" as ULTRAPLAN 3.15 defines it: the startup warm-up the app runs in the background.
    let warm_started = Instant::now();
    let warm_bytes = hybrid.warm_up()?;
    let warm_s = warm_started.elapsed().as_secs_f64();
    let stats = hybrid.stats();
    let mut rng = Rng(0xDEAD_BEEF_F00D_1234);
    let query_set: Vec<String> = (0..queries)
        .map(|_| {
            let n = 2 + (rng.next() % 3) as usize;
            (0..n)
                .map(|_| vocab[200 + rng.zipf(vocab.len() - 200)].clone())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let hybrid_latency = time_queries(&hybrid, &query_set);
    drop(hybrid);
    let keyword = Engine::open_with(
        dir,
        EngineOptions {
            embedder: Arc::new(|| None),
            reranker: Arc::new(|| None),
            embed_worker: false,
            floor: FloorParams::default(),
        },
    )?;
    let keyword_latency = time_queries(&keyword, &query_set);
    drop(keyword);
    let corpus_bytes = std::fs::metadata(msd_types::paths::corpus_db(dir))
        .map(|m| m.len())
        .unwrap_or(0);
    let table_bytes = table_bytes(&msd_types::paths::corpus_db(dir)).unwrap_or_default();
    Ok(BenchReport {
        table_bytes,
        chunks: stats.chunks,
        transcripts: stats.transcripts,
        build_s,
        embed_s,
        warm_s,
        warm_bytes,
        keyword: keyword_latency,
        hybrid: hybrid_latency,
        corpus_bytes,
    })
}

/// First queries of a fresh process on an existing bench library (run after evicting the OS
/// file cache; see `docs/desktop/eval-results-2026-12-24.md` for how). Times, in order:
/// opening the library, (with `warm_first` the app's warm-up here), the first keyword-only
/// search (no vectors loaded yet, as in the app while the background load runs), loading the
/// vectors, the first hybrid search, (else the warm-up here), and the median of 20 searches.
#[derive(Debug, Clone, Serialize)]
pub struct ColdReport {
    pub open_ms: f64,
    pub first_keyword_ms: f64,
    pub first_keyword_partial: bool,
    pub load_vectors_ms: f64,
    pub first_hybrid_ms: f64,
    pub warm_up_ms: f64,
    pub warm_median_ms: f64,
    pub corpus_bytes: u64,
}

pub fn cold(dir: &Path, warm_first: bool) -> Result<ColdReport, String> {
    let vocab = vocabulary(6_000);
    let mut rng = Rng(0xC01D_C0FF_EE00_0001);
    let mut query = || {
        (0..3)
            .map(|_| vocab[200 + rng.zipf(vocab.len() - 200)].clone())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let started = Instant::now();
    let engine = Engine::open_with(
        dir,
        EngineOptions {
            embedder: Arc::new(|| Some(Arc::new(HashEmbedder) as Arc<dyn Embedder>)),
            reranker: Arc::new(|| None),
            embed_worker: false,
            floor: FloorParams::default(),
        },
    )?;
    let open_ms = started.elapsed().as_secs_f64() * 1000.0;
    let request = |q: String| SearchQuery {
        query: q,
        limit: Some(10),
        ..Default::default()
    };
    // `warm_first`: the app's start order (warm-up on its thread, then the user's first query).
    let mut warm_up_ms = 0.0;
    if warm_first {
        let t = Instant::now();
        let _ = engine.warm_up()?;
        warm_up_ms = t.elapsed().as_secs_f64() * 1000.0;
    }
    let t = Instant::now();
    let first = engine.search_with(&request(query()))?;
    let first_keyword_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    engine.embed_pending()?; // nothing pending: loads the vector matrix
    let load_vectors_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let _ = engine.search_with(&request(query()))?;
    let first_hybrid_ms = t.elapsed().as_secs_f64() * 1000.0;
    if !warm_first {
        let t = Instant::now();
        let _ = engine.warm_up()?;
        warm_up_ms = t.elapsed().as_secs_f64() * 1000.0;
    }
    let mut times: Vec<f64> = (0..20)
        .map(|_| {
            let q = request(query());
            let t = Instant::now();
            let _ = engine.search_with(&q);
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(|a, b| a.total_cmp(b));
    Ok(ColdReport {
        open_ms,
        first_keyword_ms,
        first_keyword_partial: first.keyword_partial,
        load_vectors_ms,
        first_hybrid_ms,
        warm_up_ms,
        warm_median_ms: percentile(&times, 0.5),
        corpus_bytes: std::fs::metadata(msd_types::paths::corpus_db(dir))
            .map(|m| m.len())
            .unwrap_or(0),
    })
}

pub fn default_dir() -> PathBuf {
    std::env::var_os("MSD_BENCH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-tmp\engine\bench-100k"))
}
