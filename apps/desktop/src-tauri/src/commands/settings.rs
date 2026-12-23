//! Local settings. Theme and model stay on this PC.

use serde::{Deserialize, Serialize};

use crate::setup::{persist_settings, settings};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub theme: String,
    pub model: String,
}

#[tauri::command]
pub fn settings_get() -> Result<Settings, String> {
    let guard = settings()
        .lock()
        .map_err(|_| "Settings are busy. Try again.".to_string())?;
    Ok(Settings {
        theme: guard.theme.clone(),
        model: guard.model.clone(),
    })
}

#[tauri::command]
pub fn settings_set(theme: Option<String>, model: Option<String>) -> Result<Settings, String> {
    let mut guard = settings()
        .lock()
        .map_err(|_| "Settings are busy. Try again.".to_string())?;
    if let Some(theme) = theme {
        guard.theme = theme;
    }
    if let Some(model) = model {
        guard.model = model;
    }
    persist_settings(&guard.theme, &guard.model);
    Ok(Settings {
        theme: guard.theme.clone(),
        model: guard.model.clone(),
    })
}
