//! Persistent corpus.sqlite store with FTS5 BM25. Display text stays verbatim.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use msd_normalize::V1Normalizer;
use msd_types::{CanonicalTranscript, IndexedChunk, Normalizer};
use rusqlite::{params, Connection, OptionalExtension};

use crate::chunk::chunk_transcript;
use crate::fts::{fts_document, match_query, BM25_WEIGHTS};
use crate::identity::{content_sha, identity_key, transcript_id};
use crate::migrate::migration_sql;
use crate::schema::{DEFAULT_LIBRARY_ID, DEFAULT_LIBRARY_NAME, SCHEMA_V};
use crate::store::StoredTranscript;

#[derive(Debug)]
pub struct SqliteStore {
    conn: Connection,
    path: PathBuf,
}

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
    pub speakers: Vec<String>,
    pub text: String,
    pub score: f64,
}

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let conn = Connection::open(&path).map_err(|err| err.to_string())?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|err| err.to_string())?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|err| err.to_string())?;
        conn.busy_timeout(std::time::Duration::from_millis(5_000))
            .map_err(|err| err.to_string())?;
        assert_sqlite(&conn)?;
        apply_schema(&conn)?;
        ensure_default_library(&conn)?;
        Ok(Self { conn, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn upsert(&mut self, transcript: CanonicalTranscript) -> Result<StoredTranscript, String> {
        let normalized = V1Normalizer
            .normalize_for_lang(&transcript.joined_text(), transcript.language.as_deref());
        let sha = content_sha(&normalized);
        let key = identity_key(
            transcript.job_id.as_deref(),
            transcript.source_url.as_deref(),
            &sha,
        );
        if let Some(existing) = self.find_by_identity(&key)? {
            if existing.content_sha == sha
                && existing.transcript.format_rank <= transcript.format_rank
            {
                return Ok(existing);
            }
            self.delete_transcript(&existing.id)?;
        }
        let id = transcript_id(&key);
        let chunks = chunk_transcript(&id, &transcript);
        let now = now_ms();
        let title_norm =
            V1Normalizer.normalize_for_lang(&transcript.title, transcript.language.as_deref());
        let creator_norm = transcript.creator.as_deref().map(|creator| {
            V1Normalizer.normalize_for_lang(creator, transcript.language.as_deref())
        });
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        tx.execute(
            "INSERT INTO transcript(
                id, identity_key, job_id, source_url, title, title_override, title_norm,
                creator, creator_norm, platform, content_type, language, method, duration_s,
                source_format, format_rank, content_sha, minhash, version, added_at, updated_at,
                status, error, injection_flag)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, 1, ?18, ?18, 'indexed', NULL, 0)",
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
                vec![0u8; 512],
                now,
            ],
        )
        .map_err(|err| err.to_string())?;
        tx.execute(
            "INSERT OR IGNORE INTO library_transcript(library_id, transcript_id) VALUES (?1, ?2)",
            params![DEFAULT_LIBRARY_ID, id],
        )
        .map_err(|err| err.to_string())?;
        for segment in &transcript.segments {
            let uncertain =
                serde_json::to_string(&segment.uncertain).unwrap_or_else(|_| "[]".into());
            tx.execute(
                "INSERT INTO segment(transcript_id, idx, start_ms, end_ms, speaker, text, uncertain_json, time_quality)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    id,
                    segment.idx,
                    segment.start_ms.map(|value| value as i64),
                    segment.end_ms.map(|value| value as i64),
                    segment.speaker,
                    segment.text,
                    uncertain,
                    segment.time_quality.as_str(),
                ],
            )
            .map_err(|err| err.to_string())?;
        }
        for chunk in &chunks {
            tx.execute(
                "INSERT INTO chunk(
                    transcript_id, ord, seg_from, seg_to, start_ms, end_ms, speakers, text,
                    est_tokens, simhash, has_uncertain, injection_flag, public_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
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
                    chunk.injection_flag as i64,
                    chunk.public_id,
                ],
            )
            .map_err(|err| err.to_string())?;
            let rowid = tx.last_insert_rowid();
            let (title, speakers, body, stem, phon) = fts_document(
                &transcript.title,
                &chunk.speakers,
                &chunk.text,
                transcript.language.as_deref(),
            );
            tx.execute(
                "INSERT INTO chunk_fts(rowid, title, speakers, body, stem, phon) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![rowid, title, speakers, body, stem, phon],
            )
            .map_err(|err| err.to_string())?;
        }
        tx.commit().map_err(|err| err.to_string())?;
        Ok(StoredTranscript {
            id,
            identity_key: key,
            content_sha: sha,
            transcript,
            chunks,
        })
    }

    pub fn get(&self, id: &str) -> Result<Option<StoredTranscript>, String> {
        let row = self
            .conn
            .query_row(
                "SELECT id, identity_key, content_sha, title, creator, language, method, source_url,
                        job_id, platform, content_type, duration_s, source_format, format_rank
                 FROM transcript WHERE id = ?1",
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

    pub fn list(&self) -> Result<Vec<StoredTranscript>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, identity_key, content_sha, title, creator, language, method, source_url,
                        job_id, platform, content_type, duration_s, source_format, format_rank
                 FROM transcript ORDER BY title COLLATE NOCASE",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map([], transcript_from_row)
            .map_err(|err| err.to_string())?;
        let mut items = Vec::new();
        for row in rows {
            let mut stored = row.map_err(|err| err.to_string())?;
            stored.transcript.segments = self.segments_of(&stored.id)?;
            stored.chunks = self.chunks_of(&stored.id)?;
            items.push(stored);
        }
        Ok(items)
    }

    pub fn search_fts(&self, query: &str, limit: usize) -> Result<Vec<FtsHit>, String> {
        let language = self.majority_language()?;
        let Some(match_expr) = match_query(query, language.as_deref()) else {
            return Ok(Vec::new());
        };
        let sql = format!(
            "SELECT chunk.id, chunk.public_id, chunk.transcript_id, transcript.title, transcript.duration_s,
                    transcript.language, chunk.start_ms, chunk.end_ms, chunk.seg_from, chunk.speakers, chunk.text,
                    bm25(chunk_fts, {w0}, {w1}, {w2}, {w3}, {w4}) AS score
             FROM chunk_fts
             JOIN chunk ON chunk.id = chunk_fts.rowid
             JOIN transcript ON transcript.id = chunk.transcript_id
             WHERE chunk_fts MATCH ?1
             ORDER BY score
             LIMIT ?2",
            w0 = BM25_WEIGHTS[0],
            w1 = BM25_WEIGHTS[1],
            w2 = BM25_WEIGHTS[2],
            w3 = BM25_WEIGHTS[3],
            w4 = BM25_WEIGHTS[4],
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![match_expr, limit as i64], |row| {
                let speakers: String = row.get::<_, Option<String>>(9)?.unwrap_or_default();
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
                    speakers: speakers
                        .split(',')
                        .filter(|item| !item.is_empty())
                        .map(ToOwned::to_owned)
                        .collect(),
                    text: row.get(10)?,
                    // FTS5 bm25() is more negative when better; invert for ranking display.
                    score: -row.get::<_, f64>(11)?,
                })
            })
            .map_err(|err| err.to_string())?;
        let mut hits = Vec::new();
        for row in rows {
            hits.push(row.map_err(|err| err.to_string())?);
        }
        Ok(hits)
    }

    pub fn title_of(&self, transcript_id: &str) -> String {
        self.conn
            .query_row(
                "SELECT title FROM transcript WHERE id = ?1",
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

    pub fn fetch_chunk(&self, public_id: &str) -> Result<Option<IndexedChunk>, String> {
        self.conn
            .query_row(
                "SELECT transcript_id, public_id, ord, seg_from, seg_to, start_ms, end_ms, speakers, text,
                        est_tokens, simhash, has_uncertain, injection_flag
                 FROM chunk WHERE public_id = ?1",
                params![public_id],
                |row| {
                    let speakers: String = row.get::<_, Option<String>>(7)?.unwrap_or_default();
                    Ok(IndexedChunk {
                        transcript_id: row.get(0)?,
                        public_id: row.get(1)?,
                        ord: row.get::<_, i64>(2)? as u32,
                        seg_from: row.get::<_, i64>(3)? as u32,
                        seg_to: row.get::<_, i64>(4)? as u32,
                        start_ms: row.get::<_, Option<i64>>(5)?.map(|value| value as u64),
                        end_ms: row.get::<_, Option<i64>>(6)?.map(|value| value as u64),
                        speakers: speakers
                            .split(',')
                            .filter(|item| !item.is_empty())
                            .map(ToOwned::to_owned)
                            .collect(),
                        text: row.get(8)?,
                        est_tokens: row.get::<_, i64>(9)? as u32,
                        simhash: row.get::<_, i64>(10)? as u64,
                        has_uncertain: row.get::<_, i64>(11)? != 0,
                        injection_flag: row.get::<_, i64>(12)? != 0,
                    })
                },
            )
            .optional()
            .map_err(|err| err.to_string())
    }

    fn find_by_identity(&self, key: &str) -> Result<Option<StoredTranscript>, String> {
        let id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM transcript WHERE identity_key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())?;
        match id {
            Some(id) => self.get(&id),
            None => Ok(None),
        }
    }

    fn delete_transcript(&mut self, id: &str) -> Result<(), String> {
        let chunk_ids: Vec<i64> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id FROM chunk WHERE transcript_id = ?1")
                .map_err(|err| err.to_string())?;
            let rows = stmt
                .query_map(params![id], |row| row.get(0))
                .map_err(|err| err.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|err| err.to_string())?
        };
        let tx = self.conn.transaction().map_err(|err| err.to_string())?;
        for chunk_id in chunk_ids {
            tx.execute("DELETE FROM chunk_fts WHERE rowid = ?1", params![chunk_id])
                .map_err(|err| err.to_string())?;
        }
        tx.execute("DELETE FROM transcript WHERE id = ?1", params![id])
            .map_err(|err| err.to_string())?;
        tx.commit().map_err(|err| err.to_string())?;
        Ok(())
    }

    fn segments_of(&self, transcript_id: &str) -> Result<Vec<msd_types::CanonicalSegment>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT idx, start_ms, end_ms, speaker, text, uncertain_json, time_quality
                 FROM segment WHERE transcript_id = ?1 ORDER BY idx",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![transcript_id], |row| {
                let quality: String = row.get(6)?;
                let uncertain_json: String = row
                    .get::<_, Option<String>>(5)?
                    .unwrap_or_else(|| "[]".into());
                Ok(msd_types::CanonicalSegment {
                    idx: row.get::<_, i64>(0)? as u32,
                    start_ms: row.get::<_, Option<i64>>(1)?.map(|value| value as u64),
                    end_ms: row.get::<_, Option<i64>>(2)?.map(|value| value as u64),
                    speaker: row.get(3)?,
                    text: row.get(4)?,
                    time_quality: parse_time_quality(&quality),
                    uncertain: serde_json::from_str(&uncertain_json).unwrap_or_default(),
                })
            })
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    fn chunks_of(&self, transcript_id: &str) -> Result<Vec<IndexedChunk>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT public_id, ord, seg_from, seg_to, start_ms, end_ms, speakers, text,
                        est_tokens, simhash, has_uncertain, injection_flag
                 FROM chunk WHERE transcript_id = ?1 ORDER BY ord",
            )
            .map_err(|err| err.to_string())?;
        let rows = stmt
            .query_map(params![transcript_id], |row| {
                let speakers: String = row.get::<_, Option<String>>(6)?.unwrap_or_default();
                Ok(IndexedChunk {
                    public_id: row.get(0)?,
                    transcript_id: transcript_id.to_string(),
                    ord: row.get::<_, i64>(1)? as u32,
                    seg_from: row.get::<_, i64>(2)? as u32,
                    seg_to: row.get::<_, i64>(3)? as u32,
                    start_ms: row.get::<_, Option<i64>>(4)?.map(|value| value as u64),
                    end_ms: row.get::<_, Option<i64>>(5)?.map(|value| value as u64),
                    speakers: speakers
                        .split(',')
                        .filter(|item| !item.is_empty())
                        .map(ToOwned::to_owned)
                        .collect(),
                    text: row.get(7)?,
                    est_tokens: row.get::<_, i64>(8)? as u32,
                    simhash: row.get::<_, i64>(9)? as u64,
                    has_uncertain: row.get::<_, i64>(10)? != 0,
                    injection_flag: row.get::<_, i64>(11)? != 0,
                })
            })
            .map_err(|err| err.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| err.to_string())
    }

    fn majority_language(&self) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT language FROM transcript WHERE language IS NOT NULL LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| err.to_string())
    }
}

