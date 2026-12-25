//! Repair actions. Everything stays on this PC.
//!
//! - `repair_verify`: re-hash every downloaded component against its pinned SHA-256 (damaged
//!   files are removed so Components can download them again) and check that Windows lets the
//!   answer engine run (`llama-server --version` within 5 s).
//! - `repair_rebuild_index`: rebuild the search index from the canonical transcript copies.
//! - `repair_restore_backup`: restore a backup file, or the newest one found.
//! - `repair_reset_settings`: default settings, keeping the models folder and backup choices.
//! - `repair_safe_mode`: restart the answer engine on the CPU only (no GPU, no autoload).
//! - `repair_remove_models`: delete the downloaded models (search keeps working; the answer
//!   engine itself stays).
//! - `repair_move_data`: move the whole data folder to another local folder (it happens at the
//!   next start, before any database opens; see `datamove.rs`).
//! - `repair_reinstall_previous`: run the previous version's installer the updater kept, with
//!   the catalog as it was before the update; without one, open the releases page.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use msd_components::RUNTIME_ID;
use msd_types::paths;

use crate::commands::components::{manager, restart_runtime};
use crate::setup::{change_saved_settings, current_settings, data_root, engine, AppSettings};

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

#[tauri::command(async)]
pub fn repair_reset_settings() -> Result<bool, String> {
    let next = change_saved_settings(|current| {
        let current = current.clone();
        Ok(AppSettings {
            models_dir: current.models_dir,
            backup_schedule: current.backup_schedule,
            backup_folder: current.backup_folder,
            backup_last_at: current.backup_last_at,
            // Resetting settings does not bring the first-run walkthrough back.
            onboarded: current.onboarded,
            onboarding_step: current.onboarding_step,
            ..AppSettings::default()
        })
    })?;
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

/// Outcome of the newer Repair actions. `kind` is a stable id the UI turns into English or Greek.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct RepairOutcome {
    pub ok: bool,
    /// The user closed the folder picker.
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub kind: Option<String>,
    /// The moved-to folder, or the reinstalled version. For Remove models: the removed roles
    /// joined with commas (as in `roles`).
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub bytes: Option<u64>,
    /// Remove models: the roles removed (`embed`, `chat`, `rerank`). Kinds, not the manifest's
    /// English names, cross the IPC: the UI names them in its own language (UX3-06).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
}

/// The role kind the UI names (`roleEmbed`, `roleChat`, `roleRerank`).
fn role_kind(role: msd_components::Role) -> &'static str {
    match role {
        msd_components::Role::Runtime => "runtime",
        msd_components::Role::Embed => "embed",
        msd_components::Role::Chat => "chat",
        msd_components::Role::Rerank => "rerank",
    }
}

impl RepairOutcome {
    fn refused(kind: &str) -> Self {
        debug_assert!(REPAIR_KINDS.contains(&kind), "{kind} is listed for the UI");
        Self {
            ok: false,
            kind: Some(kind.to_string()),
            ..Self::default()
        }
    }
}

/// Every `kind` the Repair actions return (the UI has English and Greek text for each).
pub const REPAIR_KINDS: &[&str] = &[
    "busy_answer",
    "busy_download",
    "busy_import",
    "nothing_to_remove",
    "not_local",
    "nested",
    "not_empty",
    "not_owner",
    "disk_full",
    "io",
    "dev_override",
    "restarting",
    "opened_releases",
    "installer_failed",
];

/// Work that must finish before a Repair action changes files: an answer, a download, an import.
fn repair_blocker() -> Option<&'static str> {
    blocker_for(&crate::headless::running_kinds())
}

fn blocker_for(kinds: &[&str]) -> Option<&'static str> {
    if kinds.iter().any(|k| matches!(*k, "answer" | "summary")) {
        Some("busy_answer")
    } else if kinds.contains(&"download") {
        Some("busy_download")
    } else if kinds.contains(&"import") {
        Some("busy_import")
    } else {
        None
    }
}

