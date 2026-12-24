//! Repair actions. Everything stays on this PC.
//!
//! - `repair_verify`: re-hash every downloaded component against its pinned SHA-256 (damaged
//!   files are removed so Components can download them again) and check that Windows lets the
//!   answer engine run (`llama-server --version` within 5 s).
//! - `repair_rebuild_index`: rebuild the search index from the canonical transcript copies.
//! - `repair_restore_backup`: restore a backup file, or the newest one found.
//! - `repair_reset_settings`: default settings, keeping the models folder and backup choices.
//! - `repair_safe_mode`: restart the answer engine on the CPU only (no GPU, no autoload).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use msd_components::RUNTIME_ID;
use msd_types::paths;

use crate::commands::components::{manager, restart_runtime};
use crate::setup::{
    current_settings, data_root, engine, persist_settings, reload_settings, AppSettings,
};

#[tauri::command(async)]
pub fn repair_verify() -> Result<bool, String> {
    let components = manager();
    let failed = components.verify_all();
    if !failed.is_empty() {
        let names: Vec<String> = failed
            .iter()
            .filter_map(|id| components.get(id).ok().and_then(|row| row.name))
            .collect();
        return Err(format!(
            "These files were damaged and were removed: {}. Download them again under Components.",
            names.join(", ")
        ));
    }
    if let Some(exe) = components.ready_path(RUNTIME_ID) {
        runtime_runs(&exe)?;
    }
    Ok(true)
}

/// Quick self-test (plan 7.7): the runtime starts and exits 0 within 5 s. Catches Smart App
/// Control or antivirus blocks, a missing DLL (0xC0000135) and access denied (0xC0000022).
pub fn runtime_runs(exe: &Path) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(msd_runtime::job::creation_flags(false));
    }
    let blocked = "Windows blocked the answer engine. Search and assistants keep working.";
    let mut child = cmd.spawn().map_err(|e| match e.raw_os_error() {
        Some(2) | Some(3) => {
            "The answer engine is missing. Download it again under Components.".to_string()
        }
        _ => blocked.to_string(),
    })?;
    let _ = msd_runtime::job::adopt(&child);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(match status.code().map(|c| c as u32) {
                    Some(0xC000_0135) => "The answer engine is missing a Windows component (Microsoft Visual C++ runtime).".to_string(),
                    Some(0xC000_0022) => blocked.to_string(),
                    _ => "The answer engine did not start. Download it again under Components.".to_string(),
                })
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("The answer engine did not answer in time.".to_string());
            }
        }
    }
}

#[tauri::command(async)]
pub fn repair_rebuild_index() -> Result<bool, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "The library is busy. Try again.".to_string())?;
    guard.rebuild_from_sources()?;
    Ok(true)
}

#[tauri::command(async)]
pub fn repair_restore_backup(file: Option<String>) -> Result<bool, String> {
    let file = match file.filter(|f| !f.trim().is_empty()) {
        Some(f) => PathBuf::from(f),
        None => newest_backup().ok_or_else(|| {
            "No backup was found. Create one under Settings → Backup.".to_string()
        })?,
    };
    crate::commands::backup::restore_from(&file)?;
    Ok(true)
}

/// The newest `.zip` in the chosen backup folder or `DATA_ROOT\backups`.
fn newest_backup() -> Option<PathBuf> {
    let settings = current_settings();
    let mut folders = Vec::new();
    if let Some(folder) = settings.backup_folder {
        folders.push(PathBuf::from(folder));
    }
    folders.push(paths::backups_dir(data_root()));
    folders
        .into_iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten())
        .map(|entry| entry.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("zip"))
        .filter_map(|p| {
            let modified = std::fs::metadata(&p).and_then(|m| m.modified()).ok()?;
            Some((modified, p))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, p)| p)
}

#[tauri::command]
pub fn repair_reset_settings() -> Result<bool, String> {
    let current = current_settings();
    let next = AppSettings {
        models_dir: current.models_dir,
        backup_schedule: current.backup_schedule,
        backup_folder: current.backup_folder,
        backup_last_at: current.backup_last_at,
        ..AppSettings::default()
    };
    persist_settings(&next)?;
    reload_settings();
    crate::commands::components::manager().set_net(crate::commands::components::net_config());
    Ok(true)
}

/// Answers on the CPU only from now on (this run): the runtime restarts without the GPU.
#[tauri::command(async)]
pub fn repair_safe_mode() -> Result<bool, String> {
    std::env::set_var(crate::safemode::SAFE_MODE_ENV, "1");
    msd_runtime::shutdown();
    restart_runtime();
    Ok(true)
}
