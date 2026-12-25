//! Libraries and transcripts: create, rename, delete, share flag, membership; list, read, retitle
//! and delete transcripts. A transcript delete removes it from every index, the vector matrix and
//! `sources\`.

use msd_index::chunk::reading_parts;
use msd_index::{LibraryRow, SqliteStore, TranscriptRow, DEFAULT_LIBRARY_ID};
use msd_types::api::{Library, ReadRange, Segment, Transcript, TranscriptText};

use crate::cite_hit::{api_segment, segment_line, total_seconds};
use crate::engine::{sanitize_name, Engine};

pub(crate) fn library_info(row: LibraryRow) -> Library {
    Library {
        id: row.id,
        name: row.name,
        shared: row.shared,
        description: row.description,
        is_default: row.is_default,
        transcript_count: row.transcript_count,
    }
}

pub(crate) fn transcript_from_row(row: TranscriptRow, libraries: Vec<String>) -> Transcript {
    Transcript {
        id: row.id,
        title: row.title,
        language: row.language,
        creator: row.creator,
        duration_s: row.duration_s,
        source_url: row.source_url,
        job_id: row.job_id,
        source_format: row.source_format,
        method: row.method,
        status: row.status,
        segment_count: row.segment_count,
        chunk_count: row.chunk_count,
        added_at: row.added_at,
        libraries,
        injection_flag: row.injection_flag,
    }
}

pub(crate) fn transcript_info(store: &SqliteStore, id: &str) -> Result<Option<Transcript>, String> {
    let Some(row) = store.transcript_row(id)? else {
        return Ok(None);
    };
    let libraries = store.libraries_of(id)?;
    Ok(Some(transcript_from_row(row, libraries)))
}

impl Engine {
    // ------------------------------------------------------------ libraries

    /// "All transcripts" first, then user libraries by name.
    pub fn list_libraries(&self) -> Result<Vec<Library>, String> {
        Ok(self
            .store()?
            .list_libraries()?
            .into_iter()
            .map(library_info)
            .collect())
    }

    pub fn create_library(
        &self,
        name: &str,
        description: Option<&str>,
        shared: bool,
    ) -> Result<Library, String> {
        Ok(library_info(self.store()?.create_library(
            name,
            description,
            shared,
        )?))
    }

    pub fn rename_library(&self, id: &str, name: &str) -> Result<Library, String> {
        Ok(library_info(self.store()?.rename_library(id, name)?))
    }

    /// Share flag (assistant access). On "All transcripts" it is the master switch.
    pub fn set_library_shared(&self, id: &str, shared: bool) -> Result<Library, String> {
        Ok(library_info(self.store()?.set_library_shared(id, shared)?))
    }

    /// Delete a user library. With `delete_transcripts`, transcripts that belong to no other user
    /// library are deleted too; otherwise they stay in "All transcripts". Returns deleted ids.
    pub fn delete_library(
        &self,
        id: &str,
        delete_transcripts: bool,
    ) -> Result<Vec<String>, String> {
        let ids_with_chunks: Vec<(String, Vec<i64>)> = {
            let store = self.store()?;
            if !delete_transcripts {
                Vec::new()
            } else {
                store
                    .list_rows(Some(id))?
                    .into_iter()
                    .map(|row| {
                        let chunks = store.chunk_ids_of(&row.id).unwrap_or_default();
                        (row.id, chunks)
                    })
                    .collect()
            }
        };
        let deleted = self.store()?.delete_library(id, delete_transcripts)?;
        for (transcript, chunks) in ids_with_chunks {
            if deleted.contains(&transcript) {
                self.shared.forget_chunks(&chunks);
                self.remove_source(&transcript);
            }
        }
        self.shared.refresh_chunk_total();
        if !deleted.is_empty() {
            self.invalidate_query_cache();
        }
        Ok(deleted)
    }

    pub fn add_to_library(&self, library_id: &str, transcript_id: &str) -> Result<bool, String> {
        self.store()?.add_to_library(library_id, transcript_id)
    }

