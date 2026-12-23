//! One default library covering transcripts on this PC.

use msd_types::api::Library;

#[tauri::command]
pub fn library_list() -> Result<Vec<Library>, String> {
    Ok(vec![Library {
        id: "lib-all".to_string(),
        name: "All transcripts".to_string(),
        shared: true,
    }])
}

#[tauri::command]
pub fn library_create(name: Option<String>) -> Result<Library, String> {
    Ok(Library {
        id: "lib-all".to_string(),
        name: name.unwrap_or_else(|| "All transcripts".to_string()),
        shared: true,
    })
}

#[tauri::command]
pub fn library_rename(name: Option<String>) -> Result<Library, String> {
    library_create(name)
}

#[tauri::command]
pub fn library_delete() -> Result<Library, String> {
    library_create(None)
}

#[tauri::command]
pub fn library_set_shared(shared: Option<bool>) -> Result<Library, String> {
    Ok(Library {
        id: "lib-all".to_string(),
        name: "All transcripts".to_string(),
        shared: shared.unwrap_or(true),
    })
}