/// "Remove models": stop the answer engine, delete every downloaded model, start what is left.
#[tauri::command(async)]
pub fn repair_remove_models() -> Result<RepairOutcome, String> {
    if let Some(kind) = repair_blocker() {
        return Ok(RepairOutcome::refused(kind));
    }
    let components = manager();
    let models: Vec<msd_components::Component> = components
        .manifest()
        .components
        .iter()
        .filter(|c| c.role != msd_components::Role::Runtime)
        .cloned()
        .collect();
    let on_pc: Vec<&msd_components::Component> = models
        .iter()
        .filter(|c| components.layout().file_path(c).is_file())
        .collect();
    if on_pc.is_empty() {
        return Ok(RepairOutcome::refused("nothing_to_remove"));
    }
    // The model servers hold the files open; they stop first.
    msd_runtime::shutdown();
    let mut names = Vec::new();
    let mut bytes = 0u64;
    for c in on_pc {
        let size = std::fs::metadata(components.layout().file_path(c))
            .map(|m| m.len())
            .unwrap_or(0);
        match components.remove(&c.id) {
            Ok(_) => {
                bytes += size;
                names.push(role_kind(c.role).to_string());
            }
            Err(err) => tracing::warn!(id = %c.id, "model not removed: {err}"),
        }
    }
    restart_runtime();
    tracing::info!(count = names.len(), bytes, "models removed in Repair");
    Ok(RepairOutcome {
        ok: !names.is_empty(),
        detail: Some(names.join(",")),
        bytes: Some(bytes),
        roles: names,
        ..RepairOutcome::default()
    })
}

/// Free space for `target`, from its nearest existing folder.
fn free_space_for(target: &Path) -> Option<u64> {
    let mut dir = target.to_path_buf();
    while !dir.exists() {
        dir = dir.parent()?.to_path_buf();
    }
    msd_diag::free_bytes(&dir)
}

/// "Move data": check the folder now, move at the next start (the app restarts by itself).
#[tauri::command(async, rename_all = "snake_case")]
pub fn repair_move_data(
    app: tauri::AppHandle,
    dir: Option<String>,
) -> Result<RepairOutcome, String> {
    if crate::setup::data_root_from_env() {
        // A dev or test run names its folder with MSD_DATA_ROOT: never move it, never touch
        // the registry.
        return Ok(RepairOutcome::refused("dev_override"));
    }
    if let Some(kind) = repair_blocker() {
        return Ok(RepairOutcome::refused(kind));
    }
    let target = match dir.filter(|d| !d.trim().is_empty()) {
        Some(dir) => PathBuf::from(dir.trim()),
        None => {
            use tauri::Manager;
            use tauri_plugin_dialog::DialogExt;
            let title = tr(
                "Choose an empty folder for your MuteScroll Desktop data",
                "Διάλεξε έναν άδειο φάκελο για τα δεδομένα του MuteScroll Desktop",
            );
            let mut dialog = app.dialog().file().set_title(title);
            if let Some(window) = app.get_webview_window(crate::setup::MAIN_WINDOW) {
                dialog = dialog.set_parent(&window);
            }
            match dialog
                .blocking_pick_folder()
                .and_then(|p| p.into_path().ok())
            {
                Some(path) => path,
                None => {
                    return Ok(RepairOutcome {
                        cancelled: true,
                        ..RepairOutcome::default()
                    })
                }
            }
        }
    };
    let root = data_root();
    if let Err(kind) = crate::datamove::request(
        &crate::setup::state_dir(),
        root,
        &target,
        free_space_for(&target),
    ) {
        return Ok(RepairOutcome::refused(kind));
    }
    tracing::info!("data folder move requested; restarting to move it");
    let restart = app.clone();
    std::thread::spawn(move || {
        // Let the page show "Restarting to move your data…" first.
        std::thread::sleep(Duration::from_millis(1500));
        crate::setup::prepare_for_exit();
        restart.restart();
    });
    Ok(RepairOutcome {
        ok: true,
        kind: Some("restarting".into()),
        detail: Some(target.display().to_string()),
        bytes: Some(crate::datamove::data_size(root)),
        ..RepairOutcome::default()
    })
}