    pub fn remove_from_library(
        &self,
        library_id: &str,
        transcript_id: &str,
    ) -> Result<bool, String> {
        self.store()?.remove_from_library(library_id, transcript_id)
    }

    // ------------------------------------------------------------ transcripts

    /// Transcripts of one library (id or name), or all of them, with full details.
    pub fn transcripts(&self, library: Option<&str>) -> Result<Vec<Transcript>, String> {
        let store = self.store()?;
        let library_id = match library.map(str::trim).filter(|v| !v.is_empty()) {
            None => None,
            Some(wanted) => match store.resolve_library(wanted)? {
                Some(lib) if lib.id == DEFAULT_LIBRARY_ID => None,
                Some(lib) => Some(lib.id),
                None => {
                    let names: Vec<String> = store
                        .list_libraries()?
                        .into_iter()
                        .map(|lib| sanitize_name(&lib.name))
                        .take(20)
                        .collect();
                    return Err(format!(
                        "Unknown library \"{}\". Available: {}.",
                        sanitize_name(wanted),
                        names.join(", ")
                    ));
                }
            },
        };
        let rows = store.list_rows(library_id.as_deref())?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let libraries = store.libraries_of(&row.id)?;
            out.push(transcript_from_row(row, libraries));
        }
        Ok(out)
    }

    /// Transcripts an assistant may read (shared libraries only).
    pub fn list_shared_transcripts(&self) -> Result<Vec<Transcript>, String> {
        let shared: std::collections::HashSet<String> =
            self.store()?.shared_transcript_ids()?.into_iter().collect();
        Ok(self
            .transcripts(None)?
            .into_iter()
            .filter(|t| shared.contains(&t.id))
            .collect())
    }

    pub fn transcript(&self, id: &str) -> Result<Option<Transcript>, String> {
        let store = self.store()?;
        transcript_info(&store, id)
    }

    /// Every segment of a transcript in order, with over-long ones (a transcript pasted as one
    /// paragraph) in parts of about `part_chars` characters that share the segment's `idx`.
    /// `None` when the transcript does not exist.
    pub fn reading_segments(
        &self,
        id: &str,
        part_chars: usize,
    ) -> Result<Option<Vec<Segment>>, String> {
        let store = self.store()?;
        let Some(transcript) = transcript_info(&store, id)? else {
            return Ok(None);
        };
        let segments = store.segments_range(id, None)?;
        let total = total_seconds(
            transcript.duration_s,
            segments.iter().rev().find_map(|s| s.end_ms.or(s.start_ms)),
        );
        Ok(Some(
            segments
                .iter()
                .flat_map(|s| reading_parts(s, transcript.language.as_deref(), part_chars))
                .map(|part| api_segment(&part, total))
                .collect(),
        ))
    }

    /// Read a transcript (whole, by time, or by segment index), as verbatim lines.
    /// `max_chars` stops early and reports where to continue.
    pub fn read_transcript_range(
        &self,
        id: &str,
        range: &ReadRange,
    ) -> Result<TranscriptText, String> {
        let store = self.store()?;
        let transcript = transcript_info(&store, id)?
            .ok_or_else(|| format!("Unknown transcript \"{}\".", sanitize_name(id)))?;
        let mut segments = match (range.from_ms, range.to_ms) {
            (None, None) => store.segments_range(
                id,
                Some((
                    range.from_idx.unwrap_or(0),
                    range.to_idx.unwrap_or(u32::MAX),
                )),
            )?,
            (from, to) => store
                .segments_in_time(id, from.unwrap_or(0), to.unwrap_or(u64::MAX / 2))?
                .into_iter()
                .filter(|s| {
                    range.from_idx.map(|i| s.idx >= i).unwrap_or(true)
                        && range.to_idx.map(|i| s.idx <= i).unwrap_or(true)
                })
                .collect(),
        };
        let total = total_seconds(
            transcript.duration_s,
            segments.iter().rev().find_map(|s| s.end_ms.or(s.start_ms)),
        );
        let mut text = String::new();
        let mut truncated = false;
        let mut next_idx = None;
        let mut kept: Vec<Segment> = Vec::with_capacity(segments.len());
        let limit = range.max_chars.map(|v| v as usize);
        for segment in segments.drain(..) {
            let line = segment_line(&segment, total);
            if let Some(limit) = limit {
                let projected = text.chars().count() + line.chars().count() + 1;
                if projected > limit && !kept.is_empty() {
                    truncated = true;
                    next_idx = Some(segment.idx);
                    break;
                }
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&line);
            kept.push(api_segment(&segment, total));
        }
        Ok(TranscriptText {
            transcript,
            segments: kept,
            text,
            truncated,
            next_idx,
        })
    }

    /// Set (or clear with `None`) the user's title; search uses it at once.
    pub fn set_transcript_title(
        &self,
        id: &str,
        title: Option<&str>,
    ) -> Result<Transcript, String> {
        let mut store = self.store()?;
        if let Some(title) = title {
            if title.chars().count() > 200 {
                return Err("Titles can be up to 200 characters.".to_string());
            }
        }
        if !store.set_title_override(id, title)? {
            return Err(format!("Unknown transcript \"{}\".", sanitize_name(id)));
        }
        transcript_info(&store, id)?.ok_or_else(|| "The transcript was not found.".to_string())
    }

    /// Delete one transcript everywhere. Returns false when the id is unknown.
    pub fn delete_transcript(&self, id: &str) -> Result<bool, String> {
        let removed = self.store()?.delete_transcript(id)?;
        let Some(chunks) = removed else {
            return Ok(false);
        };
        self.shared.forget_chunks(&chunks);
        self.shared.refresh_chunk_total();
        self.remove_source(id);
        self.invalidate_query_cache();
        Ok(true)
    }

    /// Older API kept for callers: `(id, title, language)` for every transcript, by title.
    pub fn list_transcripts(&self) -> Vec<(String, String, Option<String>)> {
        self.transcripts(None)
            .unwrap_or_default()
            .into_iter()
            .map(|t| (t.id, t.title, t.language))
            .collect()
    }

    /// Older API kept for callers: every segment of one transcript, verbatim.
    pub fn read_transcript(&self, id: &str) -> Option<Vec<msd_types::CanonicalSegment>> {
        let store = self.store().ok()?;
        store.transcript_row(id).ok().flatten()?;
        store.segments_of(id).ok()
    }
}

