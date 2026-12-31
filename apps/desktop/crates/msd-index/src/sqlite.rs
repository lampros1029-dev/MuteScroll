//! Persistent corpus.sqlite store: transcripts, segments, chunks, word FTS5 with a stem column,
//! libraries and vectors. Display text stays verbatim; only index columns are normalized.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use msd_normalize::{language_of_stored, V1Normalizer};
use msd_types::{CanonicalSegment, CanonicalTranscript, IndexedChunk, Normalizer, TimeQuality};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::chunk::{chunk_transcript, long_segment_pieces};
use crate::fts::{fts_document, match_terms, query_terms, QueryTerms, BM25_WEIGHTS};
use crate::identity::{content_sha, identity_key, is_transcript_id, transcript_id};
use crate::migrate::migrate;
use crate::schema::{DEFAULT_LIBRARY_ID, DEFAULT_LIBRARY_NAME};
use crate::store::StoredTranscript;

#[derive(Debug)]
pub struct SqliteStore {
    conn: Connection,
    path: PathBuf,
    deadline: Deadline,
}

/// The cold-start warm-up reads at most this much (larger libraries warm their first 2 GiB;
/// SQLite's own cache and mmap do the rest).
pub const WARM_CAP_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Default FTS deadline for a warm query (ULTRAPLAN 3.6).
pub const FTS_DEADLINE: Duration = Duration::from_millis(250);
/// How many of the library's languages a question is read in when its words do not say which.
const UNSURE_LANGUAGES: usize = 4;
/// Deadline for the first query after start (cold file cache).
pub const FTS_FIRST_DEADLINE: Duration = Duration::from_millis(1_500);
/// Virtual-machine steps between two progress-handler checks.
const PROGRESS_STEPS: i32 = 1_000;

fn clock_us() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// A deadline the connection's progress handler checks (0 = none). Only FTS sets it.
#[derive(Debug, Clone, Default)]
struct Deadline(Arc<AtomicU64>);

struct DeadlineGuard<'a>(&'a Deadline);

impl Drop for DeadlineGuard<'_> {
    fn drop(&mut self) {
        (self.0).0.store(0, Ordering::SeqCst);
    }
}

impl Deadline {
    fn arm(&self, after: Duration) -> DeadlineGuard<'_> {
        self.0
            .store(clock_us() + after.as_micros() as u64, Ordering::SeqCst);
        DeadlineGuard(self)
    }

    fn passed(&self) -> bool {
        let at = self.0.load(Ordering::Relaxed);
        at != 0 && clock_us() > at
    }
}

fn is_interrupt(err: &rusqlite::Error) -> bool {
    matches!(err, rusqlite::Error::SqliteFailure(e, _) if e.code == rusqlite::ErrorCode::OperationInterrupted)
}

/// Keep the best `limit` (score, id) pairs, best first (ties: lower id first).
fn keep_best(items: &mut Vec<(f64, i64)>, limit: usize) {
    items.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    items.truncate(limit);
}

/// One FTS5 hit. `score` is the inverted bm25 (higher is better).
#[derive(Debug, Clone)]
pub struct FtsHit {
    pub chunk_id: i64,
    pub public_id: String,
    pub transcript_id: String,
    pub title: String,
    pub duration_s: f64,
    pub language: Option<String>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub seg_from: u32,
    pub seg_to: u32,
    pub speakers: Vec<String>,
    pub text: String,
    pub score: f64,
    pub simhash: u64,
}

/// What an import did to the corpus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpsertVerdict {
    /// A new transcript.
    Imported,
    /// Same identity, different content: re-indexed in place, memberships kept.
    Updated,
    /// Same content in a richer format: metadata upgraded, no re-index.
    Upgraded,
    /// Already in the library; nothing changed.
    Duplicate,
}

#[derive(Debug, Clone)]
pub struct UpsertOutcome {
    pub stored: StoredTranscript,
    pub verdict: UpsertVerdict,
    /// Chunk row ids that no longer exist (their vectors are gone too).
    pub removed_chunk_ids: Vec<i64>,
    /// An existing transcript that looks like the same one (MinHash 0.85–0.95, or ≥ 0.95 that
    /// could not merge automatically): the UI asks "Looks like the same transcript".
    pub near_duplicate: Option<NearDuplicateRow>,
    /// True when the MinHash check merged this file into an existing transcript.
    pub near_merged: bool,
}

/// A near-duplicate candidate found by MinHash.
#[derive(Debug, Clone, PartialEq)]
pub struct NearDuplicateRow {
    pub transcript_id: String,
    pub title: String,
    /// Jaccard estimate (0–1).
    pub similarity: f64,
    pub duration_s: Option<f64>,
    pub job_id: Option<String>,
    pub source_url: Option<String>,
}

/// Row-level filter for FTS and vector candidates. Empty fields do not filter.
#[derive(Debug, Clone, Default)]
pub struct ChunkFilter {
    pub transcript_ids: Option<Vec<String>>,
    pub library_ids: Option<Vec<String>>,
    /// Only transcripts an assistant may read (see [`SqliteStore::shared_transcript_ids`]).
    pub shared_only: bool,
    pub language: Option<String>,
    /// Normalized creator name; matches equality or prefix.
    pub creator_norm: Option<String>,
}

impl ChunkFilter {
    pub fn is_empty(&self) -> bool {
        self.transcript_ids.is_none()
            && self.library_ids.is_none()
            && !self.shared_only
            && self.language.is_none()
            && self.creator_norm.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryRow {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub shared: bool,
    pub is_default: bool,
    pub transcript_count: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Light transcript listing (no segments).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptRow {
    pub id: String,
    pub title: String,
    pub original_title: String,
    pub creator: Option<String>,
    pub language: Option<String>,
    pub method: Option<String>,
    pub source_url: Option<String>,
    pub job_id: Option<String>,
    pub platform: Option<String>,
    pub content_type: Option<String>,
    pub duration_s: Option<f64>,
    pub source_format: String,
    pub format_rank: u8,
    pub status: String,
    pub segment_count: u64,
    pub chunk_count: u64,
    pub added_at: i64,
    pub updated_at: i64,
    pub injection_flag: bool,
}

/// Chunk row with its transcript context, by row id.
#[derive(Debug, Clone)]
pub struct ChunkRow {
    pub chunk_id: i64,
    pub chunk: IndexedChunk,
    pub title: String,
    pub language: Option<String>,
    pub duration_s: Option<f64>,
    pub source_url: Option<String>,
    /// The transcript's creator (search uses it for explicit mentions without a second query).
    pub creator: Option<String>,
}

/// Chunk text in SQL (schema v3): the stored text, or, when it is stored as '', its segments
/// joined by one space (the chunker builds it that way, so nothing is stored twice). Alias `c`.
pub const CHUNK_TEXT_SQL: &str = "COALESCE(NULLIF(c.text, ''), (SELECT group_concat(s.text, ' ' ORDER BY s.idx)
       FROM segment s WHERE s.transcript_id = c.transcript_id AND s.idx BETWEEN c.seg_from AND c.seg_to), '')";

const CHUNK_ROW_SELECT: &str =
    "SELECT c.public_id, c.ord, c.seg_from, c.seg_to, c.start_ms, c.end_ms, c.speakers,
            COALESCE(NULLIF(c.text, ''), (SELECT group_concat(s.text, ' ' ORDER BY s.idx)
              FROM segment s WHERE s.transcript_id = c.transcript_id AND s.idx BETWEEN c.seg_from AND c.seg_to), ''),
            c.est_tokens, c.simhash, c.has_uncertain, c.injection_flag, c.transcript_id,
            c.id, COALESCE(t.title_override, t.title), t.language, t.duration_s, t.source_url,
            t.creator
     FROM chunk c JOIN transcript t ON t.id = c.transcript_id";

fn chunk_row_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChunkRow> {
    Ok(ChunkRow {
        chunk: chunk_from_row(row)?,
        chunk_id: row.get(13)?,
        title: row.get::<_, Option<String>>(14)?.unwrap_or_default(),
        language: row.get(15)?,
        duration_s: row.get(16)?,
        source_url: row.get(17)?,
        creator: row.get(18)?,
    })
}

/// A chunk waiting for an embedding.
#[derive(Debug, Clone)]
pub struct PendingChunk {
    pub chunk_id: i64,
    /// Says which passage this is, whatever its row id ([`crate::identity::public_id`]).
    pub public_id: String,
    pub title: String,
    pub text: String,
}

/// Query-cache key (plan 3.7): sha256 of model key, prompt version and the normalized query,
/// in hex. The table stores this key and the vector, never the query text.
pub fn query_cache_key(model_key: &str, prompt_v: u32, normalized_query: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(model_key.as_bytes());
    hasher.update([0u8]);
    hasher.update(prompt_v.to_le_bytes());
    hasher.update([0u8]);
    hasher.update(normalized_query.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// [`query_cache_key`] keyed with a per-install secret (HMAC-SHA256, R1-W3-10): someone who can
/// read `corpus.sqlite` but not the secret cannot confirm a guessed search by hashing it.
pub fn query_cache_key_with(
    secret: &[u8],
    model_key: &str,
    prompt_v: u32,
    normalized_query: &str,
) -> String {
    use sha2::{Digest, Sha256};
    const BLOCK: usize = 64;
    let mut key = [0u8; BLOCK];
    if secret.len() > BLOCK {
        key[..32].copy_from_slice(&Sha256::digest(secret));
    } else {
        key[..secret.len()].copy_from_slice(secret);
    }
    let mut inner = Sha256::new();
    inner.update(key.map(|b| b ^ 0x36));
    inner.update(model_key.as_bytes());
    inner.update([0u8]);
    inner.update(prompt_v.to_le_bytes());
    inner.update([0u8]);
    inner.update(normalized_query.as_bytes());
    let mut outer = Sha256::new();
    outer.update(key.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One stored vector row (schema v3): the full L2-normalized vector as int8 bytes with one
/// scale (`value ≈ v[i] as i8 × scale`). The codec lives in `msd-retrieve::dense`.
#[derive(Debug, Clone)]
pub struct VectorRow {
    pub chunk_id: i64,
    pub dim: u32,
    pub scale: f32,
    pub v: Vec<u8>,
}

const VEC_LIVE: &str = "chunk_vec";
const VEC_SHADOW: &str = "chunk_vec_shadow";

/// Which table new vectors of a model go to (see [`SqliteStore::vector_plan`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VectorPlan {
    Live,
    /// A model change: the live table still holds `live`'s vectors.
    Shadow {
        live: String,
    },
}

impl VectorPlan {
    fn table(&self) -> &'static str {
        match self {
            Self::Live => VEC_LIVE,
            Self::Shadow { .. } => VEC_SHADOW,
        }
    }
}

/// Transcripts whose chunks all have a vector of `model_id` in `table` are `ready`.
fn update_statuses(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    model_id: &str,
) -> Result<(), String> {
    tx.execute(
        &format!(
            "UPDATE transcript SET status = CASE
                WHEN NOT EXISTS (SELECT 1 FROM chunk c LEFT JOIN {table} v ON v.chunk_id = c.id
                                 WHERE c.transcript_id = transcript.id AND (v.chunk_id IS NULL OR v.model_id != ?1))
                THEN 'ready' ELSE 'embedding' END
             WHERE status IN ('indexed', 'embedding', 'ready')"
        ),
        params![model_id],
    )
    .map(|_| ())
    .map_err(|err| err.to_string())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CorpusCounts {
    pub transcripts: u64,
    pub segments: u64,
    pub chunks: u64,
    pub libraries: u64,
    pub vectors_current_model: u64,
}

/// Transcript ids an assistant may read (see [`SqliteStore::shared_transcript_ids`]).
const SHARED_TRANSCRIPTS_SQL: &str = "SELECT t.id FROM transcript t
     WHERE (SELECT shared FROM library WHERE id = 'lib_all') = 1
       AND (NOT EXISTS (SELECT 1 FROM library_transcript lt
                        WHERE lt.transcript_id = t.id AND lt.library_id != 'lib_all')
            OR EXISTS (SELECT 1 FROM library_transcript lt JOIN library l ON l.id = lt.library_id
                       WHERE lt.transcript_id = t.id AND l.id != 'lib_all' AND l.shared = 1))";

const TRANSCRIPT_COLUMNS: &str =
    "t.id, t.identity_key, t.content_sha, COALESCE(t.title_override, t.title), t.creator,
    t.language, t.method, t.source_url, t.job_id, t.platform, t.content_type, t.duration_s,
    t.source_format, t.format_rank";

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let conn = Connection::open(&path).map_err(|err| err.to_string())?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|err| err.to_string())?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|err| err.to_string())?;
        conn.pragma_update(None, "mmap_size", 268_435_456i64)
            .map_err(|err| err.to_string())?;
        Self::init(conn, path)
    }

    /// A second connection to a library that [`Self::open`] opened, for reading only. In WAL
    /// mode it reads while the other one writes, and sees every finished write.
    pub fn open_reader(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        let mut conn = Connection::open(&path).map_err(|err| err.to_string())?;
        conn.pragma_update(None, "mmap_size", 268_435_456i64)
            .map_err(|err| err.to_string())?;
        let deadline = Self::prepare(&mut conn)?;
        conn.pragma_update(None, "query_only", "ON")
            .map_err(|err| err.to_string())?;
        Ok(Self {
            conn,
            path,
            deadline,
        })
    }

