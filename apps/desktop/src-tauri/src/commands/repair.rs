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

/// English or Greek, following the app's language setting.
fn tr(en: &str, el: &str) -> String {
    if current_settings().language == "el" {
        el.to_string()
    } else {
        en.to_string()
    }
}

#[tauri::command(async)]
pub fn repair_verify() -> Result<bool, String> {
    let components = manager();
    let failed = components.verify_all();
    if !failed.is_empty() {
        let names: Vec<String> = failed
            .iter()
            .filter_map(|id| components.get(id).ok().and_then(|row| row.name))
            .collect();
        return Err(tr(
            "These files were damaged and were removed: {names}. Download them again under Components.",
            "Αυτά τα αρχεία είχαν φθαρεί και αφαιρέθηκαν: {names}. Κατέβασέ τα ξανά από τα Στοιχεία.",
        )
        .replace("{names}", &names.join(", ")));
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
    let blocked = tr(
        "Windows blocked the answer engine. Search and assistants keep working.",
        "Τα Windows μπλόκαραν τη μηχανή απαντήσεων. Η αναζήτηση και οι βοηθοί συνεχίζουν να λειτουργούν.",
    );
    // A missing DLL must come back as an exit code, never as a Windows "System Error" dialog.
    let mut child =
        msd_runtime::job::quiet_spawn(|| cmd.spawn()).map_err(|e| match e.raw_os_error() {
            Some(2) | Some(3) => tr(
                "The answer engine is missing. Download it again under Components.",
                "Η μηχανή απαντήσεων λείπει. Κατέβασέ την ξανά από τα Στοιχεία.",
            ),
            _ => blocked.clone(),
        })?;
    let _ = msd_runtime::job::adopt(&child);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(match status.code().map(|c| c as u32) {
                    Some(0xC000_0135) => tr(
                        "The answer engine is missing a Windows component (the Microsoft Visual C++ runtime). Reinstall MuteScroll Desktop, or install the Microsoft Visual C++ Redistributable (x64).",
                        "Στη μηχανή απαντήσεων λείπει ένα στοιχείο των Windows (το Microsoft Visual C++ runtime). Εγκατάστησε ξανά το MuteScroll Desktop ή εγκατάστησε το Microsoft Visual C++ Redistributable (x64).",
                    ),
                    Some(0xC000_0022) => blocked.clone(),
                    _ => tr(
                        "The answer engine did not start. Download it again under Components.",
                        "Η μηχανή απαντήσεων δεν ξεκίνησε. Κατέβασέ την ξανά από τα Στοιχεία.",
                    ),
                })
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(tr(
                    "The answer engine did not answer in time.",
                    "Η μηχανή απαντήσεων δεν απάντησε εγκαίρως.",
                ));
            }
        }
    }
}

#[tauri::command(async)]
pub fn repair_rebuild_index() -> Result<bool, String> {
    let guard = engine().lock().map_err(|_| {
        tr(
            "The library is busy. Try again.",
            "Η βιβλιοθήκη είναι απασχολημένη. Δοκίμασε ξανά.",
        )
    })?;
    guard.rebuild_from_sources()?;
    Ok(true)
}

#[tauri::command(async)]
pub fn repair_restore_backup(file: Option<String>) -> Result<bool, String> {
    let file = match file.filter(|f| !f.trim().is_empty()) {
        Some(f) => PathBuf::from(f),
        None => newest_backup().ok_or_else(no_backup_text)?,
    };
    crate::commands::backup::restore_from(&file)?;
    Ok(true)
}

/// Backups are made on the Libraries screen ("Back up my libraries"); Settings has no Backup
/// section.
pub fn no_backup_text() -> String {
    tr(
        "No backup was found. Make one in Libraries with \"Back up my libraries\".",
        "Δεν βρέθηκε αντίγραφο ασφαλείας. Φτιάξε ένα από τις Βιβλιοθήκες με «Αντίγραφο ασφαλείας των βιβλιοθηκών μου».",
    )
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
        // Resetting settings does not bring the first-run walkthrough back.
        onboarded: current.onboarded,
        onboarding_step: current.onboarding_step,
        ..AppSettings::default()
    };
    persist_settings(&next)?;
    reload_settings();
    crate::commands::components::manager().set_net(crate::commands::components::net_config());
    if let Some(app) = crate::setup::app_handle() {
        crate::setup::apply_window_theme(app, &next.theme);
    }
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
