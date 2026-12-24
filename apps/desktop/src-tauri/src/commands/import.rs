//! Import: file paths (drag-and-drop and the file dialog), folders and `.zip` archives of
//! exports, pasted text, the sample library, and the Downloads scan offer. Paths arrive only from
//! Tauri's drag-drop event or the dialog plugin; Rust reads the files. Each file reports
//! `imported`, `updated`, `upgraded`, `duplicate` or `rejected` with a plain reason. While an
//! import runs the app counts as busy (`headless::begin("import")`), so closing the window hides
//! it to the tray instead of quitting.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use msd_types::api::{DownloadsScan, ImportItem, ImportProgress};
use tauri::{AppHandle, Emitter};
use tauri_plugin_dialog::DialogExt;

use crate::setup::engine;

pub const PROGRESS_EVENT: &str = "import://progress";
const SCAN_LIMIT: usize = 200;
const EXPORT_EXTENSIONS: &[&str] = &["txt", "md", "srt", "vtt", "json", "docx"];

const SAMPLE_EN: &str = include_str!("../../../resources/samples/en/sample-interview.txt");
const SAMPLE_EL: &str = include_str!("../../../resources/samples/el/sample-talk.txt");

fn busy() -> String {
    "Import is busy. Try again.".to_string()
}

/// Import each path (file, folder or zip), locking the library per path so search keeps working.
fn import_each(
    app: Option<&AppHandle>,
    paths: &[PathBuf],
    library: Option<&str>,
) -> Result<Vec<ImportItem>, String> {
    let _busy = crate::headless::begin("import");
    let total = paths.len() as u32;
    let mut items = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let found = {
            let guard = engine().lock().map_err(|_| busy())?;
            guard.import_paths(std::slice::from_ref(path), library)
        };
        if let Some(app) = app {
            for item in &found {
                let _ = app.emit(
                    PROGRESS_EVENT,
                    ImportProgress {
                        done: index as u32 + 1,
                        total,
                        file: item.file.clone(),
                        verdict: item.verdict.clone(),
                    },
                );
            }
        }
        items.extend(found);
    }
    Ok(items)
}

/// `paths` are absolute file, folder or `.zip` paths. `names` is accepted for older callers and
/// ignored (the browser preview sends names only, and has nothing to read).
#[tauri::command(async)]
pub fn import_files(
    app: AppHandle,
    paths: Option<Vec<String>>,
    names: Option<Vec<String>>,
    library: Option<String>,
) -> Result<Vec<ImportItem>, String> {
    let _ = names;
    let paths: Vec<PathBuf> = paths
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.trim().is_empty())
        .map(PathBuf::from)
        .collect();
    if paths.iter().any(|p| !p.is_absolute()) {
        return Err("Drop the files on the window or choose them with Add files.".to_string());
    }
    import_each(Some(&app), &paths, library.as_deref())
}

/// Pasted text: timestamped lines (`[12:34] text`) or plain paragraphs.
#[tauri::command(async)]
pub fn import_paste(
    text: Option<String>,
    title: Option<String>,
    name: Option<String>,
    library: Option<String>,
) -> Result<Vec<ImportItem>, String> {
    let _ = name;
    let _busy = crate::headless::begin("import");
    let text = text.unwrap_or_default();
    let guard = engine().lock().map_err(|_| busy())?;
    Ok(vec![guard.import_paste(
        &text,
        title.as_deref(),
        library.as_deref(),
    )])
}

/// The two bundled sample transcripts (English and Greek).
#[tauri::command(async)]
pub fn import_sample() -> Result<Vec<ImportItem>, String> {
    let _busy = crate::headless::begin("import");
    let guard = engine().lock().map_err(|_| busy())?;
    Ok(vec![
        guard.import_file_bytes("sample-interview.txt", SAMPLE_EN.as_bytes(), None),
        guard.import_file_bytes("sample-talk.txt", SAMPLE_EL.as_bytes(), None),
    ])
}