    /// A private in-memory corpus (tests, the CLI, and `Engine::new`).
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|err| err.to_string())?;
        Self::init(conn, PathBuf::from(":memory:"))
    }

    /// Settings both connections use.
    fn prepare(conn: &mut Connection) -> Result<Deadline, String> {
        let deadline = Deadline::default();
        let check = deadline.clone();
        conn.progress_handler(PROGRESS_STEPS, Some(move || check.passed()))
            .map_err(|err| err.to_string())?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|err| err.to_string())?;
        conn.pragma_update(None, "cache_size", -65_536i64)
            .map_err(|err| err.to_string())?;
        conn.pragma_update(None, "temp_store", "MEMORY")
            .map_err(|err| err.to_string())?;
        conn.busy_timeout(std::time::Duration::from_millis(5_000))
            .map_err(|err| err.to_string())?;
        Ok(deadline)
    }

    fn init(mut conn: Connection, path: PathBuf) -> Result<Self, String> {
        let deadline = Self::prepare(&mut conn)?;
        assert_sqlite(&conn)?;
        migrate(&conn)?;
        ensure_default_library(&conn)?;
        // Not worth failing the start for: the words themselves are still found, and the next
        // start tries again.
        let _ = refresh_stems(&mut conn);
        Ok(Self {
            conn,
            path,
            deadline,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_in_memory(&self) -> bool {
        self.path == Path::new(":memory:")
    }

    /// Cold-start warm-up (ULTRAPLAN 3.15): read `corpus.sqlite` once so the operating system's
    /// file cache holds it before the first query (see [`Self::warm_file_capped`]). It never
    /// touches the store's own connection, so search and import keep working while it runs.
    /// Returns the number of bytes read; a missing file reads nothing.
    pub fn warm_file(path: &Path) -> Result<u64, String> {
        Self::warm_file_capped(path, WARM_CAP_BYTES)
    }

    /// [`Self::warm_file`] reading at most `cap` bytes. The file (and its WAL) is read front to
    /// back in 1 MiB blocks, in file-offset order: one sequential pass at full disk speed. A
    /// b-tree walk of the same tables visits pages in key order, which on a disk-backed library
    /// is scattered across the file (thousands of seeks on an HDD: 24 Dec measurement).
    pub fn warm_file_capped(path: &Path, cap: u64) -> Result<u64, String> {
        use std::io::Read;
        if path == Path::new(":memory:") || !path.is_file() {
            return Ok(0);
        }
        let mut total = 0u64;
        let wal = PathBuf::from(format!("{}-wal", path.display()));
        let mut buf = vec![0u8; 1 << 20];
        for file in [path.to_path_buf(), wal] {
            let Ok(mut handle) = std::fs::File::open(&file) else {
                continue;
            };
            while total < cap {
                let n = handle.read(&mut buf).map_err(|err| err.to_string())?;
                if n == 0 {
                    break;
                }
                total += n as u64;
            }
        }
        Ok(total)
    }

    // ---------------------------------------------------------------- meta

    pub fn meta(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO meta(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    /// Bytes on free pages (an upgraded v2 library keeps its old vector pages as free space
    /// until [`Self::compact`] or new imports reuse them).
    pub fn free_bytes(&self) -> Result<u64, String> {
        let free: i64 = self
            .conn
            .query_row("PRAGMA freelist_count", [], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        let page: i64 = self
            .conn
            .query_row("PRAGMA page_size", [], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        Ok((free.max(0) * page.max(0)) as u64)
    }

    /// Rewrite the file without free pages (`VACUUM`). Needs about the file's size in free
    /// disk space and blocks the store while it runs; call it when idle.
    pub fn compact(&self) -> Result<(), String> {
        if self.is_in_memory() {
            return Ok(());
        }
        self.conn
            .execute_batch("VACUUM;")
            .map_err(|err| err.to_string())?;
        self.wal_checkpoint(true)
    }

    /// `PASSIVE` after an ingest batch, `TRUNCATE` before a backup or after idle.
    pub fn wal_checkpoint(&self, truncate: bool) -> Result<(), String> {
        if self.is_in_memory() {
            return Ok(());
        }
        let mode = if truncate { "TRUNCATE" } else { "PASSIVE" };
        self.conn
            .query_row(&format!("PRAGMA wal_checkpoint({mode})"), [], |_| Ok(()))
            .map_err(|err| err.to_string())
    }

    // ---------------------------------------------------------------- upsert

    /// Compatibility wrapper: insert or update, default library only.
    pub fn upsert(&mut self, transcript: CanonicalTranscript) -> Result<StoredTranscript, String> {
        self.upsert_detailed(transcript, None)
            .map(|outcome| outcome.stored)
    }

    /// Insert, update, upgrade or recognise a duplicate (ULTRAPLAN 3.11 ingest identity).
    /// Identity is `job:` → `url:` → `hash:`; a different identity with the same content hash is
    /// the same transcript (for example a renamed TXT and the JSON of the same job).
    pub fn upsert_detailed(
        &mut self,
        transcript: CanonicalTranscript,
        library_id: Option<&str>,
    ) -> Result<UpsertOutcome, String> {
        self.upsert_checked(transcript, library_id, true)
    }

    /// [`Self::upsert_detailed`] with the MinHash near-duplicate check on or off (a rebuild from
    /// `sources\` turns it off: those transcripts were already kept apart on purpose).
    /// A near-duplicate with Jaccard ≥ 0.95 and durations within 2 s is merged like the same
    /// content (unless the two carry different job ids or links); 0.85–0.95 imports the file and
    /// reports [`UpsertOutcome::near_duplicate`] so the UI can ask.
    pub fn upsert_checked(
        &mut self,
        transcript: CanonicalTranscript,
        library_id: Option<&str>,
        near_check: bool,
    ) -> Result<UpsertOutcome, String> {
        self.upsert_as(transcript, library_id, near_check, None)
    }

    /// [`Self::upsert_checked`] that gives a talk which is new here `own_id`, the id it had where
    /// a backup was made: the chats in that backup point to it.
    pub fn upsert_as(
        &mut self,
        transcript: CanonicalTranscript,
        library_id: Option<&str>,
        near_check: bool,
        own_id: Option<&str>,
    ) -> Result<UpsertOutcome, String> {
        let language = transcript.language.clone();
        let normalized =
            V1Normalizer.normalize_for_lang(&transcript.joined_text(), language.as_deref());
        let sha = content_sha(&normalized);
        let key = identity_key(
            transcript.job_id.as_deref(),
            transcript.source_url.as_deref(),
            &sha,
        );
        if let Some(lib) = library_id {
            if !self.library_exists(lib)? {
                return Err(format!("Unknown library \"{lib}\"."));
            }
        }
        let mut existing = match self.id_by_identity(&key)? {
            Some(id) => Some(id),
            None => self.id_by_content_sha(&sha)?,
        };
        let mut near_duplicate = None;
        let mut near_merge = false;
        if existing.is_none() && near_check {
            let sig = crate::dedup::minhash(&normalized);
            if let Some(near) = self.best_near_duplicate(&sig)? {
                let verdict = crate::dedup::near_verdict(
                    near.similarity,
                    (transcript.duration_s, near.duration_s),
                );
                let conflicting = (transcript.job_id.is_some()
                    && near.job_id.is_some()
                    && transcript.job_id != near.job_id)
                    || (transcript.source_url.is_some()
                        && near.source_url.is_some()
                        && transcript.source_url != near.source_url);
                match verdict {
                    crate::dedup::NearVerdict::Merge if !conflicting => {
                        existing = Some(near.transcript_id.clone());
                        near_merge = true;
                    }
                    crate::dedup::NearVerdict::Distinct => {}
                    _ => near_duplicate = Some(near),
                }
            }
        }
        let own_id = match own_id {
            Some(id) if is_transcript_id(id) && !self.transcript_row_exists(id)? => Some(id),
            _ => None,
        };
        let now = now_ms();
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        let (id, verdict, removed) = match existing {
            Some(id) => {
                let (old_sha, old_rank, old_key): (String, i64, String) = tx
                    .query_row(
                        "SELECT content_sha, format_rank, identity_key FROM transcript WHERE id = ?1",
                        params![id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .map_err(|err| err.to_string())?;
                if near_merge {
                    // Near-identical text of the same recording (MinHash): the richer format
                    // wins, like the same content in another format.
                    if i64::from(transcript.format_rank) < old_rank {
                        let removed = clear_transcript_rows(&tx, &id)?;
                        update_metadata(&tx, &id, &transcript, &stronger_key(&old_key, &key), now)?;
                        tx.execute(
                            "UPDATE transcript SET content_sha = ?2, version = version + 1, status = 'indexed' WHERE id = ?1",
                            params![id, sha],
                        )
                        .map_err(|err| err.to_string())?;
                        insert_rows(&tx, &id, &transcript)?;
                        (id, UpsertVerdict::Upgraded, removed)
                    } else {
                        fill_missing_metadata(&tx, &id, &transcript, &key, &old_key, now)?;
                        (id, UpsertVerdict::Duplicate, Vec::new())
                    }
                } else if old_sha == sha {
                    if i64::from(transcript.format_rank) < old_rank {
                        let new_key = stronger_key(&old_key, &key);
                        // JSON carries exact milliseconds, speakers and uncertain spans: when it
                        // replaces a text format, its segments replace the old ones too.
                        let reindex = transcript.format_rank <= 2 && old_rank > 2;
                        let removed = if reindex {
                            clear_transcript_rows(&tx, &id)?
                        } else {
                            Vec::new()
                        };
                        update_metadata(&tx, &id, &transcript, &new_key, now)?;
                        if reindex {
                            insert_rows(&tx, &id, &transcript)?;
                        }
                        (id, UpsertVerdict::Upgraded, removed)
                    } else {
                        // Fill metadata the older import lacked (job id, link), never overwrite.
                        fill_missing_metadata(&tx, &id, &transcript, &key, &old_key, now)?;
                        (id, UpsertVerdict::Duplicate, Vec::new())
                    }
                } else {
                    let removed = clear_transcript_rows(&tx, &id)?;
                    update_metadata(&tx, &id, &transcript, &stronger_key(&old_key, &key), now)?;
                    tx.execute(
                        "UPDATE transcript SET content_sha = ?2, version = version + 1, status = 'indexed' WHERE id = ?1",
                        params![id, sha],
                    )
                    .map_err(|err| err.to_string())?;
                    insert_rows(&tx, &id, &transcript)?;
                    (id, UpsertVerdict::Updated, removed)
                }
            }
            None => {
                let id = own_id.map_or_else(|| transcript_id(&key), str::to_string);
                insert_transcript_row(&tx, &id, &key, &sha, &transcript, now)?;
                insert_rows(&tx, &id, &transcript)?;
                (id, UpsertVerdict::Imported, Vec::new())
            }
        };
        tx.execute(
            "INSERT OR IGNORE INTO library_transcript(library_id, transcript_id) VALUES (?1, ?2)",
            params![DEFAULT_LIBRARY_ID, id],
        )
        .map_err(|err| err.to_string())?;
        if let Some(lib) = library_id {
            tx.execute(
                "INSERT OR IGNORE INTO library_transcript(library_id, transcript_id) VALUES (?1, ?2)",
                params![lib, id],
            )
            .map_err(|err| err.to_string())?;
        }
        tx.commit().map_err(|err| err.to_string())?;
        let stored = self
            .get(&id)?
            .ok_or_else(|| "The transcript was not saved.".to_string())?;
        Ok(UpsertOutcome {
            stored,
            verdict,
            removed_chunk_ids: removed,
            near_duplicate,
            near_merged: near_merge,
        })
    }

    /// Put a saved source back under its own id (a rebuild from `sources\`). Libraries, titles and
    /// chats point to that id, so it is never derived again: the words of an older version can
    /// have another hash today. A talk that is still here keeps its passages and their vectors;
    /// its language and its word index are written again. When its words differ from the copy, the
    /// library is ahead of a copy that could not be saved, so the library's words stay.
    /// Returns the id the talk has now (another one when the same talk is here under that id) and
    /// the rows of passages that went.
    pub fn restore_source(
        &mut self,
        id: &str,
        mut transcript: CanonicalTranscript,
    ) -> Result<(String, Vec<i64>), String> {
        let words = transcript.joined_text();
        let language = language_of_stored(transcript.language.as_deref(), &words);
        transcript.language = Some(language.clone());
        let sha = content_sha(&V1Normalizer.normalize_for_lang(&words, Some(&language)));
        let key = identity_key(
            transcript.job_id.as_deref(),
            transcript.source_url.as_deref(),
            &sha,
        );
        let known = match self.id_by_identity(&key)? {
            Some(other) => Some(other),
            None => self.id_by_content_sha(&sha)?,
        };
        let here = joined_segments(&self.conn, id).map_err(|err| err.to_string())?;
        let known_elsewhere = known.is_some_and(|other| other != id);
        if self.transcript_row_exists(id)? && (here == words || !known_elsewhere) {
            let language = language_of_stored(Some(&language), &here);
            let tx = self.conn.transaction().map_err(|err| err.to_string())?;
            relabel(&tx, id, &here, &language)?;
            let removed = recut_long_paragraphs(&tx, id, &language)?;
            if removed.is_empty() {
                reindex_fts(&tx, id)?;
            }
            tx.commit().map_err(|err| err.to_string())?;
            return Ok((id.to_string(), removed));
        }
        if known_elsewhere || !is_transcript_id(id) {
            let outcome = self.upsert_checked(transcript, None, false)?;
            return Ok((outcome.stored.id, outcome.removed_chunk_ids));
        }
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        insert_transcript_row(&tx, id, &key, &sha, &transcript, now_ms())?;
        insert_rows(&tx, id, &transcript)?;
        tx.execute(
            "INSERT OR IGNORE INTO library_transcript(library_id, transcript_id) VALUES (?1, ?2)",
            params![DEFAULT_LIBRARY_ID, id],
        )
        .map_err(|err| err.to_string())?;
        tx.commit().map_err(|err| err.to_string())?;
        Ok((id.to_string(), Vec::new()))
    }

    // ---------------------------------------------------------------- query cache

    /// Cached query vector (plan 3.7). `key` comes from [`query_cache_key`].
    /// Reading changes nothing; [`Self::query_cache_put`] marks a vector as used.
    pub fn query_cache_get(&self, key: &str) -> Result<Option<Vec<f32>>, String> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT v FROM query_cache WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())?;
        Ok(blob.map(|blob| {
            blob.chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect()
        }))
    }

    /// Store a query vector; the least recently used rows beyond `capacity` go.
    pub fn query_cache_put(
        &self,
        key: &str,
        model_key: &str,
        vector: &[f32],
        capacity: usize,
    ) -> Result<(), String> {
        let blob: Vec<u8> = vector.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.conn
            .execute(
                "INSERT INTO query_cache(key, model_key, v, used_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(key) DO UPDATE SET v = excluded.v, used_at = excluded.used_at",
                params![key, model_key, blob, now_ms()],
            )
            .map_err(|err| err.to_string())?;
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM query_cache", [], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        if count as usize > capacity {
            self.securely(|conn| {
                conn.execute(
                    "DELETE FROM query_cache WHERE key IN
                       (SELECT key FROM query_cache ORDER BY used_at, key LIMIT ?1)",
                    params![count - capacity as i64],
                )
            })
            .map_err(|err| err.to_string())?;
        }
        Ok(())
    }

    /// Drop cached query vectors: all of them, or only those of other models. The freed pages
    /// are zeroed (`secure_delete`), so a dropped vector does not stay readable in the file.
    pub fn query_cache_clear(&self, keep_model: Option<&str>) -> Result<usize, String> {
        self.securely(|conn| match keep_model {
            Some(model) => conn.execute(
                "DELETE FROM query_cache WHERE model_key != ?1",
                params![model],
            ),
            None => conn.execute("DELETE FROM query_cache", []),
        })
        .map_err(|err| err.to_string())
    }

    /// Run `f` with `PRAGMA secure_delete=ON`, then put the earlier setting back (query-cache
    /// deletes only; the rest of the corpus keeps the faster default).
    fn securely<T>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        let before: i64 = self
            .conn
            .query_row("PRAGMA secure_delete", [], |row| row.get(0))
            .unwrap_or(0);
        self.conn.pragma_update(None, "secure_delete", 1)?;
        let result = f(&self.conn);
        let _ = self.conn.pragma_update(None, "secure_delete", before);
        result
    }

    pub fn query_cache_len(&self) -> Result<usize, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM query_cache", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|n| n.max(0) as usize)
            .map_err(|err| err.to_string())
    }

    /// The most similar other transcript by MinHash (LSH candidates only), if any.
    pub fn best_near_duplicate(&self, sig: &[u32]) -> Result<Option<NearDuplicateRow>, String> {
        let keys = crate::dedup::band_keys(sig);
        if keys.is_empty() {
            return Ok(None);
        }
        let mut candidates: HashSet<String> = HashSet::new();
        {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT transcript_id FROM minhash_band WHERE band = ?1 AND key = ?2",
                )
                .map_err(|err| err.to_string())?;
            for (band, key) in keys.iter().enumerate() {
                let rows = stmt
                    .query_map(params![band as i64, key], |row| row.get::<_, String>(0))
                    .map_err(|err| err.to_string())?;
                for row in rows {
                    candidates.insert(row.map_err(|err| err.to_string())?);
                }
            }
        }
        let mut best: Option<NearDuplicateRow> = None;
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT minhash, COALESCE(title_override, title), duration_s, job_id, source_url
                 FROM transcript WHERE id = ?1",
            )
            .map_err(|err| err.to_string())?;
        let mut sorted: Vec<String> = candidates.into_iter().collect();
        sorted.sort();
        for id in sorted {
            let row: Option<(Vec<u8>, NearDuplicateRow)> = stmt
                .query_row(params![id], |row| {
                    Ok((
                        row.get(0)?,
                        NearDuplicateRow {
                            transcript_id: id.clone(),
                            title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                            similarity: 0.0,
                            duration_s: row.get(2)?,
                            job_id: row.get(3)?,
                            source_url: row.get(4)?,
                        },
                    ))
                })
                .optional()
                .map_err(|err| err.to_string())?;
            let Some((blob, mut candidate)) = row else {
                continue;
            };
            candidate.similarity = crate::dedup::jaccard(sig, &crate::dedup::from_bytes(&blob));
            if candidate.similarity < crate::dedup::PROMPT_JACCARD {
                continue;
            }
            if best
                .as_ref()
                .map(|b| candidate.similarity > b.similarity)
                .unwrap_or(true)
            {
                best = Some(candidate);
            }
        }
        Ok(best)
    }

    /// Record the user's answer to a "Looks like the same transcript" prompt.
    pub fn record_near_decision(&self, a: &str, b: &str, decision: &str) -> Result<(), String> {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.conn
            .execute(
                "INSERT INTO near_dup_pair(a, b, decision, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(a, b) DO UPDATE SET decision = excluded.decision, at = excluded.at",
                params![a, b, decision, now_ms()],
            )
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    pub fn near_decision(&self, a: &str, b: &str) -> Result<Option<String>, String> {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.conn
            .query_row(
                "SELECT decision FROM near_dup_pair WHERE a = ?1 AND b = ?2",
                params![a, b],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())
    }

    /// Fold `drop` into `keep`: memberships move over, metadata `keep` lacks (job id, link,
    /// creator) is filled in, then `drop` is deleted everywhere. Returns the removed chunk ids.
    pub fn merge_transcripts(&mut self, keep: &str, drop: &str) -> Result<Vec<i64>, String> {
        if keep == drop {
            return Err("Choose two different transcripts to merge.".to_string());
        }
        if !self.transcript_row_exists(keep)? || !self.transcript_row_exists(drop)? {
            return Err("This transcript is no longer in your library.".to_string());
        }
        {
            let tx = self.conn.transaction().map_err(|err| err.to_string())?;
            tx.execute(
                "INSERT OR IGNORE INTO library_transcript(library_id, transcript_id)
                 SELECT library_id, ?1 FROM library_transcript WHERE transcript_id = ?2",
                params![keep, drop],
            )
            .map_err(|err| err.to_string())?;
            tx.execute(
                "UPDATE transcript SET
                    job_id = COALESCE(job_id, (SELECT job_id FROM transcript WHERE id = ?2)),
                    source_url = COALESCE(source_url, (SELECT source_url FROM transcript WHERE id = ?2)),
                    creator = COALESCE(creator, (SELECT creator FROM transcript WHERE id = ?2)),
                    creator_norm = COALESCE(creator_norm, (SELECT creator_norm FROM transcript WHERE id = ?2)),
                    updated_at = ?3
                 WHERE id = ?1",
                params![keep, drop, now_ms()],
            )
            .map_err(|err| err.to_string())?;
            tx.commit().map_err(|err| err.to_string())?;
        }
        let removed = self.delete_transcript(drop)?.unwrap_or_default();
        self.record_near_decision(keep, drop, "merged")?;
        Ok(removed)
    }

    fn id_by_identity(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT id FROM transcript WHERE identity_key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())
    }

    fn id_by_content_sha(&self, sha: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT id FROM transcript WHERE content_sha = ?1 ORDER BY added_at LIMIT 1",
                params![sha],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())
    }

    // ---------------------------------------------------------------- reads

    pub fn get(&self, id: &str) -> Result<Option<StoredTranscript>, String> {
        let row = self
            .conn
            .query_row(
                &format!("SELECT {TRANSCRIPT_COLUMNS} FROM transcript t WHERE t.id = ?1"),
                params![id],
                transcript_from_row,
            )
            .optional()
            .map_err(|err| err.to_string())?;
        let Some(mut stored) = row else {
            return Ok(None);
        };
        stored.transcript.segments = self.segments_of(id)?;
        stored.chunks = self.chunks_of(id)?;
        Ok(Some(stored))
    }

    /// Every transcript with segments and chunks (heavy; backups and tests).
    pub fn list(&self) -> Result<Vec<StoredTranscript>, String> {
        let ids: Vec<String> = self
            .list_rows(None)?
            .into_iter()
            .map(|row| row.id)
            .collect();
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(stored) = self.get(&id)? {
                items.push(stored);
            }
        }
        Ok(items)
    }

    /// Light listing, optionally for one library, ordered by title.
    pub fn list_rows(&self, library_id: Option<&str>) -> Result<Vec<TranscriptRow>, String> {
        match library_id {
            Some(lib) => self.rows_where(
                "WHERE t.id IN (SELECT transcript_id FROM library_transcript WHERE library_id = ?1)",
                Some(lib),
            ),
            None => self.rows_where("", None),
        }
    }

    pub fn transcript_row(&self, id: &str) -> Result<Option<TranscriptRow>, String> {
        Ok(self
            .rows_where("WHERE t.id = ?1", Some(id))?
            .into_iter()
            .next())
    }

    fn rows_where(&self, where_sql: &str, arg: Option<&str>) -> Result<Vec<TranscriptRow>, String> {
        let sql = format!(
            "SELECT t.id, COALESCE(t.title_override, t.title), t.title, t.creator, t.language, t.method,
                    t.source_url, t.job_id, t.platform, t.content_type, t.duration_s, t.source_format,
                    t.format_rank, t.status, t.added_at, t.updated_at, t.injection_flag,
                    (SELECT COUNT(*) FROM segment s WHERE s.transcript_id = t.id),
                    (SELECT COUNT(*) FROM chunk c WHERE c.transcript_id = t.id)
             FROM transcript t {where_sql}
             ORDER BY COALESCE(t.title_override, t.title) COLLATE NOCASE, t.id"
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|err| err.to_string())?;
        let map = |row: &rusqlite::Row<'_>| -> rusqlite::Result<TranscriptRow> {
            Ok(TranscriptRow {
                id: row.get(0)?,
                title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                original_title: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                creator: row.get(3)?,
                language: row.get(4)?,
                method: row.get(5)?,
                source_url: row.get(6)?,
                job_id: row.get(7)?,
                platform: row.get(8)?,
                content_type: row.get(9)?,
                duration_s: row.get(10)?,
                source_format: row.get(11)?,
                format_rank: row.get::<_, i64>(12)? as u8,
                status: row.get(13)?,
                added_at: row.get(14)?,
                updated_at: row.get(15)?,
                injection_flag: row.get::<_, i64>(16)? != 0,
                segment_count: row.get::<_, i64>(17)? as u64,
                chunk_count: row.get::<_, i64>(18)? as u64,
            })
        };
        let rows = match arg {
            Some(value) => stmt.query_map(params![value], map),
            None => stmt.query_map([], map),
        }
        .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn title_of(&self, transcript_id: &str) -> String {
        self.conn
            .query_row(
                "SELECT COALESCE(title_override, title) FROM transcript WHERE id = ?1",
                params![transcript_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
            .unwrap_or_else(|| transcript_id.to_string())
    }

    pub fn duration_of(&self, transcript_id: &str) -> f64 {
        self.conn
            .query_row(
                "SELECT duration_s FROM transcript WHERE id = ?1",
                params![transcript_id],
                |row| row.get::<_, Option<f64>>(0),
            )
            .ok()
            .flatten()
            .unwrap_or(0.0)
    }

    pub fn transcript_count(&self) -> Result<usize, String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM transcript", [], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        Ok(count as usize)
    }

    /// Chunks in the corpus (one COUNT over the smallest chunk index).
    pub fn chunk_count(&self) -> Result<u64, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM chunk", [], |row| row.get::<_, i64>(0))
            .map(|v| v.max(0) as u64)
            .map_err(|err| err.to_string())
    }

    pub fn counts(&self, model_id: Option<&str>) -> Result<CorpusCounts, String> {
        let one = |sql: &str| -> Result<u64, String> {
            self.conn
                .query_row(sql, [], |row| row.get::<_, i64>(0))
                .map(|v| v as u64)
                .map_err(|err| err.to_string())
        };
        let vectors = match model_id {
            Some(model) => self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM chunk_vec WHERE model_id = ?1",
                    params![model],
                    |row| row.get::<_, i64>(0),
                )
                .map(|v| v as u64)
                .map_err(|err| err.to_string())?,
            None => 0,
        };
        Ok(CorpusCounts {
            transcripts: one("SELECT COUNT(*) FROM transcript")?,
            segments: one("SELECT COUNT(*) FROM segment")?,
            chunks: one("SELECT COUNT(*) FROM chunk")?,
            libraries: one("SELECT COUNT(*) FROM library")?,
            vectors_current_model: vectors,
        })
    }

    /// Segments of one transcript, optionally `[from_idx, to_idx]` inclusive.
    pub fn segments_range(
        &self,
        transcript_id: &str,
        range: Option<(u32, u32)>,
    ) -> Result<Vec<CanonicalSegment>, String> {
        let (from, to) = range.unwrap_or((0, u32::MAX));
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT idx, start_ms, end_ms, speaker, text, uncertain_json, time_quality
                 FROM segment WHERE transcript_id = ?1 AND idx >= ?2 AND idx <= ?3 ORDER BY idx",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(
                params![transcript_id, from, i64::from(to)],
                segment_from_row,
            )
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn segments_of(&self, transcript_id: &str) -> Result<Vec<CanonicalSegment>, String> {
        self.segments_range(transcript_id, None)
    }

    /// Segments whose start falls in `[from_ms, to_ms]` (untimed segments are never returned).
    pub fn segments_in_time(
        &self,
        transcript_id: &str,
        from_ms: u64,
        to_ms: u64,
    ) -> Result<Vec<CanonicalSegment>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT idx, start_ms, end_ms, speaker, text, uncertain_json, time_quality
                 FROM segment WHERE transcript_id = ?1 AND start_ms IS NOT NULL
                   AND start_ms >= ?2 AND start_ms <= ?3 ORDER BY idx",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(
                params![transcript_id, from_ms as i64, to_ms as i64],
                segment_from_row,
            )
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn chunks_of(&self, transcript_id: &str) -> Result<Vec<IndexedChunk>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!(
                "SELECT c.public_id, c.ord, c.seg_from, c.seg_to, c.start_ms, c.end_ms, c.speakers,
                        {CHUNK_TEXT_SQL}, c.est_tokens, c.simhash, c.has_uncertain,
                        c.injection_flag, c.transcript_id
                 FROM chunk c WHERE c.transcript_id = ?1 ORDER BY c.ord"
            ))
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![transcript_id], chunk_from_row)
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn chunk_ids_of(&self, transcript_id: &str) -> Result<Vec<i64>, String> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id FROM chunk WHERE transcript_id = ?1 ORDER BY ord")
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![transcript_id], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn fetch_chunk(&self, public_id: &str) -> Result<Option<IndexedChunk>, String> {
        Ok(self.chunk_by_public_id(public_id)?.map(|row| row.chunk))
    }

    pub fn chunk_by_public_id(&self, public_id: &str) -> Result<Option<ChunkRow>, String> {
        self.chunk_row_where("c.public_id = ?1", params![public_id])
    }

    pub fn chunk_by_rowid(&self, chunk_id: i64) -> Result<Option<ChunkRow>, String> {
        self.chunk_row_where("c.id = ?1", params![chunk_id])
    }

    /// Many chunks in one statement (search materializes up to 100 candidates per query).
    /// Ids that no longer exist are absent from the map; order is the caller's.
    pub fn chunks_by_rowids(&self, chunk_ids: &[i64]) -> Result<HashMap<i64, ChunkRow>, String> {
        if chunk_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let ids = serde_json::to_string(chunk_ids).map_err(|err| err.to_string())?;
        let sql = format!("{CHUNK_ROW_SELECT} WHERE c.id IN (SELECT value FROM json_each(?1))");
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![ids], chunk_row_from)
            .map_err(|err| err.to_string())?;
        let mut found = HashMap::with_capacity(chunk_ids.len());
        for row in rows {
            let row = row.map_err(|err| err.to_string())?;
            found.insert(row.chunk_id, row);
        }
        Ok(found)
    }

    fn chunk_row_where(
        &self,
        condition: &str,
        args: impl rusqlite::Params,
    ) -> Result<Option<ChunkRow>, String> {
        let sql = format!("{CHUNK_ROW_SELECT} WHERE {condition}");
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|err| err.to_string())?;
        stmt.query_row(args, chunk_row_from)
            .optional()
            .map_err(|err| err.to_string())
    }

    // ---------------------------------------------------------------- search

    /// Compatibility wrapper: unfiltered keyword search.
    pub fn search_fts(&self, query: &str, limit: usize) -> Result<Vec<FtsHit>, String> {
        let language = self.query_language(query)?;
        self.search_fts_filtered(query, language.as_deref(), &ChunkFilter::default(), limit)
    }

    /// Word-level BM25 over normalized body + title and the stem column, filtered. Runs under
    /// the default deadline ([`FTS_DEADLINE`]); a cut-short search returns what it had.
    pub fn search_fts_filtered(
        &self,
        query: &str,
        language: Option<&str>,
        filter: &ChunkFilter,
        limit: usize,
    ) -> Result<Vec<FtsHit>, String> {
        self.search_fts_deadline(query, language, filter, limit, FTS_DEADLINE)
            .map(|(hits, _)| hits)
    }

    /// BM25 under a deadline (ULTRAPLAN 3.6: 250 ms warm, 1.5 s for the first query after start).
    /// Matches are stepped without an SQL sort and the best `limit` kept in Rust, so when the
    /// progress handler stops a slow query the rows already scored are still used. The bool is
    /// true when the deadline cut the scan short.
    pub fn search_fts_deadline(
        &self,
        query: &str,
        language: Option<&str>,
        filter: &ChunkFilter,
        limit: usize,
        deadline: Duration,
    ) -> Result<(Vec<FtsHit>, bool), String> {
        self.search_fts_terms(&query_terms(query, language), filter, limit, deadline)
    }

    /// [`Self::search_fts_deadline`] for terms that are already worked out.
    pub fn search_fts_terms(
        &self,
        terms: &QueryTerms,
        filter: &ChunkFilter,
        limit: usize,
        deadline: Duration,
    ) -> Result<(Vec<FtsHit>, bool), String> {
        let Some(match_expr) = match_terms(terms) else {
            return Ok((Vec::new(), false));
        };
        let limit = limit.max(1);
        let (filter_sql, mut args) = self.filter_sql(filter, 2)?;
        let join = if filter_sql.contains("transcript.") {
            "JOIN chunk ON chunk.id = chunk_fts.rowid JOIN transcript ON transcript.id = chunk.transcript_id"
        } else if filter_sql.is_empty() {
            ""
        } else {
            "JOIN chunk ON chunk.id = chunk_fts.rowid"
        };
        let sql = format!(
            "SELECT chunk_fts.rowid, bm25(chunk_fts, {w0}, {w1}, {w2}, {w3}, {w4})
             FROM chunk_fts {join}
             WHERE chunk_fts MATCH ?1 {filter_sql}",
            w0 = BM25_WEIGHTS[0],
            w1 = BM25_WEIGHTS[1],
            w2 = BM25_WEIGHTS[2],
            w3 = BM25_WEIGHTS[3],
            w4 = BM25_WEIGHTS[4],
        );
        args.insert(0, match_expr);
        // (score, rowid): FTS5 bm25() is more negative when better; invert so higher is better.
        let mut best: Vec<(f64, i64)> = Vec::with_capacity(limit * 2);
        let mut cut = false;
        {
            let _deadline = self.deadline.arm(deadline);
            let mut stmt = self
                .conn
                .prepare_cached(&sql)
                .map_err(|err| err.to_string())?;
            let mut rows = stmt
                .query(params_from_iter(args.iter()))
                .map_err(|err| err.to_string())?;
            loop {
                match rows.next() {
                    Ok(Some(row)) => {
                        let id: i64 = row.get(0).map_err(|err| err.to_string())?;
                        let score: f64 = row.get(1).map_err(|err| err.to_string())?;
                        best.push((-score, id));
                        if best.len() >= limit * 4 {
                            keep_best(&mut best, limit);
                        }
                    }
                    Ok(None) => break,
                    Err(err) if is_interrupt(&err) => {
                        cut = true;
                        break;
                    }
                    Err(err) => return Err(err.to_string()),
                }
            }
        }
        keep_best(&mut best, limit);
        let ids: Vec<i64> = best.iter().map(|(_, id)| *id).collect();
        let mut rows = self.fts_hit_rows(&ids)?;
        let hits = best
            .into_iter()
            .filter_map(|(score, id)| {
                rows.remove(&id).map(|mut hit| {
                    hit.score = score;
                    hit
                })
            })
            .collect();
        Ok((hits, cut))
    }

    /// The display columns of FTS hits, by chunk row id (one statement).
    fn fts_hit_rows(&self, ids: &[i64]) -> Result<HashMap<i64, FtsHit>, String> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let json = serde_json::to_string(ids).map_err(|err| err.to_string())?;
        let sql = format!(
            "SELECT c.id, c.public_id, c.transcript_id, COALESCE(t.title_override, t.title),
                    t.duration_s, t.language, c.start_ms, c.end_ms, c.seg_from, c.seg_to,
                    c.speakers, {CHUNK_TEXT_SQL}, c.simhash
             FROM chunk c JOIN transcript t ON t.id = c.transcript_id
             WHERE c.id IN (SELECT value FROM json_each(?1))"
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![json], |row| {
                let speakers: String = row.get::<_, Option<String>>(10)?.unwrap_or_default();
                Ok(FtsHit {
                    chunk_id: row.get(0)?,
                    public_id: row.get(1)?,
                    transcript_id: row.get(2)?,
                    title: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    duration_s: row.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                    language: row.get(5)?,
                    start_ms: row.get::<_, Option<i64>>(6)?.map(|value| value as u64),
                    end_ms: row.get::<_, Option<i64>>(7)?.map(|value| value as u64),
                    seg_from: row.get::<_, i64>(8)? as u32,
                    seg_to: row.get::<_, i64>(9)? as u32,
                    speakers: split_speakers(&speakers),
                    text: row.get(11)?,
                    simhash: row.get::<_, i64>(12)? as u64,
                    score: 0.0,
                })
            })
            .map_err(|err| err.to_string())?;
        let mut out = HashMap::with_capacity(ids.len());
        for row in rows {
            let hit = row.map_err(|err| err.to_string())?;
            out.insert(hit.chunk_id, hit);
        }
        Ok(out)
    }

    /// Chunk row ids allowed by `filter`, or `None` when the filter allows everything.
    pub fn allowed_chunk_ids(&self, filter: &ChunkFilter) -> Result<Option<HashSet<i64>>, String> {
        if filter.is_empty() {
            return Ok(None);
        }
        let (filter_sql, args) = self.filter_sql(filter, 1)?;
        let sql = format!(
            "SELECT chunk.id FROM chunk JOIN transcript ON transcript.id = chunk.transcript_id
             WHERE 1 = 1 {filter_sql}"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), |row| row.get::<_, i64>(0))
            .map_err(|err| err.to_string())?;
        let mut set = HashSet::new();
        for row in rows {
            set.insert(row.map_err(|err| err.to_string())?);
        }
        Ok(Some(set))
    }

    /// SQL fragment (starting with ` AND`) plus parameters; placeholders start at `first`.
    fn filter_sql(
        &self,
        filter: &ChunkFilter,
        first: usize,
    ) -> Result<(String, Vec<String>), String> {
        let mut sql = String::new();
        let mut args: Vec<String> = Vec::new();
        let mut next = first;
        let mut placeholders = |values: &[String], args: &mut Vec<String>| -> String {
            let mut out = Vec::new();
            for value in values {
                out.push(format!("?{next}"));
                next += 1;
                args.push(value.clone());
            }
            out.join(", ")
        };
        if let Some(ids) = &filter.transcript_ids {
            if ids.is_empty() {
                sql.push_str(" AND 0");
            } else {
                let list = placeholders(ids, &mut args);
                sql.push_str(&format!(" AND chunk.transcript_id IN ({list})"));
            }
        }
        if let Some(libs) = &filter.library_ids {
            if libs.is_empty() {
                sql.push_str(" AND 0");
            } else {
                let list = placeholders(libs, &mut args);
                sql.push_str(&format!(
                    " AND chunk.transcript_id IN (SELECT transcript_id FROM library_transcript WHERE library_id IN ({list}))"
                ));
            }
        }
        if filter.shared_only {
            sql.push_str(&format!(
                " AND chunk.transcript_id IN ({SHARED_TRANSCRIPTS_SQL})"
            ));
        }
        if let Some(language) = &filter.language {
            let list = placeholders(std::slice::from_ref(language), &mut args);
            sql.push_str(&format!(" AND lower(transcript.language) = lower({list})"));
        }
        if let Some(creator) = &filter.creator_norm {
            let eq = placeholders(std::slice::from_ref(creator), &mut args);
            let prefix = placeholders(&[format!("{creator}%")], &mut args);
            sql.push_str(&format!(
                " AND (transcript.creator_norm = {eq} OR transcript.creator_norm LIKE {prefix} ESCAPE '\\')"
            ));
        }
        Ok((sql, args))
    }

    /// Transcripts an assistant may read: the default library's `shared` flag is the master
    /// switch; then a transcript is shared unless every user library it belongs to is private.
    pub fn shared_transcript_ids(&self) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare(SHARED_TRANSCRIPTS_SQL)
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    /// Language used to normalize a query: Greek letters → `el`, else what its words say, else
    /// the language most of the library's Latin-script transcripts are in ("Abo-Preis 2026" over
    /// German talks is German), else English. A query without a letter takes the library's own.
    pub fn query_language(&self, query: &str) -> Result<Option<String>, String> {
        Ok(self.query_languages(query)?.into_iter().next())
    }

    /// The languages a query is read in, the likeliest first: one when its words or letters tell,
    /// else the library's Latin-script languages, at most [`UNSURE_LANGUAGES`].
    pub fn query_languages(&self, query: &str) -> Result<Vec<String>, String> {
        if let Some(language) = msd_normalize::lang::detect_question(query) {
            return Ok(vec![language.to_string()]);
        }
        if !query.chars().any(char::is_alphabetic) {
            return self.top_languages("", 1);
        }
        let mut latin = self.top_languages("AND language <> 'el'", UNSURE_LANGUAGES)?;
        if latin.is_empty() {
            latin.push("en".to_string());
        }
        Ok(latin)
    }

    pub fn majority_language(&self) -> Result<Option<String>, String> {
        Ok(self.top_languages("", 1)?.into_iter().next())
    }

    /// The languages of the library's transcripts, the most frequent first.
    fn top_languages(&self, only: &'static str, limit: usize) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!(
                "SELECT language FROM transcript WHERE language IS NOT NULL {only}
                 GROUP BY language ORDER BY COUNT(*) DESC, language LIMIT {limit}"
            ))
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<String>, _>>()
            .map_err(|err| err.to_string())
    }

    // ---------------------------------------------------------------- edits and deletes

    /// Delete one transcript from every index (FTS rows, chunks, vectors, segments, memberships).
    /// Returns the removed chunk row ids, or `None` when the id is unknown.
    pub fn delete_transcript(&mut self, id: &str) -> Result<Option<Vec<i64>>, String> {
        let exists: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM transcript WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())?;
        if exists.is_none() {
            return Ok(None);
        }
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        let removed = clear_transcript_rows(&tx, id)?;
        tx.execute(
            "DELETE FROM library_transcript WHERE transcript_id = ?1",
            params![id],
        )
        .map_err(|err| err.to_string())?;
        tx.execute("DELETE FROM transcript WHERE id = ?1", params![id])
            .map_err(|err| err.to_string())?;
        tx.commit().map_err(|err| err.to_string())?;
        Ok(Some(removed))
    }

    /// Set or clear the user's title. The FTS title column is rewritten for this transcript.
    pub fn set_title_override(&mut self, id: &str, title: Option<&str>) -> Result<bool, String> {
        let title = title.map(str::trim).filter(|value| !value.is_empty());
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        let changed = tx
            .execute(
                "UPDATE transcript SET title_override = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, title, now_ms()],
            )
            .map_err(|err| err.to_string())?;
        if changed == 0 {
            return Ok(false);
        }
        reindex_fts(&tx, id)?;
        tx.commit().map_err(|err| err.to_string())?;
        Ok(true)
    }

    pub fn set_status(&self, id: &str, status: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE transcript SET status = ?2 WHERE id = ?1",
                params![id, status],
            )
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    pub fn log_ingest(
        &self,
        file: &str,
        transcript_id: Option<&str>,
        report_json: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO ingest_log(at, file, transcript_id, report_json) VALUES (?1, ?2, ?3, ?4)",
                params![now_ms(), file, transcript_id, report_json],
            )
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    // ---------------------------------------------------------------- libraries

    pub fn list_libraries(&self) -> Result<Vec<LibraryRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT l.id, l.name, l.description, l.shared, l.created_at, l.updated_at,
                        CASE WHEN l.id = ?1 THEN (SELECT COUNT(*) FROM transcript)
                             ELSE (SELECT COUNT(*) FROM library_transcript lt WHERE lt.library_id = l.id) END
                 FROM library l
                 ORDER BY CASE WHEN l.id = ?1 THEN 0 ELSE 1 END, l.name COLLATE NOCASE",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![DEFAULT_LIBRARY_ID], library_from_row)
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn library(&self, id: &str) -> Result<Option<LibraryRow>, String> {
        Ok(self.list_libraries()?.into_iter().find(|lib| lib.id == id))
    }

    pub fn library_exists(&self, id: &str) -> Result<bool, String> {
        self.conn
            .query_row("SELECT 1 FROM library WHERE id = ?1", params![id], |_| {
                Ok(())
            })
            .optional()
            .map(|row| row.is_some())
            .map_err(|err| err.to_string())
    }

    /// Resolve a library by id or by name (case- and accent-insensitive).
    pub fn resolve_library(&self, id_or_name: &str) -> Result<Option<LibraryRow>, String> {
        let wanted = id_or_name.trim();
        let norm = library_name_norm(wanted);
        Ok(self
            .list_libraries()?
            .into_iter()
            .find(|lib| lib.id == wanted || library_name_norm(&lib.name) == norm))
    }

    pub fn create_library(
        &self,
        name: &str,
        description: Option<&str>,
        shared: bool,
    ) -> Result<LibraryRow, String> {
        let name = clean_library_name(name)?;
        let norm = library_name_norm(&name);
        if self.resolve_library(&name)?.is_some() {
            return Err(format!("A library named \"{name}\" already exists."));
        }
        let now = now_ms();
        let id = format!("lib_{}", short_hash(&format!("{norm}|{now}")));
        self.conn
            .execute(
                "INSERT INTO library(id, name, name_norm, description, shared, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                params![id, name, norm, description, shared as i64, now],
            )
            .map_err(|err| err.to_string())?;
        self.library(&id)?
            .ok_or_else(|| "The library was not saved.".to_string())
    }

    pub fn rename_library(&self, id: &str, name: &str) -> Result<LibraryRow, String> {
        let name = clean_library_name(name)?;
        let norm = library_name_norm(&name);
        if let Some(other) = self.resolve_library(&name)? {
            if other.id != id {
                return Err(format!("A library named \"{name}\" already exists."));
            }
        }
        let changed = self
            .conn
            .execute(
                "UPDATE library SET name = ?2, name_norm = ?3, updated_at = ?4 WHERE id = ?1",
                params![id, name, norm, now_ms()],
            )
            .map_err(|err| err.to_string())?;
        if changed == 0 {
            return Err(format!("Unknown library \"{id}\"."));
        }
        self.library(id)?
            .ok_or_else(|| format!("Unknown library \"{id}\"."))
    }

    pub fn set_library_shared(&self, id: &str, shared: bool) -> Result<LibraryRow, String> {
        let changed = self
            .conn
            .execute(
                "UPDATE library SET shared = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, shared as i64, now_ms()],
            )
            .map_err(|err| err.to_string())?;
        if changed == 0 {
            return Err(format!("Unknown library \"{id}\"."));
        }
        self.library(id)?
            .ok_or_else(|| format!("Unknown library \"{id}\"."))
    }

    /// Delete a user library. Its transcripts stay in "All transcripts" unless
    /// `delete_transcripts` is set, which deletes the ones that belong to no other user library.
    /// Returns the ids of deleted transcripts.
    pub fn delete_library(
        &mut self,
        id: &str,
        delete_transcripts: bool,
    ) -> Result<Vec<String>, String> {
        if id == DEFAULT_LIBRARY_ID {
            return Err("\"All transcripts\" cannot be deleted.".to_string());
        }
        if !self.library_exists(id)? {
            return Err(format!("Unknown library \"{id}\"."));
        }
        let orphans: Vec<String> = if delete_transcripts {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT lt.transcript_id FROM library_transcript lt
                     WHERE lt.library_id = ?1 AND NOT EXISTS (
                        SELECT 1 FROM library_transcript o
                        WHERE o.transcript_id = lt.transcript_id AND o.library_id NOT IN (?1, ?2))",
                )
                .map_err(|err| err.to_string())?;
            let rows = stmt
                .query_map(params![id, DEFAULT_LIBRARY_ID], |row| row.get(0))
                .map_err(|err| err.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|err| err.to_string())?
        } else {
            Vec::new()
        };
        self.conn
            .execute("DELETE FROM library WHERE id = ?1", params![id])
            .map_err(|err| err.to_string())?;
        for transcript in &orphans {
            self.delete_transcript(transcript)?;
        }
        Ok(orphans)
    }

    pub fn add_to_library(&self, library_id: &str, transcript_id: &str) -> Result<bool, String> {
        if !self.library_exists(library_id)? {
            return Err(format!("Unknown library \"{library_id}\"."));
        }
        if self.transcript_row_exists(transcript_id)? {
            let added = self
                .conn
                .execute(
                    "INSERT OR IGNORE INTO library_transcript(library_id, transcript_id) VALUES (?1, ?2)",
                    params![library_id, transcript_id],
                )
                .map_err(|err| err.to_string())?;
            Ok(added > 0)
        } else {
            Err(format!("Unknown transcript \"{transcript_id}\"."))
        }
    }

    pub fn remove_from_library(
        &self,
        library_id: &str,
        transcript_id: &str,
    ) -> Result<bool, String> {
        if library_id == DEFAULT_LIBRARY_ID {
            return Err(
                "Every transcript stays in \"All transcripts\". Delete the transcript instead."
                    .to_string(),
            );
        }
        let removed = self
            .conn
            .execute(
                "DELETE FROM library_transcript WHERE library_id = ?1 AND transcript_id = ?2",
                params![library_id, transcript_id],
            )
            .map_err(|err| err.to_string())?;
        Ok(removed > 0)
    }

    /// User libraries (not the default) that hold this transcript.
    pub fn libraries_of(&self, transcript_id: &str) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT library_id FROM library_transcript WHERE transcript_id = ?1 AND library_id != ?2
                 ORDER BY library_id",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![transcript_id, DEFAULT_LIBRARY_ID], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    fn transcript_row_exists(&self, id: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT 1 FROM transcript WHERE id = ?1",
                params![id],
                |_| Ok(()),
            )
            .optional()
            .map(|row| row.is_some())
            .map_err(|err| err.to_string())
    }

    // ---------------------------------------------------------------- vectors

    /// Chunks without a vector from `model_id` (newest transcripts first).
    pub fn pending_embeddings(
        &self,
        model_id: &str,
        limit: usize,
    ) -> Result<Vec<PendingChunk>, String> {
        let table = self.vector_plan(model_id)?.table();
        self.pending_in(table, model_id, limit)
    }

    /// Like [`Self::pending_embeddings`], for the given vector table.
    fn pending_in(
        &self,
        table: &str,
        model_id: &str,
        limit: usize,
    ) -> Result<Vec<PendingChunk>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!(
                "SELECT c.id, COALESCE(t.title_override, t.title), {CHUNK_TEXT_SQL}, c.public_id
                 FROM chunk c JOIN transcript t ON t.id = c.transcript_id
                 LEFT JOIN {table} v ON v.chunk_id = c.id
                 WHERE v.chunk_id IS NULL OR v.model_id != ?1
                 ORDER BY t.added_at DESC, c.transcript_id, c.ord
                 LIMIT ?2"
            ))
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![model_id, limit as i64], |row| {
                Ok(PendingChunk {
                    chunk_id: row.get(0)?,
                    title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    text: row.get(2)?,
                    public_id: row.get(3)?,
                })
            })
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn pending_embedding_count(&self, model_id: &str) -> Result<u64, String> {
        let table = self.vector_plan(model_id)?.table();
        self.conn
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM chunk c LEFT JOIN {table} v ON v.chunk_id = c.id
                     WHERE v.chunk_id IS NULL OR v.model_id != ?1"
                ),
                params![model_id],
                |row| row.get::<_, i64>(0),
            )
            .map(|v| v as u64)
            .map_err(|err| err.to_string())
    }

    /// The model whose vectors are in the live table (`None` when it is empty).
    pub fn live_model_id(&self) -> Result<Option<String>, String> {
        let recorded: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'embed_model_id'
                   AND EXISTS (SELECT 1 FROM chunk_vec WHERE model_id = meta.value)",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())?;
        if recorded.is_some() {
            return Ok(recorded);
        }
        self.conn
            .query_row("SELECT model_id FROM chunk_vec LIMIT 1", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|err| err.to_string())
    }

    /// Where vectors of `model_id` go: the live table when it is empty or already holds this
    /// model, else the shadow table (a model change: the old vectors keep serving until the
    /// shadow is complete and [`Self::swap_shadow`] moves it in, ULTRAPLAN 3.7).
    pub fn vector_plan(&self, model_id: &str) -> Result<VectorPlan, String> {
        Ok(match self.live_model_id()? {
            Some(live) if live != model_id => VectorPlan::Shadow { live },
            _ => VectorPlan::Live,
        })
    }

    /// Dimension of the live vectors of `model_id`, if any.
    pub fn load_vectors_dim(&self, model_id: &str) -> Result<Option<u32>, String> {
        self.conn
            .query_row(
                "SELECT dim FROM chunk_vec WHERE model_id = ?1 LIMIT 1",
                params![model_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map(|dim| dim.map(|d| d.max(0) as u32))
            .map_err(|err| err.to_string())
    }

    /// Shadow progress for `model_id`: `(chunks with a shadow vector, chunks)`.
    pub fn shadow_progress(&self, model_id: &str) -> Result<(u64, u64), String> {
        let done: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM chunk_vec_shadow WHERE model_id = ?1",
                params![model_id],
                |row| row.get(0),
            )
            .map_err(|err| err.to_string())?;
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM chunk", [], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        Ok((done.max(0) as u64, total.max(0) as u64))
    }

    /// Move a complete shadow into the live table in one transaction (the old model's vectors
    /// go). Returns the number of vectors now live, or 0 when the shadow is not complete.
    pub fn swap_shadow(&mut self, model_id: &str) -> Result<usize, String> {
        let (done, total) = self.shadow_progress(model_id)?;
        if done < total || done == 0 {
            return Ok(0);
        }
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        tx.execute_batch("DELETE FROM chunk_vec;")
            .map_err(|err| err.to_string())?;
        let moved = tx
            .execute(
                "INSERT INTO chunk_vec(chunk_id, model_id, dim, scale, v)
                 SELECT chunk_id, model_id, dim, scale, v FROM chunk_vec_shadow WHERE model_id = ?1",
                params![model_id],
            )
            .map_err(|err| err.to_string())?;
        tx.execute_batch("DELETE FROM chunk_vec_shadow;")
            .map_err(|err| err.to_string())?;
        tx.execute(
            "INSERT INTO meta(key, value) VALUES ('embed_model_id', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![model_id],
        )
        .map_err(|err| err.to_string())?;
        update_statuses(&tx, VEC_LIVE, model_id)?;
        tx.commit().map_err(|err| err.to_string())?;
        Ok(moved)
    }

    /// Write vectors in one transaction, to the table [`Self::vector_plan`] picks. Each vector
    /// comes with the `public_id` of the passage it was made from: SQLite gives the row id of a
    /// deleted passage to a new one, so a passage that vanished or was replaced meanwhile is
    /// skipped. Transcripts whose chunks are all embedded with this model move to `ready`.
    /// Returns the row ids that were written.
    pub fn store_embeddings(
        &mut self,
        model_id: &str,
        rows: &[(String, VectorRow)],
    ) -> Result<HashSet<i64>, String> {
        let table = self.vector_plan(model_id)?.table();
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        let mut written = HashSet::new();
        {
            let mut insert = tx
                .prepare_cached(&format!(
                    "INSERT INTO {table}(chunk_id, model_id, dim, scale, v)
                     SELECT ?1, ?2, ?3, ?4, ?5
                     WHERE EXISTS (SELECT 1 FROM chunk WHERE id = ?1 AND public_id = ?6)
                     ON CONFLICT(chunk_id) DO UPDATE SET model_id = excluded.model_id,
                        dim = excluded.dim, scale = excluded.scale, v = excluded.v"
                ))
                .map_err(|err| err.to_string())?;
            for (public_id, row) in rows {
                let changed = insert
                    .execute(params![
                        row.chunk_id,
                        model_id,
                        row.dim,
                        f64::from(row.scale),
                        row.v,
                        public_id
                    ])
                    .map_err(|err| err.to_string())?;
                if changed > 0 {
                    written.insert(row.chunk_id);
                }
            }
        }
        update_statuses(&tx, table, model_id)?;
        tx.commit().map_err(|err| err.to_string())?;
        Ok(written)
    }

    /// All live vectors of one model, ordered by chunk id (one sequential scan at startup).
    pub fn load_vectors(&self, model_id: &str) -> Result<Vec<VectorRow>, String> {
        self.load_vectors_from(VEC_LIVE, model_id)
    }

    /// Shadow vectors of one model (a model change whose vectors share no space with the old).
    pub fn load_shadow_vectors(&self, model_id: &str) -> Result<Vec<VectorRow>, String> {
        self.load_vectors_from(VEC_SHADOW, model_id)
    }

    fn load_vectors_from(&self, table: &str, model_id: &str) -> Result<Vec<VectorRow>, String> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT chunk_id, dim, scale, v FROM {table} WHERE model_id = ?1 ORDER BY chunk_id"
            ))
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![model_id], |row| {
                Ok(VectorRow {
                    chunk_id: row.get(0)?,
                    dim: row.get::<_, i64>(1)? as u32,
                    scale: row.get::<_, f64>(2)? as f32,
                    v: row.get(3)?,
                })
            })
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    /// Drop stale vectors: live rows of another model when `model_id` is live (left over from
    /// the first schema), and shadow rows of any other model (an abandoned model change).
    pub fn delete_vectors_except(&self, model_id: &str) -> Result<usize, String> {
        let mut removed = self
            .conn
            .execute(
                "DELETE FROM chunk_vec_shadow WHERE model_id != ?1",
                params![model_id],
            )
            .map_err(|err| err.to_string())?;
        if matches!(self.vector_plan(model_id)?, VectorPlan::Live) {
            removed += self
                .conn
                .execute(
                    "DELETE FROM chunk_vec WHERE model_id != ?1",
                    params![model_id],
                )
                .map_err(|err| err.to_string())?;
        }
        Ok(removed)
    }

    /// Bulk insert path for benchmarks: many prepared transcripts in one transaction.
    pub fn bulk_upsert(&mut self, transcripts: Vec<CanonicalTranscript>) -> Result<usize, String> {
        let now = now_ms();
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        let mut count = 0usize;
        for transcript in transcripts {
            let normalized = V1Normalizer
                .normalize_for_lang(&transcript.joined_text(), transcript.language.as_deref());
            let sha = content_sha(&normalized);
            let key = identity_key(
                transcript.job_id.as_deref(),
                transcript.source_url.as_deref(),
                &sha,
            );
            let id = transcript_id(&key);
            insert_transcript_row(&tx, &id, &key, &sha, &transcript, now)?;
            insert_rows(&tx, &id, &transcript)?;
            tx.execute(
                "INSERT OR IGNORE INTO library_transcript(library_id, transcript_id) VALUES (?1, ?2)",
                params![DEFAULT_LIBRARY_ID, id],
            )
            .map_err(|err| err.to_string())?;
            count += 1;
        }
        tx.commit().map_err(|err| err.to_string())?;
        Ok(count)
    }
}