fn assert_sqlite(conn: &Connection) -> Result<(), String> {
    let version: String = conn
        .query_row("SELECT sqlite_version()", [], |row| row.get(0))
        .map_err(|err| err.to_string())?;
    if !sqlite_at_least(&version, 3, 43, 0) {
        return Err(format!(
            "SQLite {version} is older than 3.43.0, which FTS5 contentless_delete needs."
        ));
    }
    let fts: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_compile_options WHERE compile_options = 'ENABLE_FTS5'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if fts == 0 {
        // bundled rusqlite enables FTS5; still probe by creating a temp table if the pragma is missing.
        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS temp.fts_probe USING fts5(body); DROP TABLE temp.fts_probe;",
        )
        .map_err(|_| "SQLite was built without FTS5.".to_string())?;
    }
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

fn apply_schema(conn: &Connection) -> Result<(), String> {
    let current: u32 = conn
        .query_row("SELECT value FROM meta WHERE key = 'schema_v'", [], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .map_err(|err| err.to_string())?
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    if current >= SCHEMA_V {
        return Ok(());
    }
    let sql =
        migration_sql(current).ok_or_else(|| format!("No migration from schema {current}"))?;
    conn.execute_batch("BEGIN IMMEDIATE;")
        .map_err(|err| err.to_string())?;
    if let Err(err) = conn.execute_batch(sql) {
        let _ = conn.execute_batch("ROLLBACK;");
        return Err(err.to_string());
    }
    conn.execute(
        "INSERT INTO meta(key, value) VALUES ('schema_v', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SCHEMA_V.to_string()],
    )
    .map_err(|err| err.to_string())?;
    conn.execute_batch("COMMIT;")
        .map_err(|err| err.to_string())?;
    Ok(())
}

fn ensure_default_library(conn: &Connection) -> Result<(), String> {
    let now = now_ms();
    conn.execute(
        "INSERT OR IGNORE INTO library(id, name, name_norm, description, shared, created_at, updated_at)
         VALUES (?1, ?2, ?3, NULL, 1, ?4, ?4)",
        params![
            DEFAULT_LIBRARY_ID,
            DEFAULT_LIBRARY_NAME,
            DEFAULT_LIBRARY_NAME.to_lowercase(),
            now
        ],
    )
    .map_err(|err| err.to_string())?;
    Ok(())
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

fn parse_time_quality(value: &str) -> msd_types::TimeQuality {
    match value {
        "exact" => msd_types::TimeQuality::Exact,
        "derived" => msd_types::TimeQuality::Derived,
        "interpolated" => msd_types::TimeQuality::Interpolated,
        _ => msd_types::TimeQuality::None,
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

    fn sample() -> CanonicalTranscript {
        CanonicalTranscript {
            schema_v: 1,
            title: "Interview".into(),
            creator: None,
            language: Some("en".into()),
            method: None,
            source_url: None,
            job_id: None,
            platform: None,
            content_type: None,
            duration_s: Some(1200.0),
            source_format: "txt".into(),
            format_rank: 5,
            segments: vec![CanonicalSegment {
                idx: 0,
                start_ms: Some(754_000),
                end_ms: Some(758_000),
                speaker: None,
                text: "We kept the words as they were said.".into(),
                time_quality: TimeQuality::Exact,
                uncertain: Vec::new(),
            }],
            uncertain_spans: Vec::new(),
        }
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
        let _ = std::fs::remove_dir_all(dir);
    }
}