/// Open the system file dialog, then import what the user picked.
#[tauri::command(async)]
pub fn import_choose(app: AppHandle, library: Option<String>) -> Result<Vec<ImportItem>, String> {
    let el = crate::setup::current_settings().language == "el";
    let mut dialog = app
        .dialog()
        .file()
        .set_title(if el {
            "Προσθήκη απομαγνητοφωνήσεων"
        } else {
            "Add transcripts"
        })
        .add_filter(
            if el {
                "Απομαγνητοφωνήσεις MuteScroll"
            } else {
                "MuteScroll transcripts"
            },
            &["txt", "md", "srt", "vtt", "json", "docx", "zip"],
        );
    if let Some(window) = tauri::Manager::get_webview_window(&app, crate::setup::MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    let Some(picked) = dialog.blocking_pick_files() else {
        return Ok(Vec::new());
    };
    let paths: Vec<PathBuf> = picked
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .collect();
    import_each(Some(&app), &paths, library.as_deref())
}

/// MuteScroll export files (`transcript-job_….txt|md|srt|vtt|json|docx`) in the user's Downloads
/// folder that are not in the library yet, newest first. Nothing is imported here.
#[tauri::command(async)]
pub fn import_scan_downloads() -> Result<DownloadsScan, String> {
    let Some(folder) = downloads_folder() else {
        return Ok(DownloadsScan::default());
    };
    let known: HashSet<String> = {
        let guard = engine().lock().map_err(|_| busy())?;
        guard
            .transcripts(None)?
            .into_iter()
            .filter_map(|t| t.job_id)
            .collect()
    };
    Ok(scan_folder(&folder, &known))
}

fn downloads_folder() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE")?;
    let folder = PathBuf::from(profile).join("Downloads");
    folder.is_dir().then_some(folder)
}

/// Export files in `folder` (not recursive) whose job id is not in `known`.
pub fn scan_folder(folder: &Path, known: &HashSet<String>) -> DownloadsScan {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let ext_ok = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| EXPORT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
                .unwrap_or(false);
            if !ext_ok || !path.is_file() {
                continue;
            }
            let Some(job) = msd_ingest_job_id(&name) else {
                continue;
            };
            if known.contains(&job) {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            found.push((modified, path));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    DownloadsScan {
        folder: folder.display().to_string(),
        files: found
            .into_iter()
            .take(SCAN_LIMIT)
            .map(|(_, p)| p.display().to_string())
            .collect(),
    }
}

/// `transcript-(job_<uuid>)` from a file name, as the importer reads it.
fn msd_ingest_job_id(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let start = lower.find("transcript-job_")? + "transcript-".len();
    let candidate: String = lower[start..].chars().take(40).collect();
    let valid = candidate.len() == 40
        && candidate[4..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-')
        && candidate[4..].matches('-').count() == 4;
    valid.then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_import_counts_as_busy_while_it_runs() {
        let dir = std::env::temp_dir().join(format!("msd-import-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("busy-talk.txt");
        std::fs::write(&file, "[00:01] Speaker 1: The import keeps the app open.\n").unwrap();
        // Hold the library so the import waits inside its busy section.
        let held = engine().lock().unwrap();
        let path = file.clone();
        let worker = std::thread::spawn(move || import_each(None, &[path], None));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut busy = false;
        // Count "import" work, not the process-wide total: other tests start and end their own
        // busy sections in parallel, so comparing totals was flaky.
        while std::time::Instant::now() < deadline {
            if crate::headless::running("import") > 0 && crate::headless::keeps_running_in_tray() {
                busy = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(held);
        let items = worker.join().unwrap().unwrap();
        assert!(busy, "the import counts as running work");
        assert_eq!(items.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scan_finds_new_exports_only() {
        let dir = std::env::temp_dir().join(format!("msd-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = "transcript-job_0f1e2d3c-4b5a-4968-8776-655443322110.txt";
        let b = "transcript-job_11111111-2222-4333-8444-555555555555 (1).srt";
        for name in [
            a,
            b,
            "holiday.txt",
            "transcript-job_bad.txt",
            "transcript-job_22222222-3333-4444-8555-666666666666.mp4",
        ] {
            std::fs::write(dir.join(name), "[00:01] hi").unwrap();
        }
        let known: HashSet<String> = ["job_11111111-2222-4333-8444-555555555555".to_string()]
            .into_iter()
            .collect();
        let scan = scan_folder(&dir, &known);
        assert_eq!(scan.files.len(), 1);
        assert!(scan.files[0].ends_with(a));
        let _ = std::fs::remove_dir_all(dir);
    }
}
