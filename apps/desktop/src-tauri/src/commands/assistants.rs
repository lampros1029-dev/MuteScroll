//! Assistants stay off until the user connects one.

#[tauri::command]
pub fn assistants_set_allowed(allowed: Option<bool>) -> Result<bool, String> {
    Ok(allowed.unwrap_or(false))
}

#[tauri::command]
pub fn assistants_decide_client() -> Result<bool, String> {
    Ok(false)
}
