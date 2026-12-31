//! Import: file paths (drag-and-drop and the file dialog), folders and `.zip` archives of
//! exports, pasted text, the sample library, and the Downloads scan offer. Paths arrive only from
//! Tauri's drag-drop event or the dialog plugin; Rust reads the files. Each file reports
//! `imported`, `updated`, `upgraded`, `duplicate` or `rejected` with a plain reason. While an
//! import runs the app counts as busy (`headless::begin("import")`), so closing the window hides
//! it to the tray instead of quitting.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use msd_types::api::{DownloadsScan, ImportItem, ImportProgress, Transcript};
use msd_types::Lang;
use tauri::{AppHandle, Emitter};
use tauri_plugin_dialog::DialogExt;

use crate::setup::engine;

pub const PROGRESS_EVENT: &str = "import://progress";
const SCAN_LIMIT: usize = 200;
const EXPORT_EXTENSIONS: &[&str] = &["txt", "md", "srt", "vtt", "json", "docx"];

const SAMPLE_EN: &str = include_str!("../../../resources/samples/en/sample-interview.txt");
const SAMPLE_EL: &str = include_str!("../../../resources/samples/el/sample-talk.txt");
const SAMPLE_ES: &str = include_str!("../../../resources/samples/es/sample-talk.txt");
const SAMPLE_DE: &str = include_str!("../../../resources/samples/de/sample-talk.txt");
const SAMPLE_FR: &str = include_str!("../../../resources/samples/fr/sample-talk.txt");
const SAMPLE_PT: &str = include_str!("../../../resources/samples/pt/sample-talk.txt");

/// The second sample is in the language of the app, so a question in it finds something. The
/// first one is English: together they show that one question reads both.
fn sample_talk(lang: Lang) -> &'static str {
    match lang {
        Lang::En | Lang::El => SAMPLE_EL,
        Lang::Es => SAMPLE_ES,
        Lang::De => SAMPLE_DE,
        Lang::Fr => SAMPLE_FR,
        Lang::Pt => SAMPLE_PT,
    }
}

fn busy() -> String {
    "Import is busy. Try again.".to_string()
}

fn language() -> String {
    crate::setup::current_settings().language
}

/// Rejected items carry `reason_kind`; the reason itself is in the language of the app.
fn localized(mut items: Vec<ImportItem>) -> Vec<ImportItem> {
    let lang = language();
    for item in &mut items {
        if let Some(reason) = item.reason.as_deref() {
            if item.reason_kind.is_none() {
                item.reason_kind = Some(msd_engine::kinds::import_reason_kind(reason).to_string());
            }
            item.reason = Some(msd_engine::kinds::localize_import_reason(reason, &lang));
        }
    }
    items
}

fn localized_error(message: String) -> String {
    msd_engine::kinds::localize_library_error(&message, &language())
}

fn required_id(value: Option<String>) -> Result<String, String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "Choose a transcript first.".to_string())
}

/// "Looks like the same transcript as «X». Merge them?" → Merge: `drop` is folded into `keep`
/// (libraries, missing job id, link and creator) and deleted. Returns `keep` as it is now.
#[tauri::command(async)]
pub fn import_merge_duplicate(
    keep: Option<String>,
    drop: Option<String>,
) -> Result<Transcript, String> {
    let run = || {
        let keep = required_id(keep)?;
        let drop = required_id(drop)?;
        let guard = engine().lock().map_err(|_| busy())?;
        guard.merge_duplicate(&keep, &drop)
    };
    run().map_err(localized_error)
}

/// "Keep both": remember the answer; both transcripts stay as they are.
#[tauri::command(async, rename_all = "snake_case")]
pub fn import_keep_both(
    transcript_id: Option<String>,
    other_id: Option<String>,
) -> Result<bool, String> {
    let run = || {
        let a = required_id(transcript_id)?;
        let b = required_id(other_id)?;
        let guard = engine().lock().map_err(|_| busy())?;
        guard.keep_both(&a, &b)
    };
    run().map_err(localized_error)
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
    Ok(localized(items))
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
    Ok(localized(vec![guard.import_paste(
        &text,
        title.as_deref(),
        library.as_deref(),
    )]))
}