// -------------------------------------------------------------------- row writers

fn insert_transcript_row(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    key: &str,
    sha: &str,
    transcript: &CanonicalTranscript,
    now: i64,
) -> Result<(), String> {
    let language = transcript.language.as_deref();
    let title_norm = V1Normalizer.normalize_for_lang(&transcript.title, language);
    let creator_norm = transcript
        .creator
        .as_deref()
        .map(|creator| V1Normalizer.normalize_for_lang(creator, language));
    let injection = transcript
        .segments
        .iter()
        .any(|segment| crate::injection::looks_like_injection(&segment.text));
    tx.execute(
        "INSERT INTO transcript(
            id, identity_key, job_id, source_url, title, title_override, title_norm,
            creator, creator_norm, platform, content_type, language, method, duration_s,
            source_format, format_rank, content_sha, minhash, version, added_at, updated_at,
            status, error, injection_flag)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, 1, ?18, ?18, 'indexed', NULL, ?19)",
        params![
            id,
            key,
            transcript.job_id,
            transcript.source_url,
            transcript.title,
            title_norm,
            transcript.creator,
            creator_norm,
            transcript.platform,
            transcript.content_type,
            transcript.language,
            transcript.method,
            transcript.duration_s,
            transcript.source_format,
            transcript.format_rank,
            sha,
            Vec::<u8>::new(),
            now,
            injection as i64,
        ],
    )
    .map_err(|err| err.to_string())?;
    Ok(())
}

