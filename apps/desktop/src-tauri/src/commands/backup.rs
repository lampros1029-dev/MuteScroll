//! Backup stays on this PC. Models are excluded.

use msd_engine::backup::{create_backup, default_backup_path, restore_backup};

use crate::setup::engine;

#[tauri::command]
pub fn backup_create() -> Result<String, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "Backup is busy. Try again.".to_string())?;
    let path = create_backup(&guard, &default_backup_path())?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn backup_restore() -> Result<bool, String> {
    let mut guard = engine()
        .lock()
        .map_err(|_| "Backup is busy. Try again.".to_string())?;
    let path = default_backup_path();
    if !path.is_file() {
        return Err("No backup is on this PC yet.".to_string());
    }
    restore_backup(&mut guard, &path)?;
    Ok(true)
}

#[tauri::command]
pub fn backup_set_schedule() -> Result<bool, String> {
    Ok(true)
}