/// The last data-folder move's outcome, once (`null` when there was none).
#[tauri::command(async)]
pub fn repair_move_result() -> Result<Option<crate::datamove::MoveResult>, String> {
    Ok(crate::datamove::take_result(&crate::setup::state_dir()))
}

/// "Reinstall previous version": the kept installer of the version before this one, with the
/// catalog copy that version made before it updated; else the releases page opens.
#[tauri::command(async)]
pub fn repair_reinstall_previous(app: tauri::AppHandle) -> Result<RepairOutcome, String> {
    if let Some(kind) = repair_blocker() {
        return Ok(RepairOutcome::refused(kind));
    }
    let state = crate::update::UpdateState::load(&crate::setup::state_dir());
    let updates = data_root().join("updates");
    let Some(previous) = state.previous_installer(&updates, env!("CARGO_PKG_VERSION")) else {
        use tauri_plugin_opener::OpenerExt;
        app.opener()
            .open_url(crate::update::RELEASES_PAGE, None::<&str>)
            .map_err(|e| e.to_string())?;
        return Ok(RepairOutcome {
            ok: true,
            kind: Some("opened_releases".into()),
            ..RepairOutcome::default()
        });
    };
    // Only the one file name the app writes, checked against its hash and the updater signature
    // it was downloaded with, right before it runs (R1-W3-02).
    let Some(installer) = previous.path_in(&updates) else {
        return Ok(RepairOutcome::refused("installer_failed"));
    };
    let checked = std::fs::read(&installer)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            if crate::update::sha256_hex(&bytes) != previous.sha256 {
                return Err("the file changed".to_string());
            }
            crate::update::verify_kept_installer(&app, &previous, &bytes)
        });
    if let Err(err) = checked {
        tracing::warn!(version = %previous.version, "previous version installer not used: {err}");
        return Ok(RepairOutcome::refused("installer_failed"));
    }
    let live = paths::catalog_db(data_root());
    let kept = paths::backups_dir(data_root()).join("db");
    let snapshot = crate::update::snapshot_for(data_root(), &previous.version);
    // Passive install with a restart afterwards (the NSIS template's /P and /R). Not PowerShell.
    // The installer asks this copy to quit (`--quit-running`), so the app keeps serving until
    // the installer has really started.
    let started = reinstall_with_catalog(&live, &kept, snapshot.as_deref(), || {
        Command::new(&installer)
            .args(["/P", "/R"])
            .spawn()
            .map(|_| ())
    });
    match started {
        Ok(()) => {
            tracing::info!(version = %previous.version, "previous version installer started");
            crate::setup::prepare_for_exit();
            app.exit(0);
            Ok(RepairOutcome {
                ok: true,
                detail: Some(previous.version),
                ..RepairOutcome::default()
            })
        }
        Err(err) => {
            tracing::warn!("previous version installer did not start: {err}");
            Ok(RepairOutcome::refused("installer_failed"))
        }
    }
}

