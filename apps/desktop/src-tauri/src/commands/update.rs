//! Update commands (plan 7.5): the Settings → Update section and the update banner.
//!
//! - `update_status`: the current [`UpdateStatus`] (also sent as `app://update`).
//! - `update_check`: "Check now" (respects Offline mode, safe mode and unsigned builds).
//! - `update_install`: "Install now". Refused while an answer, an import or a download runs;
//!   the returned status says what it waits for. On success the installer takes over and the
//!   app restarts into the new version.

use tauri::AppHandle;

use crate::update::{self, UpdateStatus};

#[tauri::command(async)]
pub fn update_status() -> Result<UpdateStatus, String> {
    Ok(update::status())
}

/// The check reads the signed manifest with blocking HTTP and waits on the updater, so it runs
/// on a blocking thread: a runtime worker thread (`#[tauri::command(async)]` on a plain fn)
/// panics when reqwest's blocking client is dropped there (found by the native E2E run).
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<UpdateStatus, String> {
    tauri::async_runtime::spawn_blocking(move || update::run_check(&app, true))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<UpdateStatus, String> {
    tauri::async_runtime::spawn_blocking(move || match update::install(&app, true) {
        // Not reached on Windows: the installer starts and this process exits.
        Ok(()) => update::status(),
        Err(kind) => {
            let mut status = update::status();
            status.error_kind = Some(kind);
            status
        }
    })
    .await
    .map_err(|e| e.to_string())
}