/// Older helper kept for callers.
pub fn transcript_count(engine: &Engine) -> usize {
    engine.transcript_count()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::engine::EngineOptions;
    use msd_types::api::SearchQuery;

    fn engine() -> Engine {
        Engine::new_with(EngineOptions {
            embedder: Arc::new(|| None),
            reranker: Arc::new(|| None),
            embed_worker: false,
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn library_lifecycle_and_scoped_search() {
        let engine = engine();
        let a = engine.import_paste("[00:01] Pricing for the founders.", Some("Founders"), None);
        let b = engine.import_paste("[00:01] Pricing for the cooks.", Some("Cooks"), None);
        let a_id = a.transcript.unwrap().id;
        let b_id = b.transcript.unwrap().id;
        let work = engine
            .create_library("Work", Some("Client calls"), true)
            .unwrap();
        assert!(engine.add_to_library(&work.id, &a_id).unwrap());
        assert!(!engine.add_to_library(&work.id, &a_id).unwrap());
        let libs = engine.list_libraries().unwrap();
        assert_eq!(libs.len(), 2);
        assert!(libs[0].is_default);
        assert_eq!(libs[1].transcript_count, 1);
        // Search one library by name (case and accents ignored).
        let scoped = engine
            .search_with(&SearchQuery {
                query: "pricing".into(),
                library: Some("WORK".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(scoped.results.len(), 1);
        assert_eq!(scoped.results[0].transcript_id, a_id);
        // Private library hides its transcripts from assistants.
        engine.set_library_shared(&work.id, false).unwrap();
        let shared = engine
            .search_with(&SearchQuery {
                query: "pricing".into(),
                shared_only: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(shared.results.len(), 1);
        assert_eq!(shared.results[0].transcript_id, b_id);
        assert_eq!(engine.list_shared_transcripts().unwrap().len(), 1);
        let renamed = engine.rename_library(&work.id, "Clients").unwrap();
        assert_eq!(renamed.name, "Clients");
        assert!(engine.remove_from_library(&work.id, &a_id).unwrap());
        assert!(engine
            .remove_from_library(DEFAULT_LIBRARY_ID, &a_id)
            .is_err());
        engine.add_to_library(&work.id, &a_id).unwrap();
        let deleted = engine.delete_library(&work.id, true).unwrap();
        assert_eq!(deleted, vec![a_id.clone()]);
        assert_eq!(engine.transcript_count(), 1);
        assert!(engine.search("founders").results.is_empty());
        assert!(engine
            .transcripts(Some("Clients"))
            .unwrap_err()
            .contains("Unknown library"));
    }

    #[test]
    fn read_ranges_titles_and_delete() {
        let engine = engine();
        let mut text = String::new();
        for i in 0..20 {
            text.push_str(&format!("[00:{:02}] Line number {i} of the call.\n", i * 2));
        }
        let id = engine
            .import_paste(&text, Some("Call"), None)
            .transcript
            .unwrap()
            .id;
        let all = engine
            .read_transcript_range(&id, &ReadRange::default())
            .unwrap();
        assert_eq!(all.segments.len(), 20);
        assert_eq!(engine.read_transcript(&id).unwrap().len(), 20);
        assert_eq!(engine.list_transcripts()[0].1, "Call");
        assert!(all.text.starts_with("[00:00] Line number 0 of the call."));
        let window = engine
            .read_transcript_range(
                &id,
                &ReadRange {
                    from_ms: Some(10_000),
                    to_ms: Some(20_000),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(window.segments.first().unwrap().start_ms, Some(10_000));
        assert_eq!(window.segments.last().unwrap().start_ms, Some(20_000));
        let capped = engine
            .read_transcript_range(
                &id,
                &ReadRange {
                    max_chars: Some(80),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(capped.truncated);
        assert!(capped.text.chars().count() <= 80);
        let next = capped.next_idx.unwrap();
        let rest = engine
            .read_transcript_range(
                &id,
                &ReadRange {
                    from_idx: Some(next),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(rest.segments[0].idx, next);
        let renamed = engine
            .set_transcript_title(&id, Some("Renamed call"))
            .unwrap();
        assert_eq!(renamed.title, "Renamed call");
        assert_eq!(engine.search("renamed").results[0].title, "Renamed call");
        assert!(engine.delete_transcript(&id).unwrap());
        assert!(!engine.delete_transcript(&id).unwrap());
        assert!(engine.search("line").results.is_empty());
        assert!(engine
            .read_transcript_range(&id, &ReadRange::default())
            .is_err());
    }

    #[test]
    fn delete_removes_vectors_and_source_file() {
        let dir = std::env::temp_dir().join(format!("msd-engine-del-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let engine = Engine::open_with(
            &dir,
            EngineOptions {
                embedder: Arc::new(|| None),
                reranker: Arc::new(|| None),
                embed_worker: false,
                ..Default::default()
            },
        )
        .unwrap();
        let id = engine
            .import_paste("[00:01] Kept words.", Some("Doomed"), None)
            .transcript
            .unwrap()
            .id;
        let source = dir.join("sources").join(format!("{id}.json"));
        assert!(source.is_file());
        assert!(engine.delete_transcript(&id).unwrap());
        assert!(!source.exists());
        assert_eq!(engine.stats().chunks, 0);
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }
}
