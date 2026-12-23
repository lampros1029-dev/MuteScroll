//! Repair actions stay on this PC.

#[tauri::command]
pub fn repair_verify() -> Result<bool, String> {
    Ok(true)
}

#[tauri::command]
pub fn repair_rebuild_index() -> Result<bool, String> {
    Ok(true)
}

#[tauri::command]
pub fn repair_restore_backup() -> Result<bool, String> {
    Ok(true)
}

#[tauri::command]
pub fn repair_reset_settings() -> Result<bool, String> {
    Ok(true)
}

#[tauri::command]
pub fn repair_safe_mode() -> Result<bool, String> {
    Ok(true)
}
