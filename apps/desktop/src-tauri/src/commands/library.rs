//! Libraries: list, create, rename, delete, share with assistants, and membership.
//! "All transcripts" (`lib_all`) holds every transcript, cannot be deleted, and its share flag is
//! the master switch for assistant access.

use msd_types::api::Library;

use crate::setup::engine;

fn busy() -> String {
    "The library is busy. Try again.".to_string()
}

#[tauri::command(async)]
pub fn library_list() -> Result<Vec<Library>, String> {
    engine().lock().map_err(|_| busy())?.list_libraries()
}

/// New libraries are shared with assistants by default (D13); the first connect asks for consent.
#[tauri::command(async)]
pub fn library_create(
    name: Option<String>,
    description: Option<String>,
    shared: Option<bool>,
) -> Result<Library, String> {
    let name = name.unwrap_or_default();
    engine().lock().map_err(|_| busy())?.create_library(
        &name,
        description.as_deref(),
        shared.unwrap_or(true),
    )
}

#[tauri::command(async)]
pub fn library_rename(id: Option<String>, name: Option<String>) -> Result<Library, String> {
    let id = id.ok_or_else(|| "Choose a library to rename.".to_string())?;
    engine()
        .lock()
        .map_err(|_| busy())?
        .rename_library(&id, &name.unwrap_or_default())
}

/// Delete a user library. Its transcripts stay in "All transcripts" unless `delete_transcripts`
/// is true. Returns the ids of transcripts that were deleted.
#[tauri::command(async, rename_all = "snake_case")]
pub fn library_delete(
    id: Option<String>,
    delete_transcripts: Option<bool>,
) -> Result<Vec<String>, String> {
    let id = id.ok_or_else(|| "Choose a library to delete.".to_string())?;
    engine()
        .lock()
        .map_err(|_| busy())?
        .delete_library(&id, delete_transcripts.unwrap_or(false))
}

#[tauri::command(async)]
pub fn library_set_shared(id: Option<String>, shared: Option<bool>) -> Result<Library, String> {
    let guard = engine().lock().map_err(|_| busy())?;
    let id = id.unwrap_or_else(|| msd_index::DEFAULT_LIBRARY_ID.to_string());
    guard.set_library_shared(&id, shared.unwrap_or(true))
}

/// Add (or with `remove`, take out) transcripts. Returns the library with its new count.
#[tauri::command(async, rename_all = "snake_case")]
pub fn library_add_transcripts(
    id: String,
    transcript_ids: Vec<String>,
    remove: Option<bool>,
) -> Result<Library, String> {
    let guard = engine().lock().map_err(|_| busy())?;
    for transcript in &transcript_ids {
        if remove.unwrap_or(false) {
            guard.remove_from_library(&id, transcript)?;
        } else {
            guard.add_to_library(&id, transcript)?;
        }
    }
    guard
        .list_libraries()?
        .into_iter()
        .find(|library| library.id == id)
        .ok_or_else(|| format!("Unknown library \"{id}\"."))
}