fn update_metadata(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    transcript: &CanonicalTranscript,
    key: &str,
    now: i64,
) -> Result<(), String> {
    let language = transcript.language.as_deref();
    let title_norm = V1Normalizer.normalize_for_lang(&transcript.title, language);
    let creator_norm = transcript
        .creator
        .as_deref()
        .map(|creator| V1Normalizer.normalize_for_lang(creator, language));
    tx.execute(
        "UPDATE transcript SET identity_key = ?2,
            job_id = COALESCE(?3, job_id), source_url = COALESCE(?4, source_url),
            title = ?5, title_norm = ?6, creator = COALESCE(?7, creator),
            creator_norm = COALESCE(?8, creator_norm), platform = COALESCE(?9, platform),
            content_type = COALESCE(?10, content_type), language = COALESCE(?11, language),
            method = COALESCE(?12, method), duration_s = COALESCE(?13, duration_s),
            source_format = ?14, format_rank = ?15, updated_at = ?16
         WHERE id = ?1",
        params![
            id,
            key,
            transcript.job_id,
            transcript.source_url,
            transcript.title,
            title_norm,
            transcript.creator,
            creator_norm,
            transcript.platform,
            transcript.content_type,
            transcript.language,
            transcript.method,
            transcript.duration_s,
            transcript.source_format,
            transcript.format_rank,
            now,
        ],
    )
    .map_err(|err| err.to_string())?;
    reindex_fts(tx, id)
}