/// The older version may not read a catalog this version migrated: put back the copy it made
/// before it updated (the current catalog is kept in `kept`), then start its installer. When the
/// installer does not start, the current catalog comes back (R1-W3-04).
fn reinstall_with_catalog(
    live: &Path,
    kept: &Path,
    snapshot: Option<&Path>,
    start_installer: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), String> {
    let mut before: Option<PathBuf> = None;
    if let Some(snapshot) = snapshot {
        match std::fs::read(snapshot) {
            Ok(bytes) => match msd_engine::backup::restore_catalog(live, &bytes, kept) {
                Ok((_, previous)) => before = previous,
                Err(err) => tracing::warn!("catalog not restored before the reinstall: {err}"),
            },
            Err(err) => tracing::warn!("catalog copy not read: {err}"),
        }
    }
    match start_installer() {
        Ok(()) => Ok(()),
        Err(err) => {
            if let Some(before) = before {
                if let Err(back) = msd_engine::backup::restore_catalog_file(
                    live,
                    &before,
                    kept,
                    msd_engine::backup::BusyRetry::default(),
                ) {
                    tracing::warn!("the current catalog was not put back: {back}");
                }
            }
            Err(err.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_waits_for_answers_downloads_and_imports() {
        assert_eq!(blocker_for(&[]), None);
        assert_eq!(blocker_for(&["mcp_client", "embedding"]), None);
        assert_eq!(blocker_for(&["download"]), Some("busy_download"));
        assert_eq!(blocker_for(&["download", "answer"]), Some("busy_answer"));
        assert_eq!(blocker_for(&["import"]), Some("busy_import"));
        {
            let _download = crate::headless::begin("download");
            assert!(repair_blocker().is_some());
        }
        for kind in ["busy_answer", "busy_download", "busy_import", "restarting"] {
            assert!(REPAIR_KINDS.contains(&kind));
        }
        let refused = RepairOutcome::refused("nested");
        let json = serde_json::to_value(&refused).unwrap();
        assert_eq!(json["kind"], "nested");
        assert_eq!(json["ok"], false);
        // Remove models names roles, never the manifest's English names (UX3-06).
        assert_eq!(role_kind(msd_components::Role::Embed), "embed");
        assert_eq!(role_kind(msd_components::Role::Chat), "chat");
        let removed = RepairOutcome {
            ok: true,
            roles: vec!["embed".into(), "chat".into()],
            ..RepairOutcome::default()
        };
        assert_eq!(serde_json::to_value(&removed).unwrap()["roles"][1], "chat");
    }

    #[test]
    fn a_reinstall_whose_installer_does_not_start_keeps_the_current_catalog() {
        let dir = std::env::var_os("MSD_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("msd-reinstall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let catalog = |path: &Path, label: &str| {
            let conn = rusqlite::Connection::open(path).unwrap();
            conn.execute_batch("CREATE TABLE IF NOT EXISTS t(v TEXT); DELETE FROM t;")
                .unwrap();
            conn.execute("INSERT INTO t(v) VALUES (?1)", [label])
                .unwrap();
        };
        let read = |path: &Path| -> String {
            rusqlite::Connection::open(path)
                .unwrap()
                .query_row("SELECT v FROM t", [], |row| row.get(0))
                .unwrap()
        };
        let live = dir.join("catalog.sqlite");
        let old = dir.join("catalog-0.1.0.sqlite");
        let kept = dir.join("backups").join("db");
        catalog(&live, "current");
        catalog(&old, "before the update");

        let failed = reinstall_with_catalog(&live, &kept, Some(&old), || {
            Err(std::io::Error::other("blocked by antivirus"))
        });
        assert!(failed.is_err());
        assert_eq!(read(&live), "current", "the current catalog came back");

        let mut catalog_when_started = String::new();
        reinstall_with_catalog(&live, &kept, Some(&old), || {
            catalog_when_started = read(&live);
            Ok(())
        })
        .unwrap();
        assert_eq!(catalog_when_started, "before the update");
        assert_eq!(read(&live), "before the update");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn every_move_refusal_is_a_repair_kind() {
        let root = std::env::var_os("MSD_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("msd-repair-kinds-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let state = root.join("state");
        for target in [root.join("inside"), PathBuf::from("relative")] {
            let kind = crate::datamove::request(&state, &root, &target, None).unwrap_err();
            assert!(REPAIR_KINDS.contains(&kind), "{kind}");
        }
        let kind = crate::datamove::request(&state, &root, &root.with_extension("x"), Some(1))
            .unwrap_err();
        assert!(REPAIR_KINDS.contains(&kind), "{kind}");
        let _ = std::fs::remove_dir_all(root);
    }
}
