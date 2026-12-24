//! Persistent corpus.sqlite store: transcripts, segments, chunks, word FTS5 with a stem column,
//! libraries and vectors. Display text stays verbatim; only index columns are normalized.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use msd_normalize::V1Normalizer;
use msd_types::{CanonicalSegment, CanonicalTranscript, IndexedChunk, Normalizer, TimeQuality};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::chunk::chunk_transcript;
use crate::fts::{fts_document, match_query, BM25_WEIGHTS};
use crate::identity::{content_sha, identity_key, transcript_id};
use crate::migrate::migrate;
use crate::schema::{DEFAULT_LIBRARY_ID, DEFAULT_LIBRARY_NAME};
use crate::store::StoredTranscript;

#[derive(Debug)]
pub struct SqliteStore {
    conn: Connection,
    path: PathBuf,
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

const CHUNK_ROW_SELECT: &str =
    "SELECT c.public_id, c.ord, c.seg_from, c.seg_to, c.start_ms, c.end_ms, c.speakers, c.text,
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
    pub title: String,
    pub text: String,
}

/// One stored vector row as raw blobs (codec lives in `msd-retrieve::dense`).
#[derive(Debug, Clone)]
pub struct VectorRow {
    pub chunk_id: i64,
    pub dim: u32,
    pub v256: Vec<u8>,
    pub s256: f32,
    pub vfull: Vec<u8>,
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