fn fill_missing_metadata(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    transcript: &CanonicalTranscript,
    key: &str,
    old_key: &str,
    now: i64,
) -> Result<(), String> {
    let new_key = stronger_key(old_key, key);
    tx.execute(
        "UPDATE transcript SET identity_key = ?2, job_id = COALESCE(job_id, ?3),
            source_url = COALESCE(source_url, ?4), updated_at = CASE WHEN identity_key != ?2 THEN ?5 ELSE updated_at END
         WHERE id = ?1",
        params![id, new_key, transcript.job_id, transcript.source_url, now],
    )
    .map_err(|err| err.to_string())?;
    Ok(())
}

/// `job:` beats `url:` beats `hash:`; never weaken an identity.
fn stronger_key(old_key: &str, new_key: &str) -> String {
    let rank = |key: &str| {
        if key.starts_with("job:") {
            0
        } else if key.starts_with("url:") {
            1
        } else {
            2
        }
    };
    if rank(new_key) < rank(old_key) {
        new_key.to_string()
    } else {
        old_key.to_string()
    }
}

/// Remove FTS rows, chunks (and their vectors) and segments; keep the transcript row.
fn clear_transcript_rows(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<Vec<i64>, String> {
    let chunk_ids: Vec<i64> = {
        let mut stmt = tx
            .prepare("SELECT id FROM chunk WHERE transcript_id = ?1")
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![id], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())?
    };
    {
        let mut delete_fts = tx
            .prepare_cached("DELETE FROM chunk_fts WHERE rowid = ?1")
            .map_err(|err| err.to_string())?;
        for chunk_id in &chunk_ids {
            delete_fts
                .execute(params![chunk_id])
                .map_err(|err| err.to_string())?;
        }
    }
    tx.execute("DELETE FROM chunk WHERE transcript_id = ?1", params![id])
        .map_err(|err| err.to_string())?;
    tx.execute("DELETE FROM segment WHERE transcript_id = ?1", params![id])
        .map_err(|err| err.to_string())?;
    Ok(chunk_ids)
}

fn insert_rows(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    transcript: &CanonicalTranscript,
) -> Result<(), String> {
    let language = transcript.language.as_deref();
    let title: String = tx
        .query_row(
            "SELECT COALESCE(title_override, title) FROM transcript WHERE id = ?1",
            params![id],
            |row| row.get::<_, Option<String>>(0),
        )
        .map_err(|err| err.to_string())?
        .unwrap_or_else(|| transcript.title.clone());
    {
        let mut insert_segment = tx
            .prepare_cached(
                "INSERT INTO segment(transcript_id, idx, start_ms, end_ms, speaker, text, uncertain_json, time_quality)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .map_err(|err| err.to_string())?;
        for segment in &transcript.segments {
            let uncertain = if segment.uncertain.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&segment.uncertain).unwrap_or_else(|_| "[]".into()))
            };
            insert_segment
                .execute(params![
                    id,
                    segment.idx,
                    segment.start_ms.map(|value| value as i64),
                    segment.end_ms.map(|value| value as i64),
                    segment.speaker,
                    segment.text,
                    uncertain,
                    segment.time_quality.as_str(),
                ])
                .map_err(|err| err.to_string())?;
        }
    }
    let chunks = chunk_transcript(id, transcript);
    let mut insert_chunk = tx
        .prepare_cached(
            "INSERT INTO chunk(
                transcript_id, ord, seg_from, seg_to, start_ms, end_ms, speakers, text,
                est_tokens, simhash, has_uncertain, injection_flag, public_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )
        .map_err(|err| err.to_string())?;
    let mut insert_fts = tx
        .prepare_cached(
            "INSERT INTO chunk_fts(rowid, title, speakers, body, stem, phon) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .map_err(|err| err.to_string())?;
    let by_idx: HashMap<u32, &str> = transcript
        .segments
        .iter()
        .map(|segment| (segment.idx, segment.text.as_str()))
        .collect();
    for chunk in &chunks {
        let injection = crate::injection::looks_like_injection(&chunk.text);
        // Schema v3: '' when the text is exactly its segments joined by one space (readers
        // rebuild it, CHUNK_TEXT_SQL); split segments keep their own text.
        let rebuilt: Option<Vec<&str>> = (chunk.seg_from..=chunk.seg_to)
            .map(|idx| by_idx.get(&idx).copied())
            .collect();
        let stored = match rebuilt {
            Some(parts) if !chunk.text.is_empty() && parts.join(" ") == chunk.text => "",
            _ => chunk.text.as_str(),
        };
        insert_chunk
            .execute(params![
                id,
                chunk.ord,
                chunk.seg_from,
                chunk.seg_to,
                chunk.start_ms.map(|value| value as i64),
                chunk.end_ms.map(|value| value as i64),
                chunk.speakers.join(","),
                stored,
                chunk.est_tokens,
                chunk.simhash as i64,
                chunk.has_uncertain as i64,
                (chunk.injection_flag || injection) as i64,
                chunk.public_id,
            ])
            .map_err(|err| err.to_string())?;
        let rowid = tx.last_insert_rowid();
        let (title_n, speakers, body, stem, phon) =
            fts_document(&title, &chunk.speakers, &chunk.text, language);
        insert_fts
            .execute(params![rowid, title_n, speakers, body, stem, phon])
            .map_err(|err| err.to_string())?;
    }
    write_minhash(tx, id, &transcript.joined_text(), language).map_err(|err| err.to_string())?;
    Ok(())
}

/// Store the transcript's MinHash signature and its LSH band rows (ULTRAPLAN 3.11).
pub(crate) fn write_minhash(
    conn: &Connection,
    id: &str,
    joined_text: &str,
    language: Option<&str>,
) -> rusqlite::Result<()> {
    let normalized = V1Normalizer.normalize_for_lang(joined_text, language);
    let sig = crate::dedup::minhash(&normalized);
    conn.execute(
        "UPDATE transcript SET minhash = ?2 WHERE id = ?1",
        params![id, crate::dedup::to_bytes(&sig)],
    )?;
    conn.execute(
        "DELETE FROM minhash_band WHERE transcript_id = ?1",
        params![id],
    )?;
    let mut insert = conn.prepare_cached(
        "INSERT OR IGNORE INTO minhash_band(band, key, transcript_id) VALUES (?1, ?2, ?3)",
    )?;
    for (band, key) in crate::dedup::band_keys(&sig).into_iter().enumerate() {
        insert.execute(params![band as i64, key, id])?;
    }
    Ok(())
}

/// Version of the words in the index. 2 (31 Dec 2026): Spanish, German, French and Portuguese
/// words are stemmed; before, they were stored as they are. 3: talks in these languages that
/// version 0.1.0 had called English get their language too.
const STEM_V: &str = "3";

