//! B0-lite: a BabylonMax-style lexical baseline (ULTRAPLAN 3.1, 3.16), rebuilt over the same
//! fixtures. FTS5 `trigram` tokenizer; query cascade: whole query as a phrase, then AND of the
//! terms, then OR (the first non-empty step wins); `max(50, top_k*10)` candidates by bm25; at
//! most 2 hits per transcript; greedy 1,400-character chunks. The FlashRank cross-encoder of the
//! faithful B0 replica is not available here (it is a Python eval-only dependency), so this is
//! "B0-lite". Chunks keep their segment times so every system is scored on the same windows.

use std::collections::HashMap;
use std::path::Path;

use msd_ingest::ingest_bytes;
use rusqlite::{params, Connection};

use crate::{fixture_files, Answer, Question, ScoredHit};

const CHUNK_CHARS: usize = 1_400;
const TOP_K: usize = 10;

pub struct TrigramBaseline {
    conn: Connection,
    spans: HashMap<i64, (String, f64, f64)>,
}

impl TrigramBaseline {
    pub fn build(root: &Path) -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        conn.execute_batch("CREATE VIRTUAL TABLE b0 USING fts5(text, tokenize='trigram');")
            .map_err(|e| e.to_string())?;
        let mut spans = HashMap::new();
        let mut rowid = 0i64;
        for path in fixture_files(root)? {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            let outcome = ingest_bytes(&name, &bytes)?;
            let mut text = String::new();
            let mut start: Option<f64> = None;
            let mut end;
            let segments = outcome.transcript.segments;
            for (index, segment) in segments.iter().enumerate() {
                let seg_start = segment.start_ms.unwrap_or(0) as f64 / 1000.0;
                let seg_end = segment.end_ms.or(segment.start_ms).unwrap_or(0) as f64 / 1000.0;
                if start.is_none() {
                    start = Some(seg_start);
                }
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&segment.text);
                end = seg_end;
                let last = index + 1 == segments.len();
                if text.chars().count() >= CHUNK_CHARS || last {
                    rowid += 1;
                    conn.execute(
                        "INSERT INTO b0(rowid, text) VALUES (?1, ?2)",
                        params![rowid, text],
                    )
                    .map_err(|e| e.to_string())?;
                    spans.insert(rowid, (name.clone(), start.unwrap_or(0.0), end));
                    text.clear();
                    start = None;
                }
            }
        }
        Ok(Self { conn, spans })
    }

    fn run(&self, expression: &str, limit: usize) -> Vec<i64> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT rowid FROM b0 WHERE b0 MATCH ?1 ORDER BY bm25(b0) LIMIT ?2")
        else {
            return Vec::new();
        };
        let rows = stmt.query_map(params![expression, limit as i64], |row| {
            row.get::<_, i64>(0)
        });
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn answer(&self, question: &Question) -> Answer {
        let cleaned: String = question
            .query
            .chars()
            .map(|c| {
                if c == '"' || c == '«' || c == '»' {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        // Trigram FTS cannot match terms shorter than three characters ("AI", "EQ").
        let terms: Vec<String> = cleaned
            .split_whitespace()
            .filter(|t| t.chars().count() >= 3)
            .map(|t| format!("\"{t}\""))
            .collect();
        let limit = (TOP_K * 10).max(50);
        let mut ids = Vec::new();
        if cleaned.trim().chars().count() >= 3 {
            ids = self.run(&format!("\"{}\"", cleaned.trim()), limit);
        }
        if ids.is_empty() && !terms.is_empty() {
            ids = self.run(&terms.join(" AND "), limit);
        }
        if ids.is_empty() && !terms.is_empty() {
            ids = self.run(&terms.join(" OR "), limit);
        }
        let mut per_file: HashMap<String, usize> = HashMap::new();
        let mut hits = Vec::new();
        for id in ids {
            let Some((file, start, end)) = self.spans.get(&id) else {
                continue;
            };
            let count = per_file.entry(file.clone()).or_insert(0);
            if *count >= 2 {
                continue;
            }
            *count += 1;
            hits.push(ScoredHit {
                file: file.clone(),
                start_s: *start,
                end_s: *end,
            });
            if hits.len() >= TOP_K {
                break;
            }
        }
        // No floor: the baseline only "refuses" when nothing matched.
        Answer {
            refused: hits.is_empty(),
            hits,
            dup5: false,
        }
    }
}
