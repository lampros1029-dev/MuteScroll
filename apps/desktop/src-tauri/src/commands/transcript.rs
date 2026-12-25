//! Transcripts: list, details, read (whole or a range), retitle and delete. Text is verbatim.
//! Errors follow the language setting (see `library::localized`).

use msd_types::api::{ReadRange, Segment, Transcript, TranscriptText};

use crate::commands::library::localized;
use crate::setup::engine;

fn busy() -> String {
    "The library is busy. Try again.".to_string()
}

fn required(id: Option<String>) -> Result<String, String> {
    id.map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "Choose a transcript first.".to_string())
}

/// Transcripts of one library (id or name), or all of them, ordered by title.
#[tauri::command(async)]
pub fn transcript_list(library: Option<String>) -> Result<Vec<Transcript>, String> {
    localized((|| {
        engine()
            .lock()
            .map_err(|_| busy())?
            .transcripts(library.as_deref())
    })())
}

#[tauri::command(async)]
pub fn transcript_get(id: Option<String>) -> Result<Transcript, String> {
    localized((|| {
        let id = required(id)?;
        engine()
            .lock()
            .map_err(|_| busy())?
            .transcript(&id)?
            .ok_or_else(|| "This transcript is no longer in your library.".to_string())
    })())
}

/// Set the title (an empty title restores the one from the file).
#[tauri::command(async)]
pub fn transcript_update_meta(
    id: Option<String>,
    title: Option<String>,
) -> Result<Transcript, String> {
    localized((|| {
        let id = required(id)?;
        let title = title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        engine()
            .lock()
            .map_err(|_| busy())?
            .set_transcript_title(&id, title.as_deref())
    })())
}

/// Segments for the reader. Optional range: `from_ms`/`to_ms` or `from_idx`/`to_idx`.
#[tauri::command(async, rename_all = "snake_case")]
pub fn transcript_read(
    id: Option<String>,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
    from_idx: Option<u32>,
    to_idx: Option<u32>,
) -> Result<Vec<Segment>, String> {
    localized((|| {
        let id = required(id)?;
        let range = ReadRange {
            from_ms,
            to_ms,
            from_idx,
            to_idx,
            max_chars: None,
        };
        let text: TranscriptText = engine()
            .lock()
            .map_err(|_| busy())?
            .read_transcript_range(&id, &range)?;
        Ok(text.segments)
    })())
}

/// Delete from every index, the vectors and the source copy. Returns false for unknown ids.
#[tauri::command(async)]
pub fn transcript_delete(id: Option<String>) -> Result<bool, String> {
    localized((|| {
        let id = required(id)?;
        engine().lock().map_err(|_| busy())?.delete_transcript(&id)
    })())
}
