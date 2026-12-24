//! Export a knowledge pack for an assistant that runs in a browser (D12): Markdown files split
//! to the target's limits, saved into a folder the user picks with the native dialog.

use std::path::{Path, PathBuf};

use msd_engine::Engine;
use msd_export::pack::{PackLanguage, WriteError};
use msd_export::{build_pack, write_pack, PackItem, PackOptions, PackTarget};
use msd_types::api::PackOutcome;
use msd_types::CanonicalTranscript;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use crate::setup::{current_settings, engine, MAIN_WINDOW};

/// Transcripts to export, with the library's display name: the canonical
/// `sources\<id>.json` copies (source of truth), or the in-memory store when the library has no
/// folder. `library` is an id or a name; `None` or "All transcripts" exports everything.
fn library_transcripts(library: Option<&str>) -> Result<PackSource, String> {
    let guard = engine()
        .lock()
        .map_err(|_| "The library is busy. Try again.".to_string())?;
    transcripts_for(&guard, library)
}

type PackSource = (Vec<(String, CanonicalTranscript)>, Option<String>);

pub fn transcripts_for(guard: &Engine, library: Option<&str>) -> Result<PackSource, String> {
    let library = library.map(str::trim).filter(|value| !value.is_empty());
    let (members, name) = match library {
        None => (None, None),
        Some(wanted) => {
            let found = guard
                .list_libraries()?
                .into_iter()
                .find(|lib| lib.id == wanted || lib.name.eq_ignore_ascii_case(wanted));
            let name = found.as_ref().map(|lib| lib.name.clone());
            let ids: Vec<String> = guard
                .transcripts(Some(wanted))?
                .into_iter()
                .map(|t| t.id)
                .collect();
            // "All transcripts" takes the name in the app's language below.
            if found.as_ref().is_some_and(|lib| lib.is_default) {
                (None, None)
            } else {
                (Some(ids), name)
            }
        }
    };
    let mut items = if let Some(dir) = guard.sources_dir().filter(|dir| dir.is_dir()) {
        read_sources(dir)?
    } else {
        guard
            .list_transcripts()
            .into_iter()
            .map(|(id, _, _)| id)
            .zip(guard.stored_transcripts())
            .collect()
    };
    if let Some(members) = members {
        items.retain(|(id, _)| members.contains(id));
    }
    Ok((items, name))
}

pub fn read_sources(dir: &Path) -> Result<Vec<(String, CanonicalTranscript)>, String> {
    let mut items = Vec::new();
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|err| err.to_string())?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    paths.sort();
    for path in paths {
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        match std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<CanonicalTranscript>(&bytes).ok())
        {
            Some(transcript) => items.push((id, transcript)),
            None => tracing::warn!("skipped an unreadable source file in the pack export"),
        }
    }
    items.sort_by(|a, b| a.1.title.to_lowercase().cmp(&b.1.title.to_lowercase()));
    Ok(items)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(async, rename_all = "snake_case")]
