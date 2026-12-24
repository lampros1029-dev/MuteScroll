//! "Back up my libraries" and "Restore from backup". Backups stay on this PC (or the drive the
//! user picks); models are excluded. OneDrive and network folders are refused.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use msd_engine::backup::{
    backup_due, create_backup, prune_scheduled, restore_backup, scheduled_backup_name,
    BackupSchedule,
};
use msd_types::api::{BackupOutcome, BackupScheduleState, RestoreOutcome};
use msd_types::paths;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use crate::headless;
use crate::setup::{
    current_settings, data_root, engine, persist_settings, reload_settings, settings, MAIN_WINDOW,
};

/// Scheduled backups kept in the chosen folder.
const KEEP_SCHEDULED: usize = 5;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Refuse OneDrive, cloud-synced and network folders.
pub fn check_folder(folder: &Path) -> Result<(), String> {
    match msd_diag::location_problem(folder) {
        Some(problem) => Err(if current_settings().language == "el" {
            problem.message_el().to_string()
        } else {
            problem.message().to_string()
        }),
        None => Ok(()),
    }
}

/// `MuteScroll Desktop backup YYYY-MM-DD.zip`, or `... (2).zip` when that name is taken.
pub fn backup_file_in(folder: &Path, date: &str) -> PathBuf {
    let first = folder.join(scheduled_backup_name(date));
    if !first.exists() {
        return first;
    }
    let stem = scheduled_backup_name(date)
        .trim_end_matches(".zip")
        .to_string();
    let mut n = 2;
    loop {
        let candidate = folder.join(format!("{stem} ({n}).zip"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

fn pick_folder(app: &AppHandle, title: &str) -> Option<PathBuf> {
    let mut dialog = app.dialog().file().set_title(title);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    dialog.blocking_pick_folder()?.into_path().ok()
}

/// Write a backup into `folder` and remember when.
pub fn backup_into(folder: &Path) -> Result<BackupOutcome, String> {
    check_folder(folder)?;
    std::fs::create_dir_all(folder).map_err(|err| err.to_string())?;
    let _busy = headless::begin("backup");
    let dest = backup_file_in(folder, &msd_diag::system::today_iso());
    let summary = {
        let guard = engine()
            .lock()
            .map_err(|_| "The library is busy. Try again.".to_string())?;
        create_backup(&guard, &dest)?
    };
    if let Ok(mut guard) = settings().lock() {
        guard.backup_last_at = Some(now_ms());
        let _ = persist_settings(&guard);
    }
    tracing::info!(
        transcripts = summary.transcripts,
        bytes = summary.bytes,
        "backup written"
    );
    Ok(BackupOutcome {
        cancelled: false,
        path: Some(summary.path.to_string_lossy().into_owned()),
        transcripts: summary.transcripts,
        bytes: summary.bytes,
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn backup_create(app: AppHandle, folder: Option<String>) -> Result<BackupOutcome, String> {
    let folder = match folder {
        Some(folder) => PathBuf::from(folder),
        None => {
            let title = if current_settings().language == "el" {
                "Πού να αποθηκευτεί το αντίγραφο ασφαλείας;"
            } else {
                "Where should the backup go?"
            };
            match pick_folder(&app, title) {
                Some(folder) => folder,
                None => {
                    return Ok(BackupOutcome {
                        cancelled: true,
                        ..BackupOutcome::default()
                    })
                }
            }
        }
    };
    backup_into(&folder)
}

/// Restore `file` into the open library. The engine lock is held for the whole restore, so no
/// command writes in between; other connections (the warm-up reader, the app's catalog
/// connection, the assistant pipe) are waited for while they hold a lock
/// (`msd_engine::backup::BusyRetry`). No database file is replaced.
pub fn restore_from(file: &Path) -> Result<RestoreOutcome, String> {
    if let Some(parent) = file.parent() {
        check_folder(parent)?;
    }
    if !file.is_file() {
        return Err("That backup file was not found.".to_string());
    }
    let _busy = headless::begin("backup");
    let previous_dir = paths::backups_dir(data_root()).join("db");
    let summary = {
        let guard = engine()
            .lock()
            .map_err(|_| "The library is busy. Try again.".to_string())?;
        restore_backup(&guard, file, &previous_dir)?
    };
    if summary.catalog_restored {
        reload_settings();
    }
    tracing::info!(
        transcripts = summary.transcripts,
        imported = summary.imported,
        failed = summary.failed.len(),
        titles = summary.titles,
        "backup restored"
    );
    Ok(RestoreOutcome {
        cancelled: false,
        transcripts: summary.transcripts,
        imported: summary.imported,
        failed: summary.failed,
        catalog_restored: summary.catalog_restored,
        libraries: summary.libraries,
        titles: summary.titles,
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn backup_restore(app: AppHandle, file: Option<String>) -> Result<RestoreOutcome, String> {
    let file = match file {
        Some(file) => PathBuf::from(file),
        None => {
            let el = current_settings().language == "el";
            let mut dialog = app
                .dialog()
                .file()
                .set_title(if el {
                    "Διάλεξε ένα αντίγραφο ασφαλείας του MuteScroll Desktop"
                } else {
                    "Choose a MuteScroll Desktop backup"
                })
                .add_filter(
                    if el {
                        "Αντίγραφο ασφαλείας"
                    } else {
                        "MuteScroll Desktop backup"
                    },
                    &["zip"],
                );
            if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                dialog = dialog.set_parent(&window);
            }
            match dialog
                .blocking_pick_file()
                .and_then(|path| path.into_path().ok())
            {
                Some(path) => path,
                None => {
                    return Ok(RestoreOutcome {
                        cancelled: true,
                        ..RestoreOutcome::default()
                    })
                }
            }
        }
    };
    restore_from(&file)
}

/// Save the schedule. Turning it on without a folder asks for one.
pub fn set_schedule(
    schedule: &str,
    folder: Option<PathBuf>,
) -> Result<BackupScheduleState, String> {
    let parsed = BackupSchedule::parse(schedule)
        .ok_or_else(|| "Choose Off, Weekly or Monthly.".to_string())?;
    let folder = folder
        .map(|f| f.to_string_lossy().into_owned())
        .or_else(|| current_settings().backup_folder);
    if parsed != BackupSchedule::Off {
        let chosen = folder
            .as_deref()
            .ok_or_else(|| "Choose a folder for scheduled backups.".to_string())?;
        check_folder(Path::new(chosen))?;
    }
    let mut guard = settings()
        .lock()
        .map_err(|_| "Settings are busy. Try again.".to_string())?;
    let mut next = guard.clone();
    next.backup_schedule = parsed.as_str().to_string();
    next.backup_folder = folder;
    persist_settings(&next)?;
    *guard = next;
    Ok(BackupScheduleState {
        schedule: guard.backup_schedule.clone(),
        folder: guard.backup_folder.clone(),
        last_at: guard.backup_last_at,
        cancelled: false,
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn backup_set_schedule(
    app: AppHandle,
    schedule: Option<String>,
    folder: Option<String>,
) -> Result<BackupScheduleState, String> {
    let schedule = schedule.unwrap_or_else(|| "weekly".to_string());
    let mut folder = folder.map(PathBuf::from);
    let needs_folder =
        schedule != "off" && folder.is_none() && current_settings().backup_folder.is_none();
    if needs_folder {
        let title = if current_settings().language == "el" {
            "Πού να αποθηκεύονται τα αντίγραφα ασφαλείας;"
        } else {
            "Where should scheduled backups go?"
        };
        match pick_folder(&app, title) {
            Some(picked) => folder = Some(picked),
            None => {
                let current = current_settings();
                return Ok(BackupScheduleState {
                    schedule: current.backup_schedule,
                    folder: current.backup_folder,
                    last_at: current.backup_last_at,
                    cancelled: true,
                });
            }
        }
    }
    set_schedule(&schedule, folder)
}

/// Called hourly by the scheduler thread in `setup.rs`.
pub fn run_scheduled_if_due() {
    let current = current_settings();
    let Some(schedule) = BackupSchedule::parse(&current.backup_schedule) else {
        return;
    };
    if !backup_due(schedule, current.backup_last_at, now_ms()) {
        return;
    }
    let Some(folder) = current.backup_folder.map(PathBuf::from) else {
        return;
    };
    match backup_into(&folder) {
        Ok(_) => {
            let removed = prune_scheduled(&folder, KEEP_SCHEDULED);
            tracing::info!(removed, "scheduled backup done");
        }
        Err(err) => tracing::warn!("scheduled backup skipped: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_names_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("msd-backup-names-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = backup_file_in(&dir, "2026-12-23");
        assert!(first.ends_with("MuteScroll Desktop backup 2026-12-23.zip"));
        std::fs::write(&first, b"x").unwrap();
        let second = backup_file_in(&dir, "2026-12-23");
        assert!(second.ends_with("MuteScroll Desktop backup 2026-12-23 (2).zip"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn refuses_network_and_onedrive_folders() {
        assert!(check_folder(Path::new(r"\\nas\backups"))
            .unwrap_err()
            .contains("network"));
        assert!(check_folder(Path::new(r"C:\Users\x\OneDrive\b"))
            .unwrap_err()
            .contains("OneDrive"));
        assert!(check_folder(Path::new(r"D:\msd-tmp\shell")).is_ok());
    }
}
