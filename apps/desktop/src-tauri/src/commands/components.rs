//! Components panel commands: the pinned runtime and model downloads (`msd-components`).
//!
//! Progress is pushed to the UI as the `components://progress` event
//! (`msd_types::api::ComponentProgress`). Every command returns quickly; downloads run on the
//! manager's own thread. While a download runs, the app counts as busy (closing the window
//! hides it to the tray, headless mode does not exit).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use msd_components::{Manager, Manifest, NetConfig, ProxySetting, STARTER_ID};
use msd_types::api::{ComponentProgress, ComponentState};
use msd_types::paths;
use tauri::{AppHandle, Emitter};

use crate::headless::{self, BusyGuard};
use crate::setup::{current_settings, data_root, models_dir_override, persist_settings};

pub const PROGRESS_EVENT: &str = "components://progress";

/// The process-wide manager (also used by `system_probe` and the repair commands).
pub fn manager() -> &'static Arc<Manager> {
    static MANAGER: OnceLock<Arc<Manager>> = OnceLock::new();
    MANAGER.get_or_init(|| {
        let root = data_root();
        let dir = paths::components_dir_in(root, models_dir_override().as_deref());
        Manager::new(Manifest::compiled(), dir, net_config())
    })
}

/// Proxy and offline choices from Settings.
pub fn net_config() -> NetConfig {
    let settings = current_settings();
    let proxy = match settings.proxy_mode.as_str() {
        "none" => ProxySetting::Off,
        "manual" => match settings.proxy_url.filter(|u| !u.trim().is_empty()) {
            Some(url) => ProxySetting::Manual(url.trim().to_string()),
            None => ProxySetting::System,
        },
        _ => ProxySetting::System,
    };
    NetConfig {
        proxy,
        ..NetConfig::default()
    }
}

fn busy_slot() -> &'static Mutex<Option<BusyGuard>> {
    static BUSY: OnceLock<Mutex<Option<BusyGuard>>> = OnceLock::new();
    BUSY.get_or_init(|| Mutex::new(None))
}

/// Connect the manager to this app window once: progress events plus the busy guard.
fn attach(app: &AppHandle) -> &'static Arc<Manager> {
    static ATTACHED: OnceLock<()> = OnceLock::new();
    let manager = manager();
    ATTACHED.get_or_init(|| {
        let app = app.clone();
        manager.set_listener(Some(Arc::new(move |event: &ComponentProgress| {
            let running = matches!(
                event.status.as_str(),
                "downloading" | "verifying" | "queued"
            );
            if let Ok(mut guard) = busy_slot().lock() {
                if running && guard.is_none() {
                    *guard = Some(headless::begin("download"));
                } else if !running && manager_idle() {
                    *guard = None;
                }
            }
            let _ = app.emit(PROGRESS_EVENT, event.clone());
        })));
    });
    manager
}

fn manager_idle() -> bool {
    manager()
        .list()
        .iter()
        .all(|row| !matches!(row.status.as_str(), "downloading" | "verifying" | "queued"))
}

/// The built-in keyword search row: always ready, nothing to download.
fn search_row() -> ComponentState {
    ComponentState {
        id: "search".into(),
        status: "ready".into(),
        progress: Some(100),
        received: Some(1),
        total: Some(1),
        name: Some("Keyword search".into()),
        purpose: Some("Finds exact words in your transcripts. Works right away.".into()),
        role: Some("search".into()),
        version: None,
        model_name: None,
        license: None,
        source_host: None,
        speed_bps: None,
        eta_secs: None,
        error: None,
        folder: None,
    }
}

fn pick(id: Option<String>) -> String {
    id.filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| STARTER_ID.to_string())
}

#[tauri::command]
pub fn components_list(app: AppHandle) -> Result<Vec<ComponentState>, String> {
    let manager = attach(&app);
    let mut rows = vec![search_row()];
    rows.extend(manager.list());
    Ok(rows)
}

/// Start (or queue) one download. Without an id, every component that is not ready is queued
/// (runtime first) and the answer-model row is returned.
#[tauri::command]
pub fn components_start(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let manager = attach(&app);
    manager.set_net(net_config());
    match id.filter(|s| !s.trim().is_empty()) {
        Some(id) if id == "search" => Ok(search_row()),
        Some(id) => manager.start(&id),
        None => {
            manager.start_all();
            manager.get(STARTER_ID)
        }
    }
}

#[tauri::command]
pub fn components_pause(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    attach(&app).pause(&id)
}

#[tauri::command]
pub fn components_resume(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    let manager = attach(&app);
    manager.set_net(net_config());
    manager.resume(&id)
}

#[tauri::command]
pub fn components_cancel(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    attach(&app).cancel(&id)
}

/// Re-hash a downloaded file against its pinned SHA-256 (several seconds per GB).
#[tauri::command(async)]
pub fn components_verify(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    attach(&app).verify(&id)
}

/// Delete a downloaded component (frees its space). The answer engine stops first so Windows
/// releases the files.
#[tauri::command(async)]
pub fn components_remove(app: AppHandle, id: Option<String>) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    let manager = attach(&app);
    msd_runtime::shutdown();
    let result = manager.remove(&id);
    restart_runtime();
    result
}

/// Move every component to `dir` (for example another drive) and remember it in Settings.
/// Without `dir` nothing moves and the row is returned.
#[tauri::command(async)]
pub fn components_move(
    app: AppHandle,
    id: Option<String>,
    dir: Option<String>,
) -> Result<ComponentState, String> {
    let manager = attach(&app);
    let Some(dir) = dir.filter(|d| !d.trim().is_empty()) else {
        return row(manager, pick(id));
    };
    let target = PathBuf::from(dir.trim());
    if !target.is_absolute() {
        return Err("Choose a folder on a drive of this PC.".into());
    }
    msd_runtime::shutdown();
    let moved = manager.move_to(&target);
    if moved.is_ok() {
        let mut next = current_settings();
        next.models_dir = Some(target.display().to_string());
        persist_settings(&next)?;
        crate::setup::reload_settings();
    }
    restart_runtime();
    moved?;
    row(manager, pick(id))
}

/// Use a model or runtime file the user already has. Accepted only if its SHA-256 matches the
/// compiled-in manifest.
#[tauri::command(async)]
pub fn components_import_file(
    app: AppHandle,
    id: Option<String>,
    path: Option<String>,
) -> Result<ComponentState, String> {
    let id = pick(id);
    if id == "search" {
        return Ok(search_row());
    }
    let manager = attach(&app);
    let path = path
        .filter(|p| !p.trim().is_empty())
        .ok_or_else(|| "Choose the file first.".to_string())?;
    manager.import_file(&id, &PathBuf::from(path))
}

fn row(manager: &Arc<Manager>, id: String) -> Result<ComponentState, String> {
    if id == "search" {
        Ok(search_row())
    } else {
        manager.get(&id)
    }
}

/// Start the runtime again with the current components folder (after remove or move).
pub fn restart_runtime() {
    let root = data_root();
    let dir = paths::components_dir_in(root, models_dir_override().as_deref());
    if let Err(err) = msd_runtime::start_models_in(root, &dir) {
        tracing::warn!("model servers not restarted: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_row_is_always_ready() {
        let row = search_row();
        assert_eq!(row.status, "ready");
        assert_eq!(row.progress, Some(100));
        assert_eq!(pick(None), STARTER_ID);
        assert_eq!(pick(Some(" ".into())), STARTER_ID);
        assert_eq!(pick(Some("embed".into())), "embed");
    }
}
