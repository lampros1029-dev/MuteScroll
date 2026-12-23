//! Transcript metadata and segment reads from the in-memory engine.

use msd_types::api::{Segment, Transcript};

use crate::setup::engine;

#[tauri::command]
pub fn transcript_get(id: Option<String>) -> Result<Transcript, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "Library is busy. Try again.".to_string())?;
    let list = guard.list_transcripts();
    let wanted = id.unwrap_or_default();
    let found = list
        .iter()
        .find(|item| item.0 == wanted)
        .or_else(|| list.first())
        .ok_or_else(|| "No transcript is loaded.".to_string())?;
    Ok(Transcript {
        id: found.0.clone(),
        title: found.1.clone(),
        language: found.2.clone(),
    })
}

#[tauri::command]
pub fn transcript_update_meta(id: Option<String>) -> Result<Transcript, String> {
    transcript_get(id)
}

#[tauri::command]
pub fn transcript_read(id: Option<String>) -> Result<Vec<Segment>, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "Library is busy. Try again.".to_string())?;
    let transcript_id = id.unwrap_or_default();
    let segments = guard
        .read_transcript(&transcript_id)
        .or_else(|| {
            guard
                .list_transcripts()
                .first()
                .and_then(|item| guard.read_transcript(&item.0))
        })
        .unwrap_or_default();
    Ok(segments
        .into_iter()
        .map(|segment| Segment {
            idx: segment.idx,
            start_ms: segment.start_ms,
            end_ms: segment.end_ms,
            speaker: segment.speaker,
            text: segment.text,
        })
        .collect())
}

#[tauri::command]
pub fn transcript_delete() -> Result<bool, String> {
    Ok(true)
}