/// Once after an update: rewrite the rows of the languages whose stems changed, and find the
/// talks that only have the wrong language. Passages, their ids and their vectors stay, except
/// where [`recut_long_paragraphs`] has to cut a talk again.
fn refresh_stems(conn: &mut Connection) -> Result<(), String> {
    let found = |err: rusqlite::Error| err.to_string();
    let current: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = 'stem_v'", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(found)?;
    if current.as_deref() == Some(STEM_V) {
        return Ok(());
    }
    let talks: Vec<(String, String)> = conn
        .prepare(
            "SELECT id, language FROM transcript WHERE language IN ('en', 'es', 'de', 'fr', 'pt')",
        )
        .and_then(|mut stmt| {
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(found)?;
    let tx = conn.transaction().map_err(found)?;
    for (id, stored) in &talks {
        let words = joined_segments(&tx, id).map_err(found)?;
        let language = language_of_stored(Some(stored), &words);
        relabel(&tx, id, &words, &language)?;
        if language != "en" && recut_long_paragraphs(&tx, id, &language)?.is_empty() {
            reindex_fts(&tx, id)?;
        }
    }
    tx.execute(
        "INSERT INTO meta(key, value) VALUES ('stem_v', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![STEM_V],
    )
    .map_err(found)?;
    tx.commit().map_err(found)
}

/// [`CanonicalTranscript::joined_text`] of a stored transcript.
fn joined_segments(conn: &Connection, id: &str) -> rusqlite::Result<String> {
    let texts: Vec<String> = conn
        .prepare_cached("SELECT text FROM segment WHERE transcript_id = ?1 ORDER BY idx")?
        .query_map(params![id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(texts.join(" "))
}

/// Give a stored transcript its language, and the hashes its words have in that language (the
/// same file imported again must meet this one). Its id stays. The caller rewrites the FTS rows.
fn relabel(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    words: &str,
    language: &str,
) -> Result<(), String> {
    let found = |err: rusqlite::Error| err.to_string();
    let (old_language, old_sha, title, creator): (
        Option<String>,
        String,
        Option<String>,
        Option<String>,
    ) = tx
        .query_row(
            "SELECT language, content_sha, title, creator FROM transcript WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(found)?;
    let sha = content_sha(&V1Normalizer.normalize_for_lang(words, Some(language)));
    if old_language.as_deref() == Some(language) && old_sha == sha {
        return Ok(());
    }
    let normalized = |text: Option<String>| {
        text.map(|text| V1Normalizer.normalize_for_lang(&text, Some(language)))
    };
    tx.execute(
        "UPDATE transcript SET language = ?2, content_sha = ?3, title_norm = ?4, creator_norm = ?5
         WHERE id = ?1",
        params![id, language, sha, normalized(title), normalized(creator)],
    )
    .map_err(found)?;
    // The same words may be here a second time under that key: then this one keeps its old key.
    tx.execute(
        "UPDATE OR IGNORE transcript SET identity_key = ?2
         WHERE id = ?1 AND identity_key LIKE 'hash:%'",
        params![id, identity_key(None, None, &sha)],
    )
    .map_err(found)?;
    write_minhash(tx, id, words, Some(language)).map_err(found)
}

/// Cut a talk again when `language` cuts its long paragraphs at other words than its passages
/// were cut at. A paragraph without full stops (auto captions pasted as one block) is cut by
/// length, and how much text is one passage depends on the language. Whoever shows a passage
/// makes the same cut, and would find no text for a passage of another one. The words and the id
/// stay; the vectors are made again. Returns the rows of the passages that went.
fn recut_long_paragraphs(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    language: &str,
) -> Result<Vec<i64>, String> {
    let found = |err: rusqlite::Error| err.to_string();
    let segments: Vec<CanonicalSegment> = tx
        .prepare_cached(
            "SELECT idx, start_ms, end_ms, speaker, text, uncertain_json, time_quality
             FROM segment WHERE transcript_id = ?1 ORDER BY idx",
        )
        .and_then(|mut stmt| stmt.query_map(params![id], segment_from_row)?.collect())
        .map_err(found)?;
    let pieces: Vec<String> = segments
        .iter()
        .filter_map(|segment| long_segment_pieces(&segment.text, Some(language)))
        .flatten()
        .collect();
    if pieces.is_empty() {
        return Ok(Vec::new());
    }
    let passages: Vec<String> = tx
        .prepare(&format!(
            "SELECT {CHUNK_TEXT_SQL} FROM chunk c WHERE c.transcript_id = ?1"
        ))
        .and_then(|mut stmt| stmt.query_map(params![id], |row| row.get(0))?.collect())
        .map_err(found)?;
    let whole = |piece: &String| passages.iter().any(|text| text.contains(piece.as_str()));
    if pieces.iter().all(whole) {
        return Ok(Vec::new());
    }
    let removed = clear_transcript_rows(tx, id)?;
    insert_rows(tx, id, &words_only(language, segments))?;
    Ok(removed)
}

/// What [`insert_rows`] needs of a talk whose own row is already there.
fn words_only(language: &str, segments: Vec<CanonicalSegment>) -> CanonicalTranscript {
    CanonicalTranscript {
        schema_v: 1,
        title: String::new(),
        creator: None,
        language: Some(language.to_string()),
        method: None,
        source_url: None,
        job_id: None,
        platform: None,
        content_type: None,
        duration_s: None,
        source_format: String::new(),
        format_rank: 0,
        segments,
        uncertain_spans: Vec::new(),
    }
}

/// Rewrite every FTS row of one transcript (after a title or language change).
fn reindex_fts(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<(), String> {
    let (title, language): (String, Option<String>) = tx
        .query_row(
            "SELECT COALESCE(title_override, title, ''), language FROM transcript WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|err| err.to_string())?;
    let rows: Vec<(i64, String, String)> = {
        let mut stmt = tx
            .prepare(&format!(
                "SELECT c.id, c.speakers, {CHUNK_TEXT_SQL} FROM chunk c WHERE c.transcript_id = ?1"
            ))
            .map_err(|err| err.to_string())?;
        let mapped = stmt
            .query_map(params![id], |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    row.get(2)?,
                ))
            })
            .map_err(|err| err.to_string())?;
        mapped
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())?
    };
    for (rowid, speakers, text) in rows {
        tx.execute("DELETE FROM chunk_fts WHERE rowid = ?1", params![rowid])
            .map_err(|err| err.to_string())?;
        let (title_n, speakers_n, body, stem, phon) = fts_document(
            &title,
            &split_speakers(&speakers),
            &text,
            language.as_deref(),
        );
        tx.execute(
            "INSERT INTO chunk_fts(rowid, title, speakers, body, stem, phon) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![rowid, title_n, speakers_n, body, stem, phon],
        )
        .map_err(|err| err.to_string())?;
    }
    Ok(())
}

// -------------------------------------------------------------------- helpers

fn assert_sqlite(conn: &Connection) -> Result<(), String> {
    let version: String = conn
        .query_row("SELECT sqlite_version()", [], |row| row.get(0))
        .map_err(|err| err.to_string())?;
    if !sqlite_at_least(&version, 3, 43, 0) {
        return Err(format!(
            "SQLite {version} is older than 3.43.0, which FTS5 contentless_delete needs."
        ));
    }
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.fts_probe USING fts5(body); DROP TABLE temp.fts_probe;",
    )
    .map_err(|_| "SQLite was built without FTS5.".to_string())?;
    Ok(())
}

fn sqlite_at_least(version: &str, major: u32, minor: u32, patch: u32) -> bool {
    let mut parts = version
        .split('.')
        .filter_map(|part| part.parse::<u32>().ok());
    let got = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    got >= (major, minor, patch)
}

fn ensure_default_library(conn: &Connection) -> Result<(), String> {
    let now = now_ms();
    conn.execute(
        "INSERT OR IGNORE INTO library(id, name, name_norm, description, shared, created_at, updated_at)
         VALUES (?1, ?2, ?3, NULL, 1, ?4, ?4)",
        params![
            DEFAULT_LIBRARY_ID,
            DEFAULT_LIBRARY_NAME,
            library_name_norm(DEFAULT_LIBRARY_NAME),
            now
        ],
    )
    .map_err(|err| err.to_string())?;
    Ok(())
}

fn clean_library_name(name: &str) -> Result<String, String> {
    let collapsed = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return Err("Give the library a name.".to_string());
    }
    if collapsed.chars().count() > 80 {
        return Err("Library names can be up to 80 characters.".to_string());
    }
    Ok(collapsed)
}

pub fn library_name_norm(name: &str) -> String {
    V1Normalizer.normalize(name)
}

fn short_hash(input: &str) -> String {
    let hex = blake3::hash(input.as_bytes()).to_hex();
    hex.as_str()[..12].to_string()
}

fn split_speakers(raw: &str) -> Vec<String> {
    raw.split(',')
        .filter(|item| !item.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn library_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LibraryRow> {
    let id: String = row.get(0)?;
    Ok(LibraryRow {
        is_default: id == DEFAULT_LIBRARY_ID,
        id,
        name: row.get(1)?,
        description: row.get(2)?,
        shared: row.get::<_, i64>(3)? != 0,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
        transcript_count: row.get::<_, i64>(6)? as u64,
    })
}

fn segment_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CanonicalSegment> {
    let quality: String = row.get(6)?;
    let uncertain_json: Option<String> = row.get(5)?;
    Ok(CanonicalSegment {
        idx: row.get::<_, i64>(0)? as u32,
        start_ms: row.get::<_, Option<i64>>(1)?.map(|value| value as u64),
        end_ms: row.get::<_, Option<i64>>(2)?.map(|value| value as u64),
        speaker: row.get(3)?,
        text: row.get(4)?,
        time_quality: parse_time_quality(&quality),
        uncertain: uncertain_json
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default(),
    })
}

fn chunk_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<IndexedChunk> {
    let speakers: String = row.get::<_, Option<String>>(6)?.unwrap_or_default();
    Ok(IndexedChunk {
        public_id: row.get(0)?,
        ord: row.get::<_, i64>(1)? as u32,
        seg_from: row.get::<_, i64>(2)? as u32,
        seg_to: row.get::<_, i64>(3)? as u32,
        start_ms: row.get::<_, Option<i64>>(4)?.map(|value| value as u64),
        end_ms: row.get::<_, Option<i64>>(5)?.map(|value| value as u64),
        speakers: split_speakers(&speakers),
        text: row.get(7)?,
        est_tokens: row.get::<_, i64>(8)? as u32,
        simhash: row.get::<_, i64>(9)? as u64,
        has_uncertain: row.get::<_, i64>(10)? != 0,
        injection_flag: row.get::<_, i64>(11)? != 0,
        transcript_id: row.get(12)?,
    })
}

fn transcript_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredTranscript> {
    Ok(StoredTranscript {
        id: row.get(0)?,
        identity_key: row.get(1)?,
        content_sha: row.get(2)?,
        transcript: CanonicalTranscript {
            schema_v: 1,
            title: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            creator: row.get(4)?,
            language: row.get(5)?,
            method: row.get(6)?,
            source_url: row.get(7)?,
            job_id: row.get(8)?,
            platform: row.get(9)?,
            content_type: row.get(10)?,
            duration_s: row.get(11)?,
            source_format: row.get(12)?,
            format_rank: row.get::<_, i64>(13)? as u8,
            segments: Vec::new(),
            uncertain_spans: Vec::new(),
        },
        chunks: Vec::new(),
    })
}

fn parse_time_quality(value: &str) -> TimeQuality {
    match value {
        "exact" => TimeQuality::Exact,
        "derived" => TimeQuality::Derived,
        "interpolated" => TimeQuality::Interpolated,
        _ => TimeQuality::None,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use msd_types::{CanonicalSegment, TimeQuality};

    fn segment(idx: u32, start_s: u64, text: &str) -> CanonicalSegment {
        CanonicalSegment {
            idx,
            start_ms: Some(start_s * 1000),
            end_ms: Some(start_s * 1000 + 4000),
            speaker: None,
            text: text.into(),
            time_quality: TimeQuality::Exact,
            uncertain: Vec::new(),
        }
    }

    fn sample() -> CanonicalTranscript {
        CanonicalTranscript {
            schema_v: 1,
            title: "Interview".into(),
            creator: Some("Ada Lovelace".into()),
            language: Some("en".into()),
            method: None,
            source_url: None,
            job_id: None,
            platform: None,
            content_type: None,
            duration_s: Some(1200.0),
            source_format: "txt".into(),
            format_rank: 5,
            segments: vec![segment(0, 754, "We kept the words as they were said.")],
            uncertain_spans: Vec::new(),
        }
    }

    fn greek() -> CanonicalTranscript {
        let mut t = sample();
        t.title = "Ομιλία".into();
        t.creator = None;
        t.language = Some("el".into());
        t.segments = vec![
            segment(0, 5, "Η οικονομία της Ελλάδας μεγάλωσε 3,5% πέρσι."),
            segment(1, 12, "Κρατήσαμε τα λόγια όπως ειπώθηκαν."),
        ];
        t
    }

    #[test]
    fn a_library_of_an_older_version_gets_the_word_forms_of_its_languages() {
        let dir = std::env::temp_dir().join(format!("msd-stems-{}", now_ms()));
        let path = dir.join("corpus.sqlite");
        let mut store = SqliteStore::open(&path).unwrap();
        let mut talk = sample();
        talk.language = Some("es".into());
        talk.segments = vec![segment(
            0,
            0,
            "Los entrenamientos largos se hacen los domingos.",
        )];
        store.upsert(talk).unwrap();
        let forms = |store: &SqliteStore| store.search_fts("entrenamiento", 5).unwrap().len();
        assert_eq!(forms(&store), 1);
        // What an older version stored: every word as it is, and no `stem_v`.
        let id: i64 = store
            .conn
            .query_row("SELECT id FROM chunk", [], |row| row.get(0))
            .unwrap();
        let words = "los entrenamientos largos se hacen los domingos";
        store
            .conn
            .execute("DELETE FROM chunk_fts WHERE rowid = ?1", params![id])
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO chunk_fts(rowid, title, speakers, body, stem, phon) VALUES (?1, '', '', ?2, ?2, '')",
                params![id, words],
            )
            .unwrap();
        store
            .conn
            .execute("DELETE FROM meta WHERE key = 'stem_v'", [])
            .unwrap();
        assert_eq!(forms(&store), 0);
        drop(store);
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(forms(&store), 1);
        assert_eq!(store.meta("stem_v").unwrap().as_deref(), Some(STEM_V));
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persists_and_finds_keyword() {
        let dir = std::env::temp_dir().join(format!("msd-index-{}", now_ms()));
        let path = dir.join("corpus.sqlite");
        let mut store = SqliteStore::open(&path).unwrap();
        store.upsert(sample()).unwrap();
        assert_eq!(store.transcript_count().unwrap(), 1);
        let hits = store.search_fts("kept the words", 5).unwrap();
        assert!(!hits.is_empty());
        assert!(hits[0].text.to_lowercase().contains("kept"));
        drop(store);
        let reopened = SqliteStore::open(&path).unwrap();
        assert_eq!(reopened.transcript_count().unwrap(), 1);
        assert_eq!(reopened.meta("schema_v").unwrap().as_deref(), Some("3"));
        let mode: String = reopened
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
        drop(reopened);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn batched_chunk_lookup_matches_single_lookups() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        store.upsert(sample()).unwrap();
        store.upsert(greek()).unwrap();
        let ids: Vec<i64> = store
            .search_fts("kept", 10)
            .unwrap()
            .iter()
            .chain(store.search_fts("οικονομια", 10).unwrap().iter())
            .map(|hit| hit.chunk_id)
            .collect();
        assert!(ids.len() >= 2);
        let mut asked = ids.clone();
        asked.push(987_654_321); // stale id: simply absent
        let batch = store.chunks_by_rowids(&asked).unwrap();
        assert_eq!(batch.len(), ids.len());
        for id in &ids {
            let one = store.chunk_by_rowid(*id).unwrap().unwrap();
            let many = &batch[id];
            assert_eq!(many.chunk.public_id, one.chunk.public_id);
            assert_eq!(many.chunk.text, one.chunk.text);
            assert_eq!(many.title, one.title);
            assert_eq!(many.creator, one.creator);
            let transcript = store
                .transcript_row(&one.chunk.transcript_id)
                .unwrap()
                .unwrap();
            assert_eq!(one.creator, transcript.creator);
        }
        assert!(store.chunks_by_rowids(&[]).unwrap().is_empty());
    }

    #[test]
    fn greek_queries_fold_accents_case_and_inflection() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        store.upsert(greek()).unwrap();
        for query in [
            "οικονομια",
            "ΟΙΚΟΝΟΜΙΑ",
            "οικονομίας",
            "Ελλαδα",
            "κρατησαμε",
        ] {
            let hits = store.search_fts(query, 5).unwrap();
            assert!(!hits.is_empty(), "no hit for {query}");
        }
        // Numbers: 3,5% is stored as the token 3p5; both spellings find it.
        assert!(!store.search_fts("3,5%", 5).unwrap().is_empty());
        assert!(!store.search_fts("3.5", 5).unwrap().is_empty());
    }

    #[test]
    fn short_acronyms_are_searchable() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let mut t = sample();
        t.segments = vec![segment(0, 1, "The A.I. team and the EQ test.")];
        store.upsert(t).unwrap();
        assert!(!store.search_fts("AI", 5).unwrap().is_empty());
        assert!(!store.search_fts("eq", 5).unwrap().is_empty());
    }

    #[test]
    fn duplicate_upgrade_and_update_verdicts() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let first = store.upsert_detailed(sample(), None).unwrap();
        assert_eq!(first.verdict, UpsertVerdict::Imported);
        let again = store.upsert_detailed(sample(), None).unwrap();
        assert_eq!(again.verdict, UpsertVerdict::Duplicate);
        assert_eq!(again.stored.id, first.stored.id);

        // Same content, richer format with a job id: upgrade in place, same id.
        let mut json = sample();
        json.source_format = "export_json".into();
        json.format_rank = 2;
        json.job_id = Some("job_11111111-2222-3333-4444-555555555555".into());
        let upgraded = store.upsert_detailed(json.clone(), None).unwrap();
        assert_eq!(upgraded.verdict, UpsertVerdict::Upgraded);
        assert_eq!(upgraded.stored.id, first.stored.id);
        assert_eq!(upgraded.stored.transcript.format_rank, 2);
        assert_eq!(store.transcript_count().unwrap(), 1);

        // Same job, different text: re-indexed in place, memberships kept.
        let lib = store.create_library("Talks", None, true).unwrap();
        store.add_to_library(&lib.id, &first.stored.id).unwrap();
        json.segments = vec![segment(0, 10, "A corrected line about pricing.")];
        let updated = store.upsert_detailed(json, None).unwrap();
        assert_eq!(updated.verdict, UpsertVerdict::Updated);
        assert_eq!(updated.stored.id, first.stored.id);
        assert!(!updated.removed_chunk_ids.is_empty());
        assert_eq!(store.libraries_of(&first.stored.id).unwrap(), vec![lib.id]);
        assert!(store.search_fts("kept", 5).unwrap().is_empty());
        assert!(!store.search_fts("pricing", 5).unwrap().is_empty());
    }

    #[test]
    fn delete_removes_every_index_row() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let stored = store.upsert(sample()).unwrap();
        let chunk_ids = store.chunk_ids_of(&stored.id).unwrap();
        store
            .store_embeddings(
                "m1",
                &[(
                    stored.chunks[0].public_id.clone(),
                    VectorRow {
                        chunk_id: chunk_ids[0],
                        dim: 2,
                        scale: 0.1,
                        v: vec![1, 2],
                    },
                )],
            )
            .unwrap();
        assert_eq!(store.load_vectors("m1").unwrap().len(), 1);
        let removed = store.delete_transcript(&stored.id).unwrap().unwrap();
        assert_eq!(removed, chunk_ids);
        assert!(store.search_fts("kept", 5).unwrap().is_empty());
        assert!(store.load_vectors("m1").unwrap().is_empty());
        let counts = store.counts(Some("m1")).unwrap();
        assert_eq!(
            (counts.transcripts, counts.segments, counts.chunks),
            (0, 0, 0)
        );
        let fts_rows: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM chunk_fts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(fts_rows, 0);
        assert!(store.delete_transcript(&stored.id).unwrap().is_none());
    }

    #[test]
    fn libraries_membership_and_sharing() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let en = store.upsert(sample()).unwrap();
        let el = store.upsert(greek()).unwrap();
        let private = store.create_library("Private notes", None, false).unwrap();
        assert!(store.create_library("private  NOTES", None, true).is_err());
        store.add_to_library(&private.id, &el.id).unwrap();
        // The Greek transcript lives only in a private library: hidden from assistants.
        let shared = store.shared_transcript_ids().unwrap();
        assert!(shared.contains(&en.id));
        assert!(!shared.contains(&el.id));
        let filter = ChunkFilter {
            shared_only: true,
            ..Default::default()
        };
        assert!(store
            .search_fts_filtered("οικονομια", Some("el"), &filter, 5)
            .unwrap()
            .is_empty());
        // Library filter.
        let only_private = ChunkFilter {
            library_ids: Some(vec![private.id.clone()]),
            ..Default::default()
        };
        assert!(store
            .search_fts_filtered("kept", Some("en"), &only_private, 5)
            .unwrap()
            .is_empty());
        let libs = store.list_libraries().unwrap();
        assert_eq!(libs[0].id, DEFAULT_LIBRARY_ID);
        assert_eq!(libs[0].transcript_count, 2);
        assert_eq!(
            store.resolve_library("private notes").unwrap().unwrap().id,
            private.id
        );
        let renamed = store.rename_library(&private.id, "Νότες").unwrap();
        assert_eq!(renamed.name, "Νότες");
        assert!(store.delete_library(DEFAULT_LIBRARY_ID, false).is_err());
        let deleted = store.delete_library(&private.id, true).unwrap();
        assert_eq!(deleted, vec![el.id.clone()]);
        assert_eq!(store.transcript_count().unwrap(), 1);
        // Master switch off: nothing is shared.
        store.set_library_shared(DEFAULT_LIBRARY_ID, false).unwrap();
        assert!(store.shared_transcript_ids().unwrap().is_empty());
    }

    #[test]
    fn creator_and_language_filters() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        store.upsert(sample()).unwrap();
        let filter = ChunkFilter {
            creator_norm: Some(library_name_norm("ada")),
            ..Default::default()
        };
        assert!(!store
            .search_fts_filtered("kept", Some("en"), &filter, 5)
            .unwrap()
            .is_empty());
        let filter = ChunkFilter {
            language: Some("el".into()),
            ..Default::default()
        };
        assert!(store
            .search_fts_filtered("kept", Some("en"), &filter, 5)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn title_override_is_searchable() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let stored = store.upsert(sample()).unwrap();
        assert!(store.search_fts("zanzibar", 5).unwrap().is_empty());
        assert!(store
            .set_title_override(&stored.id, Some("Zanzibar notes"))
            .unwrap());
        assert_eq!(store.title_of(&stored.id), "Zanzibar notes");
        assert!(!store.search_fts("zanzibar", 5).unwrap().is_empty());
    }

    #[test]
    fn pending_embeddings_follow_the_model_id() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let stored = store.upsert(sample()).unwrap();
        let pending = store.pending_embeddings("m1", 10).unwrap();
        assert_eq!(pending.len(), stored.chunks.len());
        let rows = vec_rows(&store, "m1");
        assert_eq!(rows.len(), pending.len());
        store.store_embeddings("m1", &rows).unwrap();
        assert_eq!(store.pending_embedding_count("m1").unwrap(), 0);
        assert_eq!(
            store.transcript_row(&stored.id).unwrap().unwrap().status,
            "ready"
        );
        // A new model id makes every chunk pending again.
        assert_eq!(
            store.pending_embedding_count("m2").unwrap() as usize,
            rows.len()
        );
    }

    fn vec_rows(store: &SqliteStore, model: &str) -> Vec<(String, VectorRow)> {
        store
            .pending_embeddings(model, 1_000)
            .unwrap()
            .iter()
            .map(|p| {
                let row = VectorRow {
                    chunk_id: p.chunk_id,
                    dim: 2,
                    scale: 0.5,
                    v: vec![3, 4],
                };
                (p.public_id.clone(), row)
            })
            .collect()
    }

    /// The model works on a passage without the lock. Meanwhile the talk is deleted and another
    /// one gets its row ids: the vector of the deleted words must not become the new one's.
    #[test]
    fn a_vector_never_lands_on_a_passage_that_took_the_row_of_a_deleted_one() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let first = store.upsert(sample()).unwrap();
        let old = vec_rows(&store, "m1");
        store.delete_transcript(&first.id).unwrap();
        store.upsert(greek()).unwrap();
        let new = vec_rows(&store, "m1");
        assert_eq!(
            old[0].1.chunk_id, new[0].1.chunk_id,
            "SQLite reuses the row id"
        );
        assert!(store.store_embeddings("m1", &old).unwrap().is_empty());
        assert!(store.load_vectors("m1").unwrap().is_empty());
        let written = store.store_embeddings("m1", &new).unwrap();
        assert_eq!(written.len(), new.len());
        assert_eq!(store.pending_embedding_count("m1").unwrap(), 0);
    }

    fn prices_in_spanish() -> CanonicalTranscript {
        let mut talk = sample();
        talk.title = "Precios del año".into();
        talk.creator = None;
        talk.segments = vec![
            segment(0, 1, "El curso cuesta 10.000 euros y dura una semana."),
            segment(1, 8, "Los clientes que ya pagan se quedan con su precio."),
        ];
        talk
    }

    /// Version 0.1.0 called every talk without a language English, and hashed it as English.
    fn called_english(store: &mut SqliteStore) -> StoredTranscript {
        let mut old = prices_in_spanish();
        old.language = Some("en".into());
        let stored = store.upsert(old).unwrap();
        store
            .conn
            .execute("DELETE FROM meta WHERE key = 'stem_v'", [])
            .unwrap();
        stored
    }

    #[test]
    fn a_talk_that_an_older_version_called_english_gets_its_language_in_place() {
        let dir = std::env::temp_dir().join(format!("msd-relabel-{}", now_ms()));
        let path = dir.join("corpus.sqlite");
        let mut store = SqliteStore::open(&path).unwrap();
        let english = store.upsert(sample()).unwrap();
        let old = called_english(&mut store);
        let private = store.create_library("Work", None, false).unwrap();
        store.add_to_library(&private.id, &old.id).unwrap();
        let rows = vec_rows(&store, "m1");
        store.store_embeddings("m1", &rows).unwrap();
        assert!(store.search_fts("cuestan", 5).unwrap().is_empty());
        drop(store);

        let mut store = SqliteStore::open(&path).unwrap();
        let row = store.transcript_row(&old.id).unwrap().unwrap();
        assert_eq!(row.language.as_deref(), Some("es"));
        assert_eq!(store.search_fts("cuestan", 5).unwrap().len(), 1);
        assert_eq!(store.libraries_of(&old.id).unwrap(), vec![private.id]);
        assert_eq!(store.load_vectors("m1").unwrap().len(), rows.len());
        assert_eq!(
            store.transcript_row(&english.id).unwrap().unwrap().language,
            Some("en".into())
        );
        // The same file again is the same talk, not a second one that assistants could read.
        let mut again = prices_in_spanish();
        again.language = Some("es".into());
        let again = store.upsert_checked(again, None, false).unwrap();
        assert_eq!(again.verdict, UpsertVerdict::Duplicate);
        assert_eq!(again.stored.id, old.id);
        assert_eq!(store.transcript_count().unwrap(), 2);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_paragraph_that_is_cut_elsewhere_is_cut_again() {
        let sentences: Vec<String> = (0..120)
            .map(|n| format!("El equipo {n} de la casa decidió que los precios suben en marzo"))
            .collect();
        let paragraph = |end: &str| {
            let mut talk = prices_in_spanish();
            talk.language = Some("en".into());
            talk.segments = vec![segment(0, 1, &sentences.join(end))];
            talk
        };
        for (end, cut_again) in [(". ", false), (" ", true)] {
            let dir = std::env::temp_dir().join(format!("msd-recut-{}-{cut_again}", now_ms()));
            let path = dir.join("corpus.sqlite");
            let mut store = SqliteStore::open(&path).unwrap();
            let id = store.upsert(paragraph(end)).unwrap().id;
            let rows = vec_rows(&store, "m1");
            store.store_embeddings("m1", &rows).unwrap();
            store
                .conn
                .execute("DELETE FROM meta WHERE key = 'stem_v'", [])
                .unwrap();
            drop(store);
            let store = SqliteStore::open(&path).unwrap();
            let kept = store.load_vectors("m1").unwrap().len();
            assert_eq!(kept, if cut_again { 0 } else { rows.len() });
            let passages = store.chunks_of(&id).unwrap();
            for piece in long_segment_pieces(&paragraph(end).segments[0].text, Some("es")).unwrap()
            {
                assert!(passages.iter().any(|p| p.text.contains(&piece)));
            }
            drop(store);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_source_comes_back_under_its_own_id() {
        // The id of the file's name, as an older version made it from the English hash.
        let old_id = called_english(&mut SqliteStore::open_in_memory().unwrap()).id;
        let mut source = prices_in_spanish();
        source.language = Some("en".into());
        let mut store = SqliteStore::open_in_memory().unwrap();
        for _ in 0..2 {
            assert_eq!(
                store.restore_source(&old_id, source.clone()).unwrap().0,
                old_id
            );
            assert_eq!(store.transcript_count().unwrap(), 1);
        }
        let row = store.transcript_row(&old_id).unwrap().unwrap();
        assert_eq!(row.language.as_deref(), Some("es"));
        assert_eq!(store.search_fts("cuestan", 5).unwrap().len(), 1);
        // The same talk under a second name is the talk that is here.
        assert_eq!(
            store
                .restore_source("tr_0123456789abcdef", source.clone())
                .unwrap()
                .0,
            old_id
        );
        // A name that is no id of ours gets a real one.
        let (other, _) = store.restore_source("..\\notes", greek()).unwrap();
        assert!(is_transcript_id(&other));
        assert_eq!(store.transcript_count().unwrap(), 2);
    }

    #[test]
    fn a_rebuild_writes_a_broken_word_index_again_and_keeps_the_vectors() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let stored = store.upsert(sample()).unwrap();
        let rows = vec_rows(&store, "m1");
        store.store_embeddings("m1", &rows).unwrap();
        store.conn.execute("DELETE FROM chunk_fts", []).unwrap();
        assert!(store.search_fts("kept", 5).unwrap().is_empty());
        store.restore_source(&stored.id, sample()).unwrap();
        assert_eq!(store.search_fts("kept", 5).unwrap().len(), 1);
        assert_eq!(store.load_vectors("m1").unwrap().len(), rows.len());
        // The library has newer words than its copy in `sources`: they stay.
        let mut older = sample();
        older.segments = vec![segment(0, 754, "An older text of the same talk.")];
        for job in [None, Some("job_1".to_string())] {
            // With a job id too, which finds the talk whatever its words are.
            older.job_id = job.clone();
            store
                .conn
                .execute(
                    "UPDATE transcript SET identity_key = COALESCE('job:' || ?2, identity_key) WHERE id = ?1",
                    params![stored.id, job],
                )
                .unwrap();
            let (id, removed) = store.restore_source(&stored.id, older.clone()).unwrap();
            assert_eq!((id, removed.len()), (stored.id.clone(), 0));
            assert_eq!(store.search_fts("kept", 5).unwrap().len(), 1);
            assert_eq!(store.transcript_count().unwrap(), 1);
        }
    }

    #[test]
    fn a_model_change_fills_the_shadow_and_swaps_in_one_step() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        store.upsert(sample()).unwrap();
        store.upsert(greek()).unwrap();
        let old = vec_rows(&store, "old");
        store.store_embeddings("old", &old).unwrap();
        store.set_meta("embed_model_id", "old").unwrap();
        assert_eq!(store.vector_plan("old").unwrap(), VectorPlan::Live);
        assert_eq!(
            store.vector_plan("new").unwrap(),
            VectorPlan::Shadow { live: "old".into() }
        );
        // Half of the new vectors: the old ones still serve, nothing swaps.
        let new = vec_rows(&store, "new");
        assert_eq!(new.len(), old.len());
        store.store_embeddings("new", &new[..1]).unwrap();
        assert_eq!(store.load_vectors("old").unwrap().len(), old.len());
        assert_eq!(store.shadow_progress("new").unwrap(), (1, old.len() as u64));
        assert_eq!(store.swap_shadow("new").unwrap(), 0);
        // The rest, then the swap.
        let rest = vec_rows(&store, "new");
        store.store_embeddings("new", &rest).unwrap();
        assert_eq!(store.pending_embedding_count("new").unwrap(), 0);
        assert_eq!(store.swap_shadow("new").unwrap(), old.len());
        assert!(store.load_vectors("old").unwrap().is_empty());
        assert_eq!(store.load_vectors("new").unwrap().len(), old.len());
        assert_eq!(store.live_model_id().unwrap().as_deref(), Some("new"));
        assert_eq!(store.shadow_progress("new").unwrap().0, 0);
        assert_eq!(store.vector_plan("new").unwrap(), VectorPlan::Live);
    }

    #[test]
    fn derivable_chunk_text_is_not_stored_twice() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let mut long = sample();
        long.segments = (0..60)
            .map(|i| {
                segment(
                    i,
                    u64::from(i) * 5,
                    &format!("Line {i} talks about harbour number {i}."),
                )
            })
            .collect();
        // One segment over the hard cap: its chunks are split pieces and keep their own text.
        let huge = (0..500)
            .map(|i| format!("word{i}"))
            .collect::<Vec<_>>()
            .join(" ")
            + ".";
        long.segments.push(segment(60, 400, &huge));
        let stored = store.upsert(long).unwrap();
        let empty: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM chunk WHERE text = ''", [], |row| {
                row.get(0)
            })
            .unwrap();
        let kept: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM chunk WHERE text != ''", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(empty >= 1, "joined chunks are rebuilt from segments");
        assert!(kept >= 1, "split pieces keep their text");
        // Every reader returns the chunker's text.
        let read = store.chunks_of(&stored.id).unwrap();
        assert_eq!(read.len(), stored.chunks.len());
        for (a, b) in read.iter().zip(&stored.chunks) {
            assert_eq!(a.text, b.text);
            let row = store.chunk_by_public_id(&a.public_id).unwrap().unwrap();
            assert_eq!(row.chunk.text, b.text);
        }
        let pending = store.pending_embeddings("m", 100).unwrap();
        assert!(pending.iter().all(|p| !p.text.is_empty()));
        let hits = store.search_fts("harbour", 50).unwrap();
        assert!(hits.iter().all(|h| !h.text.is_empty()));
    }

    #[test]
    fn the_fts_deadline_stops_a_slow_query_and_keeps_what_it_had() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let mut many = sample();
        many.segments = (0..3_000)
            .map(|i| {
                segment(
                    i,
                    u64::from(i) * 5,
                    &format!("common word number {i} common."),
                )
            })
            .collect();
        store.upsert(many).unwrap();
        let (all, cut) = store
            .search_fts_deadline(
                "common",
                Some("en"),
                &ChunkFilter::default(),
                100,
                FTS_DEADLINE,
            )
            .unwrap();
        assert!(!cut);
        assert!(!all.is_empty());
        let (partial, cut) = store
            .search_fts_deadline(
                "common",
                Some("en"),
                &ChunkFilter::default(),
                100,
                Duration::ZERO,
            )
            .unwrap();
        assert!(cut, "a zero deadline interrupts the scan");
        assert!(partial.len() <= all.len());
        // The connection is fine afterwards, and no deadline is left armed.
        let (again, cut) = store
            .search_fts_deadline(
                "common",
                Some("en"),
                &ChunkFilter::default(),
                100,
                FTS_DEADLINE,
            )
            .unwrap();
        assert!(!cut);
        assert_eq!(again.len(), all.len());
        assert!(store.transcript_count().is_ok());
    }

    #[test]
    fn query_cache_is_keyed_by_hash_and_keeps_the_newest() {
        let store = SqliteStore::open_in_memory().unwrap();
        let key = query_cache_key("m1", 1, "harbour opening");
        assert_eq!(key.len(), 64);
        assert!(!key.contains("harbour"));
        assert_ne!(key, query_cache_key("m2", 1, "harbour opening"));
        assert_ne!(key, query_cache_key("m1", 2, "harbour opening"));
        store.query_cache_put(&key, "m1", &[0.25, -1.5], 3).unwrap();
        assert_eq!(store.query_cache_get(&key).unwrap(), Some(vec![0.25, -1.5]));
        for i in 0..5 {
            let other = query_cache_key("m1", 1, &format!("q{i}"));
            store.query_cache_put(&other, "m1", &[i as f32], 3).unwrap();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(store.query_cache_len().unwrap(), 3);
        assert_eq!(
            store.query_cache_get(&key).unwrap(),
            None,
            "oldest went first"
        );
        let text: String = store
            .conn
            .query_row(
                "SELECT group_concat(key || model_key, '|') FROM query_cache",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!text.contains("q4"), "no readable query text is stored");
        store
            .query_cache_put(&query_cache_key("m2", 1, "x"), "m2", &[1.0], 3)
            .unwrap();
        store.query_cache_clear(Some("m2")).unwrap();
        assert_eq!(store.query_cache_len().unwrap(), 1);
        store.query_cache_clear(None).unwrap();
        assert_eq!(store.query_cache_len().unwrap(), 0);
    }

    #[test]
    fn keyed_query_cache_keys_need_the_secret_and_cleared_vectors_are_zeroed() {
        let plain = query_cache_key("m1", 1, "harbour opening");
        let keyed = query_cache_key_with(b"install secret one", "m1", 1, "harbour opening");
        assert_eq!(keyed.len(), 64);
        assert_ne!(keyed, plain, "an unkeyed guess does not match");
        assert_ne!(
            keyed,
            query_cache_key_with(b"install secret two", "m1", 1, "harbour opening")
        );
        assert_eq!(
            keyed,
            query_cache_key_with(b"install secret one", "m1", 1, "harbour opening")
        );
        // A secret longer than one block is hashed first (HMAC), not cut to 64 bytes.
        let long = vec![7u8; 100];
        assert_ne!(
            query_cache_key_with(&long, "m", 1, "q"),
            query_cache_key_with(&long[..64], "m", 1, "q")
        );

        let dir = std::env::temp_dir().join(format!("msd-qcache-{}", now_ms()));
        let path = dir.join("corpus.sqlite");
        // A vector whose bytes are easy to find in the file.
        let marker: Vec<f32> = (0..64).map(|i| 1234.5 + i as f32).collect();
        let marker_bytes: Vec<u8> = marker.iter().flat_map(|v| v.to_le_bytes()).collect();
        {
            let store = SqliteStore::open(&path).unwrap();
            store
                .query_cache_put(&keyed, "m1", &marker, QUERY_CACHE_TEST_CAP)
                .unwrap();
            let before: i64 = store
                .conn
                .query_row("PRAGMA secure_delete", [], |r| r.get(0))
                .unwrap();
            store.query_cache_clear(None).unwrap();
            let after: i64 = store
                .conn
                .query_row("PRAGMA secure_delete", [], |r| r.get(0))
                .unwrap();
            assert_eq!(before, after, "the corpus keeps its own setting");
        }
        let mut file = std::fs::read(&path).unwrap();
        if let Ok(wal) = std::fs::read(path.with_extension("sqlite-wal")) {
            file.extend(wal);
        }
        assert!(
            !file.windows(marker_bytes.len()).any(|w| w == marker_bytes),
            "the cleared vector is not left in the file"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    const QUERY_CACHE_TEST_CAP: usize = 8;

    fn long_talk(seed: u64, words: usize) -> CanonicalTranscript {
        let mut s = seed;
        let mut text = Vec::new();
        for _ in 0..words {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            text.push(format!("w{}", (s >> 40) % 4000));
        }
        let mut t = sample();
        t.title = format!("Talk {seed}");
        t.creator = None;
        t.duration_s = Some(600.0);
        t.segments = text
            .chunks(16)
            .enumerate()
            .map(|(i, part)| segment(i as u32, i as u64 * 5, &(part.join(" ") + ".")))
            .collect();
        t
    }

    #[test]
    fn near_duplicates_merge_or_ask() {
        let mut store = SqliteStore::open_in_memory().unwrap();
        let base = long_talk(1, 3_000);
        let first = store.upsert_detailed(base.clone(), None).unwrap();
        assert_eq!(first.verdict, UpsertVerdict::Imported);
        // The same recording with a few words changed, richer format, same duration: merged.
        let mut richer = base.clone();
        richer.segments[3].text = "A changed line.".into();
        richer.source_format = "export_json".into();
        richer.format_rank = 2;
        let merged = store.upsert_detailed(richer, None).unwrap();
        assert!(merged.near_merged);
        assert_eq!(merged.verdict, UpsertVerdict::Upgraded);
        assert_eq!(merged.stored.id, first.stored.id);
        assert_eq!(store.transcript_count().unwrap(), 1);
        // About 10% different: imported, with a "looks like the same transcript" verdict.
        let mut edited = base.clone();
        for i in (0..edited.segments.len()).step_by(12) {
            edited.segments[i].text = format!("Another line {i}.");
        }
        let asked = store.upsert_detailed(edited, None).unwrap();
        assert_eq!(asked.verdict, UpsertVerdict::Imported);
        let near = asked.near_duplicate.clone().expect("asks");
        assert_eq!(near.transcript_id, first.stored.id);
        assert!(
            near.similarity >= 0.85 && near.similarity < 0.95,
            "{}",
            near.similarity
        );
        // A different talk is not a near-duplicate.
        let other = store.upsert_detailed(long_talk(2, 3_000), None).unwrap();
        assert!(other.near_duplicate.is_none());
        // Merge folds the second into the first.
        let lib = store.create_library("Kept", None, true).unwrap();
        store.add_to_library(&lib.id, &asked.stored.id).unwrap();
        let removed = store
            .merge_transcripts(&first.stored.id, &asked.stored.id)
            .unwrap();
        assert!(!removed.is_empty());
        assert!(store.transcript_row(&asked.stored.id).unwrap().is_none());
        assert!(store
            .libraries_of(&first.stored.id)
            .unwrap()
            .contains(&lib.id));
        assert_eq!(
            store
                .near_decision(&asked.stored.id, &first.stored.id)
                .unwrap()
                .as_deref(),
            Some("merged")
        );
        let bands: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM minhash_band WHERE transcript_id = ?1",
                params![asked.stored.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(bands, 0, "bands go with the transcript");
        // Different job ids never merge automatically.
        let mut job_a = long_talk(3, 3_000);
        job_a.job_id = Some("job_aaaaaaaa-0000-4000-8000-000000000000".into());
        let mut job_b = job_a.clone();
        job_b.job_id = Some("job_bbbbbbbb-0000-4000-8000-000000000000".into());
        job_b.segments[1].text = "One changed line.".into();
        store.upsert_detailed(job_a, None).unwrap();
        let second_job = store.upsert_detailed(job_b, None).unwrap();
        assert_eq!(second_job.verdict, UpsertVerdict::Imported);
        assert!(second_job.near_duplicate.is_some());
        // A rebuild does not merge or ask.
        let quiet = store
            .upsert_checked(long_talk(1, 3_000), None, false)
            .unwrap();
        assert!(quiet.near_duplicate.is_none() && !quiet.near_merged);
    }

    /// A schema v2 library written the way the v2 code wrote it (f16 vectors next to an int8
    /// prefix, full chunk text), then opened by this code: vectors keep their cosine, chunk
    /// text reads the same, and MinHash signatures are filled.
    #[test]
    fn upgrades_a_v2_library_written_by_the_previous_code() {
        let dir =
            std::env::temp_dir().join(format!("msd-index-v2-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("corpus.sqlite");
        let mut original = sample();
        original.segments = (0..40)
            .map(|i| segment(i, u64::from(i) * 5, &format!("Line {i} about the harbour.")))
            .collect();
        let chunks = crate::chunk::chunk_transcript("tr_v2", &original);
        let full: Vec<f32> = (0..8).map(|i| (i as f32 - 3.5) / 10.0).collect();
        let norm = full.iter().map(|v| v * v).sum::<f32>().sqrt();
        let unit: Vec<f32> = full.iter().map(|v| v / norm).collect();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(crate::migrate::MIGRATIONS[0].1).unwrap();
            conn.execute_batch(crate::migrate::MIGRATIONS[1].1).unwrap();
            conn.execute("INSERT INTO meta(key, value) VALUES ('schema_v', '2')", [])
                .unwrap();
            conn.execute(
                "INSERT INTO transcript(id, identity_key, title, source_format, format_rank,
                    content_sha, minhash, version, added_at, updated_at, status, language, duration_s)
                 VALUES ('tr_v2', 'hash:x', 'Interview', 'txt', 5, 'x', x'', 1, 1, 1, 'ready', 'en', 200.0)",
                [],
            )
            .unwrap();
            for s in &original.segments {
                conn.execute(
                    "INSERT INTO segment(transcript_id, idx, start_ms, end_ms, text, time_quality)
                     VALUES ('tr_v2', ?1, ?2, ?3, ?4, 'exact')",
                    params![
                        s.idx,
                        s.start_ms.map(|v| v as i64),
                        s.end_ms.map(|v| v as i64),
                        s.text
                    ],
                )
                .unwrap();
            }
            let f16: Vec<u8> = unit
                .iter()
                .flat_map(|v| half_bits(*v).to_le_bytes())
                .collect();
            for c in &chunks {
                conn.execute(
                    "INSERT INTO chunk(transcript_id, ord, seg_from, seg_to, start_ms, end_ms, speakers,
                        text, est_tokens, simhash, has_uncertain, public_id)
                     VALUES ('tr_v2', ?1, ?2, ?3, ?4, ?5, '', ?6, ?7, ?8, 0, ?9)",
                    params![c.ord, c.seg_from, c.seg_to, c.start_ms.map(|v| v as i64),
                        c.end_ms.map(|v| v as i64), c.text, c.est_tokens, c.simhash as i64, c.public_id],
                )
                .unwrap();
                let rowid = conn.last_insert_rowid();
                let (t, sp, b, st, ph) = fts_document("Interview", &[], &c.text, Some("en"));
                conn.execute(
                    "INSERT INTO chunk_fts(rowid, title, speakers, body, stem, phon) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![rowid, t, sp, b, st, ph],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO chunk_vec(chunk_id, model_id, dim, v256, s256, vfull) VALUES (?1, 'gemma', 8, ?2, 0.01, ?3)",
                    params![rowid, vec![1u8; 8], f16],
                )
                .unwrap();
            }
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.meta("schema_v").unwrap().as_deref(), Some("3"));
        let rows = store.load_vectors("gemma").unwrap();
        assert_eq!(rows.len(), chunks.len());
        for row in &rows {
            assert_eq!(row.dim, 8);
            let back: Vec<f32> = row.v.iter().map(|b| *b as i8 as f32 * row.scale).collect();
            let cos: f32 = back.iter().zip(&unit).map(|(a, b)| a * b).sum::<f32>()
                / back.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!(cos > 0.999, "cosine kept: {cos}");
        }
        let read = store.chunks_of("tr_v2").unwrap();
        for (a, b) in read.iter().zip(&chunks) {
            assert_eq!(a.text, b.text);
        }
        let stored_empty: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM chunk WHERE text = ''", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(stored_empty as usize, chunks.len());
        let minhash: Vec<u8> = store
            .conn
            .query_row(
                "SELECT minhash FROM transcript WHERE id = 'tr_v2'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(minhash.len(), crate::dedup::MINHASH_SIZE * 4);
        assert!(!store.search_fts("harbour", 5).unwrap().is_empty());
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn compact_gives_free_pages_back() {
        let dir = std::env::temp_dir().join(format!(
            "msd-index-compact-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let path = dir.join("corpus.sqlite");
        let mut store = SqliteStore::open(&path).unwrap();
        let stored = store.upsert(long_talk(9, 20_000)).unwrap();
        store.wal_checkpoint(true).unwrap();
        store.delete_transcript(&stored.id).unwrap();
        store.wal_checkpoint(true).unwrap();
        assert!(store.free_bytes().unwrap() > 100_000);
        let before = std::fs::metadata(&path).unwrap().len();
        store.compact().unwrap();
        assert_eq!(store.free_bytes().unwrap(), 0);
        assert!(std::fs::metadata(&path).unwrap().len() < before);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// f32 → binary16 (round toward zero is enough for the test vectors).
    fn half_bits(value: f32) -> u16 {
        let bits = value.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
        let mant = ((bits >> 13) & 0x03ff) as u16;
        if value == 0.0 || exp <= 0 {
            return sign;
        }
        sign | ((exp as u16) << 10) | mant
    }
}
