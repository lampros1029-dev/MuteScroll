//! Keyword search over the in-memory engine.

use msd_types::api::SearchResponse;

use crate::setup::engine;

#[tauri::command]
pub fn search_query(query: String) -> Result<SearchResponse, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "Search is busy. Try again.".to_string())?;
    Ok(guard.search(&query))
}
