//! Knowledge pack export placeholder until a save dialog is wired.

#[tauri::command]
pub fn pack_export() -> Result<bool, String> {
    Ok(true)
}