/// The two bundled sample transcripts: English, and the language of the app.
#[tauri::command(async)]
pub fn import_sample() -> Result<Vec<ImportItem>, String> {
    let _busy = crate::headless::begin("import");
    let talk = sample_talk(crate::setup::ui_lang());
    let guard = engine().lock().map_err(|_| busy())?;
    Ok(localized(vec![
        guard.import_file_bytes("sample-interview.txt", SAMPLE_EN.as_bytes(), None),
        guard.import_file_bytes("sample-talk.txt", talk.as_bytes(), None),
    ]))
}

/// Open the system file dialog, then import what the user picked.
#[tauri::command(async)]
pub fn import_choose(app: AppHandle, library: Option<String>) -> Result<Vec<ImportItem>, String> {
    let own = crate::setup::ui_texts();
    let mut dialog = app
        .dialog()
        .file()
        .set_title(own.choose_transcripts)
        .add_filter(
            own.transcripts_filter,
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
    fn every_language_has_a_sample_talk_the_importer_reads() {
        for lang in Lang::ALL {
            let mut engine = msd_engine::Engine::new();
            engine
                .import_bytes("sample-talk.txt", sample_talk(lang).as_bytes())
                .expect("sample");
            let list = engine.list_transcripts();
            assert_eq!(list.len(), 1, "{lang:?}");
            assert!(!list[0].1.trim().is_empty(), "{lang:?} has a title");
        }
    }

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
    fn near_duplicate_commands_merge_or_keep_both() {
        let dir = std::env::temp_dir().join(format!("msd-import-near-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut talk = String::from("Lighthouse keepers\n");
        for i in 0..150 {
            talk.push_str(&format!(
                "[{:02}:{:02}] Keeper note {i}: the lamp burned oil and the keeper wrote line {i}.\n",
                (i * 4) / 60,
                (i * 4) % 60
            ));
        }
        let edited: String = talk
            .lines()
            .enumerate()
            .map(|(i, l)| {
                if i > 0 && i % 20 == 0 {
                    format!(
                        "[{:02}:{:02}] Another note {i}.",
                        (i * 4) / 60,
                        (i * 4) % 60
                    )
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(dir.join("lighthouse.txt"), &talk).unwrap();
        std::fs::write(dir.join("lighthouse copy.txt"), &edited).unwrap();
        let first = import_each(None, &[dir.join("lighthouse.txt")], None).unwrap();
        let second = import_each(None, &[dir.join("lighthouse copy.txt")], None).unwrap();
        let near = second[0].near_duplicate.clone().expect("asks");
        let first_id = first[0].transcript.as_ref().unwrap().id.clone();
        let second_id = second[0].transcript.as_ref().unwrap().id.clone();
        assert_eq!(near.transcript_id, first_id);
        assert!(import_keep_both(Some(first_id.clone()), Some(second_id.clone())).unwrap());
        assert!(import_keep_both(Some(first_id.clone()), None).is_err());
        let kept = import_merge_duplicate(Some(first_id.clone()), Some(second_id.clone())).unwrap();
        assert_eq!(kept.id, first_id);
        // The dropped one is gone; merging it again names the reason.
        let err = import_merge_duplicate(Some(first_id.clone()), Some(second_id)).unwrap_err();
        assert!(!err.is_empty());
        // Rejected items carry a kind.
        std::fs::write(dir.join("empty.txt"), "   ").unwrap();
        let rejected = import_each(None, &[dir.join("empty.txt")], None).unwrap();
        assert_eq!(rejected[0].reason_kind.as_deref(), Some("empty"));
        let _ = crate::commands::transcript::transcript_delete(Some(first_id));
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