pub fn pack_export(
    app: AppHandle,
    target: Option<String>,
    max_files: Option<usize>,
    library: Option<String>,
    library_name: Option<String>,
    transcript_ids: Option<Vec<String>>,
    folder: Option<String>,
) -> Result<PackOutcome, String> {
    let target_id = target.unwrap_or_else(|| "chatgpt_project".to_string());
    let target = PackTarget::from_id(&target_id, max_files)
        .ok_or_else(|| "Choose where the pack is for.".to_string())?;
    let settings = current_settings();
    let (mut transcripts, found_name) = library_transcripts(library.as_deref())?;
    if let Some(ids) = &transcript_ids {
        transcripts.retain(|(id, _)| ids.contains(id));
    }
    let library_name = library_name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .or(found_name)
        .unwrap_or_else(|| {
            if settings.language == "el" {
                "Όλες οι απομαγνητοφωνήσεις".to_string()
            } else {
                "All transcripts".to_string()
            }
        });
    let date = msd_diag::system::today_iso();
    let mut options = PackOptions::new(target, &library_name, &date);
    options.language = PackLanguage::from_code(&settings.language);
    let items: Vec<PackItem<'_>> = transcripts
        .iter()
        .map(|(id, transcript)| PackItem {
            transcript_id: id,
            transcript,
        })
        .collect();
    let pack = build_pack(&items, &options).map_err(|err| err.to_string())?;

    let parent = match folder {
        Some(folder) => PathBuf::from(folder),
        None => {
            let title = if settings.language == "el" {
                "Πού να αποθηκευτεί το πακέτο γνώσης;"
            } else {
                "Where should the knowledge pack go?"
            };
            let mut dialog = app.dialog().file().set_title(title);
            if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                dialog = dialog.set_parent(&window);
            }
            match dialog.blocking_pick_folder() {
                Some(picked) => picked
                    .into_path()
                    .map_err(|_| "That folder can't be used.".to_string())?,
                None => {
                    return Ok(PackOutcome {
                        cancelled: true,
                        ..PackOutcome::default()
                    })
                }
            }
        }
    };
    if !parent.is_absolute() {
        return Err("Choose a folder on this PC.".to_string());
    }
    let folder_name = format!(
        "MuteScroll pack {} {}",
        msd_export::pack::safe_file_stem(&library_name, 60),
        date
    );
    let written = write_pack(&parent, &folder_name, &pack).map_err(|err| match err {
        WriteError::Blocked => WriteError::Blocked.to_string(),
        other => other.to_string(),
    })?;
    tracing::info!(
        files = pack.files.len(),
        transcripts = pack.transcripts,
        target = target.id(),
        "knowledge pack written"
    );
    Ok(PackOutcome {
        cancelled: false,
        folder: Some(written.to_string_lossy().into_owned()),
        files: pack.files.iter().map(|file| file.name.clone()).collect(),
        transcripts: pack.transcripts,
        words: pack.words,
        target: target.id().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_canonical_sources_sorted_by_title() {
        let dir = std::env::temp_dir().join(format!(
            "msd-pack-sources-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for (id, title) in [("b1", "Zeta talk"), ("a1", "alpha talk")] {
            let transcript = msd_ingest_like(title);
            std::fs::write(
                dir.join(format!("{id}.json")),
                serde_json::to_vec(&transcript).unwrap(),
            )
            .unwrap();
        }
        std::fs::write(dir.join("broken.json"), b"{nope").unwrap();
        std::fs::write(dir.join("note.txt"), b"ignored").unwrap();
        let items = read_sources(&dir).unwrap();
        let ids: Vec<&str> = items.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["a1", "b1"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exports_only_the_chosen_library_with_its_name() {
        let root = std::env::temp_dir().join(format!(
            "msd-pack-library-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let engine = Engine::open(&root).unwrap();
        let one = engine.import_file_bytes("one.txt", b"[00:01] The first talk.\n", None);
        let two = engine.import_file_bytes("two.txt", b"[00:02] The second talk.\n", None);
        let two_id = two.transcript.unwrap().id;
        let lib = engine.create_library("Harbour", None, true).unwrap();
        engine.add_to_library(&lib.id, &two_id).unwrap();

        let (all, name) = transcripts_for(&engine, None).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(name, None);
        let (picked, name) = transcripts_for(&engine, Some(&lib.id)).unwrap();
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].0, two_id);
        assert_eq!(name.as_deref(), Some("Harbour"));
        let (by_name, _) = transcripts_for(&engine, Some("harbour")).unwrap();
        assert_eq!(by_name.len(), 1);
        let (default, name) = transcripts_for(&engine, Some("lib_all")).unwrap();
        assert_eq!(default.len(), 2);
        assert_eq!(name, None);
        assert!(transcripts_for(&engine, Some("No such library")).is_err());
        assert!(one.transcript.is_some());
        drop(engine);
        let _ = std::fs::remove_dir_all(root);
    }

    fn msd_ingest_like(title: &str) -> CanonicalTranscript {
        serde_json::from_value(serde_json::json!({
            "schema_v": 1,
            "title": title,
            "creator": null,
            "language": "en",
            "method": null,
            "source_url": null,
            "job_id": null,
            "platform": null,
            "content_type": null,
            "duration_s": 60.0,
            "source_format": "txt",
            "format_rank": 3,
            "segments": [{
                "idx": 0, "start_ms": 1000, "end_ms": 2000, "speaker": null,
                "text": "Hello.", "time_quality": "exact", "uncertain": []
            }],
            "uncertain_spans": []
        }))
        .unwrap()
    }
}
