//! Copy cited passages from the latest keyword hits.

use msd_types::api::Citation;

use crate::setup::engine;

#[tauri::command]
pub fn copy_cited(query: Option<String>) -> Result<Citation, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "Copy is busy. Try again.".to_string())?;
    let hits = guard.search_hits(&query.unwrap_or_default(), 1);
    if let Some(hit) = hits.first() {
        Ok(Citation {
            transcript_id: hit.transcript_id.clone(),
            timestamp: hit.timestamp.clone(),
            text: hit.snippet.clone(),
        })
    } else {
        Ok(Citation {
            transcript_id: String::new(),
            timestamp: String::new(),
            text: String::new(),
        })
    }
}
