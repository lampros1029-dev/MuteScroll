//! Component rows for the starter UI. Network fetch lands later.

use std::sync::{Mutex, OnceLock};

use msd_components::{DownloadJob, DownloadState};
use msd_types::api::ComponentState;

fn status_key(state: DownloadState) -> &'static str {
    match state {
        DownloadState::Queued => "queued",
        DownloadState::Downloading => "downloading",
        DownloadState::Verifying => "verifying",
        DownloadState::Ready => "ready",
        DownloadState::Paused => "paused",
        DownloadState::WaitingForInternet => "waiting",
        DownloadState::Failed => "failed",
    }
}

fn to_state(job: &DownloadJob) -> ComponentState {
    ComponentState {
        id: job.id.clone(),
        status: status_key(job.state).to_string(),
        progress: job.progress_pct(),
        received: Some(job.received),
        total: Some(job.total),
    }
}

fn search_row() -> ComponentState {
    ComponentState {
        id: "search".into(),
        status: "ready".into(),
        progress: Some(100),
        received: Some(1),
        total: Some(1),
    }
}

fn jobs() -> &'static Mutex<Vec<DownloadJob>> {
    static JOBS: OnceLock<Mutex<Vec<DownloadJob>>> = OnceLock::new();
    JOBS.get_or_init(|| {
        Mutex::new(vec![
            DownloadJob::queued("embed", 100),
            DownloadJob::queued("answers", 100),
        ])
    })
}

fn with_job<F>(id: Option<String>, mutate: F) -> Result<ComponentState, String>
where
    F: FnOnce(&mut DownloadJob),
{
    let id = id.unwrap_or_else(|| "answers".into());
    if id == "search" {
        return Ok(search_row());
    }
    let mut guard = jobs()
        .lock()
        .map_err(|_| "Components are busy. Try again.".to_string())?;
    let job = guard
        .iter_mut()
        .find(|item| item.id == id)
        .ok_or_else(|| "That component is not on this PC.".to_string())?;
    mutate(job);
    Ok(to_state(job))
}

#[tauri::command]
pub fn components_list() -> Result<Vec<ComponentState>, String> {
    let guard = jobs()
        .lock()
        .map_err(|_| "Components are busy. Try again.".to_string())?;
    let mut rows = vec![search_row()];
    rows.extend(guard.iter().map(to_state));
    Ok(rows)
}

#[tauri::command]
pub fn components_start(id: Option<String>) -> Result<ComponentState, String> {
    with_job(id, |job| job.start())
}

#[tauri::command]
pub fn components_pause(id: Option<String>) -> Result<ComponentState, String> {
    with_job(id, |job| job.pause())
}

#[tauri::command]
pub fn components_resume(id: Option<String>) -> Result<ComponentState, String> {
    with_job(id, |job| job.resume())
}

#[tauri::command]
pub fn components_cancel(id: Option<String>) -> Result<ComponentState, String> {
    with_job(id, |job| job.cancel())
}

#[tauri::command]
pub fn components_verify(id: Option<String>) -> Result<ComponentState, String> {
    with_job(id, |job| {
        if job.state == DownloadState::Verifying {
            job.finish_verify(true);
        }
    })
}

#[tauri::command]
pub fn components_remove(id: Option<String>) -> Result<ComponentState, String> {
    with_job(id, |job| job.cancel())
}

#[tauri::command]
pub fn components_move(id: Option<String>) -> Result<ComponentState, String> {
    with_job(id, |_| {})
}

#[tauri::command]
pub fn components_import_file(id: Option<String>) -> Result<ComponentState, String> {
    with_job(id, |job| {
        job.start();
        job.add_bytes(job.total);
        job.finish_verify(true);
    })
}