    /// A private in-memory corpus (tests, the CLI, and `Engine::new`).
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|err| err.to_string())?;
        Self::init(conn, PathBuf::from(":memory:"))
    }

    fn init(conn: Connection, path: PathBuf) -> Result<Self, String> {
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|err| err.to_string())?;
        conn.pragma_update(None, "cache_size", -65_536i64)
            .map_err(|err| err.to_string())?;
        conn.pragma_update(None, "temp_store", "MEMORY")
            .map_err(|err| err.to_string())?;
        conn.busy_timeout(std::time::Duration::from_millis(5_000))
            .map_err(|err| err.to_string())?;
        assert_sqlite(&conn)?;
        migrate(&conn)?;
        ensure_default_library(&conn)?;
        Ok(Self { conn, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_in_memory(&self) -> bool {
        self.path == Path::new(":memory:")
    }

    /// Cold-start warm-up (ULTRAPLAN 3.15): read the tables search touches (chunk rows, the
    /// FTS index, transcripts) once, in rowid order, on a separate read-only connection, so the
    /// operating system's file cache holds them before the first query. It never takes the
    /// store's own connection, so search and import keep working while it runs (WAL readers
    /// do not block). Returns the number of bytes read; a missing file reads nothing.
    pub fn warm_file(path: &Path) -> Result<u64, String> {
        if path == Path::new(":memory:") || !path.is_file() {
            return Ok(0);
        }
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|err| err.to_string())?;
        // A small private page cache: the point is the OS cache, not this connection's.
        conn.pragma_update(None, "cache_size", -2_048i64)
            .map_err(|err| err.to_string())?;
        let mut total = 0u64;
        for sql in [
            "SELECT COALESCE(SUM(LENGTH(CAST(text AS BLOB)) + LENGTH(public_id)), 0) FROM chunk",
            "SELECT COALESCE(SUM(LENGTH(block)), 0) FROM chunk_fts_data",
            "SELECT COALESCE(SUM(LENGTH(id) + LENGTH(COALESCE(title, ''))), 0) FROM transcript",
        ] {
            let bytes: i64 = conn
                .query_row(sql, [], |row| row.get(0))
                .map_err(|err| err.to_string())?;
            total += bytes.max(0) as u64;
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
        let existing = match self.id_by_identity(&key)? {
            Some(id) => Some(id),
            None => self.id_by_content_sha(&sha)?,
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
                if old_sha == sha {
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
                let id = transcript_id(&key);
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
        })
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
            .prepare_cached(
                "SELECT public_id, ord, seg_from, seg_to, start_ms, end_ms, speakers, text,
                        est_tokens, simhash, has_uncertain, injection_flag, transcript_id
                 FROM chunk WHERE transcript_id = ?1 ORDER BY ord",
            )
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

    /// Word-level BM25 over normalized body + title and the stem column, filtered.
    pub fn search_fts_filtered(
        &self,
        query: &str,
        language: Option<&str>,
        filter: &ChunkFilter,
        limit: usize,
    ) -> Result<Vec<FtsHit>, String> {
        let Some(match_expr) = match_query(query, language) else {
            return Ok(Vec::new());
        };
        let (filter_sql, mut args) = self.filter_sql(filter, 2)?;
        let sql = format!(
            "SELECT chunk.id, chunk.public_id, chunk.transcript_id,
                    COALESCE(transcript.title_override, transcript.title), transcript.duration_s,
                    transcript.language, chunk.start_ms, chunk.end_ms, chunk.seg_from, chunk.seg_to,
                    chunk.speakers, chunk.text, chunk.simhash,
                    bm25(chunk_fts, {w0}, {w1}, {w2}, {w3}, {w4}) AS score
             FROM chunk_fts
             JOIN chunk ON chunk.id = chunk_fts.rowid
             JOIN transcript ON transcript.id = chunk.transcript_id
             WHERE chunk_fts MATCH ?1 {filter_sql}
             ORDER BY score
             LIMIT {limit}",
            w0 = BM25_WEIGHTS[0],
            w1 = BM25_WEIGHTS[1],
            w2 = BM25_WEIGHTS[2],
            w3 = BM25_WEIGHTS[3],
            w4 = BM25_WEIGHTS[4],
            limit = limit.max(1),
        );
        args.insert(0, match_expr);
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), |row| {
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
                    // FTS5 bm25() is more negative when better; invert so higher is better.
                    score: -row.get::<_, f64>(13)?,
                })
            })
            .map_err(|err| err.to_string())?;
        let mut hits = Vec::new();
        for row in rows {
            hits.push(row.map_err(|err| err.to_string())?);
        }
        Ok(hits)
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

    /// Language used to normalize a query: Greek letters → `el`, else the corpus majority.
    pub fn query_language(&self, query: &str) -> Result<Option<String>, String> {
        if msd_normalize::lang::greek_letter_ratio(query) > 0.30 {
            return Ok(Some("el".to_string()));
        }
        if query.chars().any(char::is_alphabetic) {
            return Ok(Some("en".to_string()));
        }
        self.majority_language()
    }

    pub fn majority_language(&self) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT language FROM transcript WHERE language IS NOT NULL
                 GROUP BY language ORDER BY COUNT(*) DESC, language LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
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
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT c.id, COALESCE(t.title_override, t.title), c.text
                 FROM chunk c JOIN transcript t ON t.id = c.transcript_id
                 LEFT JOIN chunk_vec v ON v.chunk_id = c.id
                 WHERE v.chunk_id IS NULL OR v.model_id != ?1
                 ORDER BY t.added_at DESC, c.transcript_id, c.ord
                 LIMIT ?2",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![model_id, limit as i64], |row| {
                Ok(PendingChunk {
                    chunk_id: row.get(0)?,
                    title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    text: row.get(2)?,
                })
            })
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    pub fn pending_embedding_count(&self, model_id: &str) -> Result<u64, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM chunk c LEFT JOIN chunk_vec v ON v.chunk_id = c.id
                 WHERE v.chunk_id IS NULL OR v.model_id != ?1",
                params![model_id],
                |row| row.get::<_, i64>(0),
            )
            .map(|v| v as u64)
            .map_err(|err| err.to_string())
    }

    /// Write vectors in one transaction. Rows whose chunk vanished meanwhile are skipped.
    /// Transcripts whose chunks are all embedded move to `ready`.
    pub fn store_embeddings(
        &mut self,
        model_id: &str,
        rows: &[VectorRow],
    ) -> Result<usize, String> {
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        let mut written = 0usize;
        {
            let mut insert = tx
                .prepare_cached(
                    "INSERT INTO chunk_vec(chunk_id, model_id, dim, v256, s256, vfull)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE EXISTS (SELECT 1 FROM chunk WHERE id = ?1)
                     ON CONFLICT(chunk_id) DO UPDATE SET model_id = excluded.model_id, dim = excluded.dim,
                        v256 = excluded.v256, s256 = excluded.s256, vfull = excluded.vfull",
                )
                .map_err(|err| err.to_string())?;
            for row in rows {
                written += insert
                    .execute(params![
                        row.chunk_id,
                        model_id,
                        row.dim,
                        row.v256,
                        f64::from(row.s256),
                        row.vfull
                    ])
                    .map_err(|err| err.to_string())?;
            }
        }
        tx.execute(
            "UPDATE transcript SET status = CASE
                WHEN NOT EXISTS (SELECT 1 FROM chunk c LEFT JOIN chunk_vec v ON v.chunk_id = c.id
                                 WHERE c.transcript_id = transcript.id AND (v.chunk_id IS NULL OR v.model_id != ?1))
                THEN 'ready' ELSE 'embedding' END
             WHERE status IN ('indexed', 'embedding', 'ready')",
            params![model_id],
        )
        .map_err(|err| err.to_string())?;
        tx.commit().map_err(|err| err.to_string())?;
        Ok(written)
    }

    /// All vectors of one model, ordered by chunk id (one sequential scan at startup).
    pub fn load_vectors(&self, model_id: &str) -> Result<Vec<VectorRow>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT chunk_id, dim, v256, s256, vfull FROM chunk_vec WHERE model_id = ?1 ORDER BY chunk_id",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![model_id], |row| {
                Ok(VectorRow {
                    chunk_id: row.get(0)?,
                    dim: row.get::<_, i64>(1)? as u32,
                    v256: row.get(2)?,
                    s256: row.get::<_, f64>(3)? as f32,
                    vfull: row.get(4)?,
                })
            })
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    /// Drop vectors of every other model (after a model change finished re-embedding).
    pub fn delete_vectors_except(&self, model_id: &str) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM chunk_vec WHERE model_id != ?1",
                params![model_id],
            )
            .map_err(|err| err.to_string())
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
    for chunk in &chunks {
        let injection = crate::injection::looks_like_injection(&chunk.text);
        insert_chunk
            .execute(params![
                id,
                chunk.ord,
                chunk.seg_from,
                chunk.seg_to,
                chunk.start_ms.map(|value| value as i64),
                chunk.end_ms.map(|value| value as i64),
                chunk.speakers.join(","),
                chunk.text,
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
    Ok(())
}

/// Rewrite every FTS row of one transcript (after a title change).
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
            .prepare("SELECT id, speakers, text FROM chunk WHERE transcript_id = ?1")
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
        assert_eq!(reopened.meta("schema_v").unwrap().as_deref(), Some("2"));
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
                &[VectorRow {
                    chunk_id: chunk_ids[0],
                    dim: 2,
                    v256: vec![1, 2],
                    s256: 0.1,
                    vfull: vec![0, 0, 0, 0],
                }],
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
        let rows: Vec<VectorRow> = pending
            .iter()
            .map(|p| VectorRow {
                chunk_id: p.chunk_id,
                dim: 2,
                v256: vec![1, 1],
                s256: 1.0,
                vfull: vec![0; 4],
            })
            .collect();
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
}
