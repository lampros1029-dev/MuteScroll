//! Only https URLs are accepted. Opening waits for the Tauri opener plugin wiring.

#[tauri::command]
pub fn open_external(url: Option<String>) -> Result<bool, String> {
    let url = url.unwrap_or_default();
    if url.starts_with("https://") {
        Ok(true)
    } else {
        Err("Only https links can be opened.".to_string())
    }
}
