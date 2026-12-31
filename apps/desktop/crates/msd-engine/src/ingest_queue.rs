//! Import: files, folders, `.zip` archives of exports and pasted text. Each file is parsed
//! (`msd-ingest`), checked (chunk-size QA), indexed in one SQLite transaction with identity-based
//! dedup (`msd-index`), copied to `sources\<id>.json` (canonical schema v1, the rebuild source) and
//! logged. Keyword search works at once; the embed worker is woken for vectors.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use msd_index::{chunk_transcript, UpsertVerdict};
use msd_ingest::docx::{looks_like_zip, zip_archive_each};
use msd_ingest::{ingest_bytes, ingest_paste, IngestOutcome};
use msd_types::api::{ImportItem, NearDuplicate, Transcript};
use msd_types::{CanonicalTranscript, IngestReport};

use crate::engine::Engine;
use crate::lib_ops::transcript_info;

/// Chunk QA gate (ULTRAPLAN 3.4). The splitter keeps passages at 400 estimated tokens or less, so
/// only text it cannot split (one unbroken run of characters) passes this. The plan's p95 ≤ 330
/// is a measurement in the import log, never a reason to refuse a file: a short clip pasted as one
/// paragraph is a single passage, so its p95 was its size and 8% of a real collection was refused.
const QA_MAX: u32 = 480;
/// Archive limits (ULTRAPLAN 3.2).
const ZIP_MAX_ENTRIES: usize = 5_000;
const ZIP_MAX_TOTAL: usize = 500 * 1024 * 1024;
const FILE_MAX_BYTES: u64 = 50 * 1024 * 1024;
/// A `.zip` of exports is read into memory whole, so its size on disk is capped too.
const ZIP_FILE_MAX_BYTES: u64 = 200 * 1024 * 1024;
const FOLDER_MAX_DEPTH: usize = 4;
const FOLDER_MAX_FILES: usize = 5_000;
const IMPORT_EXTENSIONS: &[&str] = &["txt", "md", "markdown", "srt", "vtt", "json", "docx", "zip"];

pub(crate) fn p95(values: &[u32]) -> u32 {
    if values.is_empty() {
        return 0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let index = ((sorted.len() as f64) * 0.95).ceil() as usize;
    sorted[index.saturating_sub(1).min(sorted.len() - 1)]
}

fn rejected(file: &str, reason: impl Into<String>) -> ImportItem {
    let reason = reason.into();
    ImportItem {
        file: file.to_string(),
        verdict: "rejected".to_string(),
        reason_kind: Some(crate::kinds::import_reason_kind(&reason).to_string()),
        reason: Some(reason),
        ..Default::default()
    }
}

fn base_name(name: &str) -> String {
    name.rsplit(['/', '\\']).next().unwrap_or(name).to_string()
}

impl Engine {
    /// Older API: import one file's bytes into the default library; errors when rejected.
    /// (`&mut self` is kept so existing callers compile unchanged.)
    pub fn import_bytes(&mut self, file_name: &str, bytes: &[u8]) -> Result<IngestReport, String> {
        let outcome = ingest_bytes(file_name, bytes)?;
        let (item, report) = self.index_outcome(file_name, outcome, None, None);
        match item.verdict.as_str() {
            "rejected" => Err(item
                .reason
                .unwrap_or_else(|| "The file was not imported.".into())),
            _ => Ok(report.unwrap_or_else(|| empty_report(&item))),
        }
    }

    /// Import one file's bytes. Never fails: problems come back as a `rejected` item.
    pub fn import_file_bytes(
        &self,
        file_name: &str,
        bytes: &[u8],
        library: Option<&str>,
    ) -> ImportItem {
        self.import_file_as(file_name, bytes, library, None)
    }

    /// [`Self::import_file_bytes`] for a talk that had `own_id` where its backup was made.
    pub(crate) fn import_file_as(
        &self,
        file_name: &str,
        bytes: &[u8],
        library: Option<&str>,
        own_id: Option<&str>,
    ) -> ImportItem {
        let name = base_name(file_name);
        if looks_like_zip(bytes) && name.to_ascii_lowercase().ends_with(".zip") {
            return rejected(
                &name,
                "Open a zip archive with import_paths so each file is reported.",
            );
        }
        match ingest_bytes(&name, bytes) {
            Ok(outcome) => self.index_outcome(&name, outcome, library, own_id).0,
            Err(reason) => {
                self.log(
                    &name,
                    None,
                    &serde_json::json!({ "rejected": reason }).to_string(),
                );
                rejected(&name, reason)
            }
        }
    }

    /// Import pasted text (timestamped lines or plain paragraphs).
    pub fn import_paste(
        &self,
        text: &str,
        title: Option<&str>,
        library: Option<&str>,
    ) -> ImportItem {
        match ingest_paste(text, title) {
            Ok(outcome) => self.index_outcome("paste", outcome, library, None).0,
            Err(reason) => rejected("paste", reason),
        }
    }

    /// Import files, folders (up to 4 levels, 5,000 files) and `.zip` archives of exports.
    /// One item per file found; unsupported files in folders are skipped silently.
    pub fn import_paths(&self, paths: &[PathBuf], library: Option<&str>) -> Vec<ImportItem> {
        let mut items = Vec::new();
        let mut budget = FOLDER_MAX_FILES;
        for path in paths {
            self.import_path(path, library, 0, &mut budget, &mut items);
        }
        if let Ok(store) = self.store() {
            let _ = store.wal_checkpoint(false);
        }
        items
    }

    fn import_path(
        &self,
        path: &Path,
        library: Option<&str>,
        depth: usize,
        budget: &mut usize,
        items: &mut Vec<ImportItem>,
    ) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            Err(_) => {
                items.push(rejected(&name, "The file could not be opened."));
                return;
            }
        };
        if meta.is_dir() {
            if depth >= FOLDER_MAX_DEPTH {
                return;
            }
            let Ok(entries) = std::fs::read_dir(path) else {
                items.push(rejected(&name, "The folder could not be opened."));
                return;
            };
            let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            children.sort();
            for child in children {
                let hidden = child
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with('.'))
                    .unwrap_or(true);
                if hidden {
                    continue;
                }
                if child.is_file() && !has_import_extension(&child) {
                    continue;
                }
                self.import_path(&child, library, depth + 1, budget, items);
            }
            return;
        }
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let is_zip_name = name.to_ascii_lowercase().ends_with(".zip");
        if meta.len() > FILE_MAX_BYTES && !is_zip_name {
            items.push(rejected(&name, "File is larger than 50 MB."));
            return;
        }
        if meta.len() > ZIP_FILE_MAX_BYTES {
            items.push(rejected(&name, "The zip is larger than 200 MB."));
            return;
        }
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(_) => {
                items.push(rejected(&name, "The file could not be read."));
                return;
            }
        };
        if looks_like_zip(&bytes) && is_zip_name {
            // One entry is unpacked, imported and dropped at a time.
            let result = zip_archive_each(
                &bytes,
                ZIP_MAX_ENTRIES,
                FILE_MAX_BYTES as usize,
                ZIP_MAX_TOTAL,
                |inner, data| {
                    let inner_name = base_name(inner);
                    if !has_import_extension(Path::new(&inner_name)) || inner_name.ends_with(".zip")
                    {
                        return true;
                    }
                    if *budget == 0 {
                        return false;
                    }
                    *budget -= 1;
                    match data {
                        Ok(data) => items.push(self.import_file_bytes(&inner_name, &data, library)),
                        Err(reason) => items.push(rejected(&inner_name, reason)),
                    }
                    true
                },
            );
            if let Err(reason) = result {
                items.push(rejected(&name, reason));
            }
            return;
        }
        items.push(self.import_file_bytes(&name, &bytes, library));
    }

    fn index_outcome(
        &self,
        file: &str,
        outcome: IngestOutcome,
        library: Option<&str>,
        own_id: Option<&str>,
    ) -> (ImportItem, Option<IngestReport>) {
        let IngestOutcome {
            transcript,
            mut report,
        } = outcome;
        // Chunk QA before anything is written.
        let preview = chunk_transcript("tr_qa", &transcript);
        let sizes: Vec<u32> = preview.iter().map(|c| c.est_tokens).collect();
        report.chunk_count = preview.len();
        report.chunk_max_est_tokens = sizes.iter().copied().max().unwrap_or(0);
        report.chunk_p95_est_tokens = p95(&sizes);
        if preview.is_empty() {
            return (
                rejected(file, "No transcript lines were found in this file."),
                None,
            );
        }
        if report.chunk_max_est_tokens > QA_MAX {
            let reason = format!(
                "Passages came out too long to search well (largest {} of {QA_MAX} tokens).",
                report.chunk_max_est_tokens
            );
            self.log(
                file,
                None,
                &serde_json::json!({ "rejected": reason, "report": report }).to_string(),
            );
            return (rejected(file, reason), Some(report));
        }
        let upsert = match self.store() {
            Ok(mut store) => store.upsert_as(transcript, library, true, own_id),
            Err(err) => Err(err),
        };
        let outcome = match upsert {
            Ok(outcome) => outcome,
            Err(reason) => return (rejected(file, reason), Some(report)),
        };
        self.shared.forget_chunks(&outcome.removed_chunk_ids);
        self.shared.refresh_chunk_total();
        let id = outcome.stored.id.clone();
        if outcome.verdict != UpsertVerdict::Duplicate || !self.source_exists(&id) {
            if let Err(err) = self.write_source(&id, &outcome.stored.transcript) {
                report.rejected =
                    Some(format!("Indexed, but the source copy was not saved: {err}"));
            }
        }
        let verdict = match outcome.verdict {
            UpsertVerdict::Imported => "imported",
            UpsertVerdict::Updated => "updated",
            UpsertVerdict::Upgraded => "upgraded",
            UpsertVerdict::Duplicate => "duplicate",
        };
        self.log(
            file,
            Some(&id),
            &serde_json::json!({ "verdict": verdict, "report": report }).to_string(),
        );
        if outcome.verdict != UpsertVerdict::Duplicate {
            self.invalidate_query_cache();
            self.shared.signal.wake();
        }
        let transcript = self
            .store()
            .ok()
            .and_then(|store| transcript_info(&store, &id).ok().flatten());
        let item = ImportItem {
            file: file.to_string(),
            verdict: verdict.to_string(),
            format: Some(report.format.clone()),
            segments: report.segments as u64,
            chunks: transcript.as_ref().map(|t| t.chunk_count).unwrap_or(0),
            injection_flag: report.injection_flag,
            transcript,
            reason: None,
            reason_kind: None,
            near_duplicate: outcome.near_duplicate.map(|near| NearDuplicate {
                transcript_id: near.transcript_id,
                title: near.title,
                similarity: (near.similarity * 1000.0).round() / 1000.0,
            }),
        };
        (item, Some(report))
    }

    /// "Merge them?" answered yes: fold `drop` into `keep` (memberships, missing job id, link
    /// and creator), then delete `drop` everywhere. Returns `keep` as it is now.
    pub fn merge_duplicate(&self, keep: &str, drop: &str) -> Result<Transcript, String> {
        let removed = self.store()?.merge_transcripts(keep, drop)?;
        self.shared.forget_chunks(&removed);
        self.shared.refresh_chunk_total();
        self.remove_source(drop);
        // The source copy of `keep` carries the merged metadata (a rebuild keeps it).
        let stored = self.store()?.get(keep)?;
        if let Some(stored) = stored {
            let _ = self.write_source(keep, &stored.transcript);
        }
        self.invalidate_query_cache();
        self.transcript(keep)?
            .ok_or_else(|| "This transcript is no longer in your library.".to_string())
    }

    /// "Merge them?" answered "Keep both": remember it, change nothing else.
    pub fn keep_both(&self, a: &str, b: &str) -> Result<bool, String> {
        if a == b {
            return Err("Choose two different transcripts to merge.".to_string());
        }
        let store = self.store()?;
        for id in [a, b] {
            if store.transcript_row(id)?.is_none() {
                return Err("This transcript is no longer in your library.".to_string());
            }
        }
        store.record_near_decision(a, b, "keep_both")?;
        Ok(true)
    }

    fn log(&self, file: &str, transcript_id: Option<&str>, json: &str) {
        if let Ok(store) = self.store() {
            let _ = store.log_ingest(file, transcript_id, json);
        }
    }

    fn source_path(&self, id: &str) -> Option<PathBuf> {
        self.sources_dir().map(|dir| dir.join(format!("{id}.json")))
    }

    fn source_exists(&self, id: &str) -> bool {
        self.source_path(id).map(|p| p.is_file()).unwrap_or(true)
    }

    /// Canonical JSON (schema v1), written atomically (temp file, then rename).
    fn write_source(&self, id: &str, transcript: &CanonicalTranscript) -> Result<(), String> {
        let Some(path) = self.source_path(id) else {
            return Ok(());
        };
        let json = serde_json::to_vec_pretty(transcript).map_err(|err| err.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|err| err.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|err| {
            let _ = std::fs::remove_file(&tmp);
            err.to_string()
        })
    }

    pub(crate) fn remove_source(&self, id: &str) {
        if let Some(path) = self.source_path(id) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Rebuild the corpus from `sources\` (repair, or after a failed migration). Returns the id
    /// in each file's name with the id the talk has in the library now (nearly always the same).
    pub fn rebuild_from_sources(&self) -> Result<HashMap<String, String>, String> {
        let mut ids = HashMap::new();
        let Some(dir) = self.sources_dir().map(Path::to_path_buf) else {
            return Ok(ids);
        };
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|err| err.to_string())?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        entries.sort();
        for path in entries {
            let bytes = std::fs::read(&path).map_err(|err| err.to_string())?;
            let Ok(transcript) = serde_json::from_slice::<CanonicalTranscript>(&bytes) else {
                continue;
            };
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let (now, removed) = self.store()?.restore_source(id, transcript)?;
            self.shared.forget_chunks(&removed);
            ids.insert(id.to_string(), now);
        }
        self.shared.refresh_chunk_total();
        self.invalidate_query_cache();
        self.shared.signal.wake();
        Ok(ids)
    }

    pub fn transcript_count(&self) -> usize {
        self.read()
            .ok()
            .and_then(|store| store.transcript_count().ok())
            .unwrap_or(0)
    }
}

fn has_import_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| IMPORT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn empty_report(item: &ImportItem) -> IngestReport {
    IngestReport {
        format: item.format.clone().unwrap_or_default(),
        format_rank: 0,
        segments: item.segments as usize,
        duration_s: None,
        dropped_empty: 0,
        repaired_timestamps: 0,
        rejected: item.reason.clone(),
        language: None,
        injection_flag: item.injection_flag,
        injection_passages: Vec::new(),
        chunk_count: item.chunks as usize,
        chunk_p95_est_tokens: 0,
        chunk_max_est_tokens: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineOptions;
    use std::sync::Arc;

    fn engine() -> Engine {
        Engine::new_with(EngineOptions {
            embedder: Arc::new(|| None),
            reranker: Arc::new(|| None),
            embed_worker: false,
            ..Default::default()
        })
        .unwrap()
    }

    fn fixtures() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../msd-ingest/tests/fixtures/exports")
    }

    /// A talk without a job id or link, in a library kept from assistants, whose words have
    /// another hash once its language is right ("10.000" is one number in Spanish).
    #[test]
    fn a_rebuild_corrects_the_language_and_keeps_the_talk_private() {
        let dir = std::env::temp_dir().join(format!("msd-relabel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let options = || EngineOptions {
            embedder: Arc::new(|| None),
            reranker: Arc::new(|| None),
            embed_worker: false,
            ..Default::default()
        };
        let mut old = msd_ingest::ingest_bytes(
            "precios.txt",
            "[00:01] Hemos decidido subir los precios a 10.000 euros en marzo.\n\
             [00:06] El equipo de soporte tiene que contestar en un día.\n\
             [00:12] Los clientes que ya pagan se quedan con su precio.\n"
                .as_bytes(),
        )
        .unwrap()
        .transcript;
        assert_eq!(old.language.as_deref(), Some("es"));
        old.language = Some("en".into());

        let engine = Engine::open_with(&dir, options()).unwrap();
        let id = engine.store().unwrap().upsert(old.clone()).unwrap().id;
        engine.write_source(&id, &old).unwrap();
        let private = engine.create_library("Work", None, false).unwrap();
        engine.add_to_library(&private.id, &id).unwrap();

        let check = |engine: &Engine| {
            let ids = engine.rebuild_from_sources().unwrap();
            assert_eq!(ids, HashMap::from([(id.clone(), id.clone())]));
            let stored = engine.stored_transcripts();
            assert_eq!(stored.len(), 1, "no second copy");
            assert_eq!(stored[0].language.as_deref(), Some("es"));
        };
        check(&engine);
        let libraries = engine.store().unwrap().libraries_of(&id).unwrap();
        assert!(libraries.contains(&private.id));
        drop(engine);

        // The same from the files alone, after the library was damaged.
        for name in ["corpus.sqlite", "corpus.sqlite-wal", "corpus.sqlite-shm"] {
            let _ = std::fs::remove_file(dir.join(name));
        }
        let engine = Engine::open_with(&dir, options()).unwrap();
        assert_eq!(engine.transcript_count(), 0);
        check(&engine);
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_paragraph_keeps_its_words_when_the_language_is_corrected() {
        // Auto captions pasted as one block, without a full stop, in version 0.1.0.
        let mut old = msd_ingest::ingest_paste(
            &(0..400)
                .map(|n| format!("y luego el equipo número {n} decidió que los precios de la casa"))
                .collect::<Vec<_>>()
                .join(" "),
            Some("Precios"),
        )
        .unwrap()
        .transcript;
        assert_eq!(old.language.as_deref(), Some("es"));
        old.language = Some("en".into());
        let dir = std::env::temp_dir().join(format!("msd-recut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let engine = Engine::open_with(
            &dir,
            EngineOptions {
                embedder: Arc::new(|| None),
                reranker: Arc::new(|| None),
                embed_worker: false,
                ..Default::default()
            },
        )
        .unwrap();
        let id = engine.store().unwrap().upsert(old.clone()).unwrap().id;
        engine.write_source(&id, &old).unwrap();

        engine.rebuild_from_sources().unwrap();
        let parts = engine.all_chunks(&id).unwrap();
        assert!(parts.len() > 5);
        for (n, part) in parts.iter().enumerate() {
            assert!(part.text.len() > 100, "passage {n} is empty");
        }
        let hits = engine.search("equipo 250").results;
        let passage = engine
            .get_passage(&hits[0].id, crate::engine::PassageWindow::default())
            .unwrap();
        assert!(passage.text.contains("número 250 "), "{}", passage.text);
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_above_the_first_time_is_cited_as_a_line_without_one() {
        let engine = engine();
        let item = engine.import_file_bytes(
            "meeting-notes.md",
            b"# Weekly meeting\n\nWe agreed on the plan.\n\nThe budget is 3.2 million. It starts in May.\n\n\
              [10:30] Call with Ann about the contract.\n\n[10:40] Ann signs on Friday.\n",
            None,
        );
        assert_eq!(item.verdict, "imported", "{:?}", item.reason);
        let hit = &engine.search("budget million").results[0];
        assert!(hit.text.contains("3.2 million"));
        assert_eq!(hit.start_ms, None);
        assert!(hit.timestamp.contains("no timestamp"), "{}", hit.timestamp);
        for window in [
            crate::engine::PassageWindow::default(),
            crate::engine::PassageWindow {
                token_budget: 0,
                ..Default::default()
            },
        ] {
            let passage = engine.get_passage(&hit.id, window).unwrap();
            assert_eq!(passage.start_ms, None, "{}", passage.text);
            assert!(passage.text.contains("3.2 million"));
            assert!(!passage.text.contains("Ann"));
        }
        // Both parts in one answer: two sources, each with its own place.
        let context = engine
            .retrieve_for_answer("budget million contract Ann", &Default::default())
            .unwrap();
        for source in &context.sources {
            assert_eq!(
                source.start_ms.is_some(),
                source.text.contains("Ann"),
                "{}",
                source.text
            );
        }
        let call = &engine.search("contract with Ann").results[0];
        assert_eq!(call.start_ms, Some(630_000));
    }

    #[test]
    fn imports_every_export_format_and_dedups_the_same_job() {
        let engine = engine();
        let job = "job_0f1e2d3c-4b5a-4968-8776-655443322110";
        // Least rich first: each richer format of the same job upgrades in place.
        let order = ["srt", "vtt", "txt", "docx", "md", "json"];
        let mut verdicts = Vec::new();
        for ext in order {
            let name = format!("transcript-{job}.{ext}");
            let bytes = std::fs::read(fixtures().join(&name)).unwrap();
            let item = engine.import_file_bytes(&name, &bytes, None);
            assert_ne!(item.verdict, "rejected", "{name}: {:?}", item.reason);
            verdicts.push(item.verdict);
        }
        assert_eq!(verdicts[0], "imported");
        assert_eq!(engine.transcript_count(), 1, "{verdicts:?}");
        assert!(
            verdicts
                .iter()
                .skip(1)
                .all(|v| v == "upgraded" || v == "duplicate"),
            "{verdicts:?}"
        );
        let rest = std::fs::read(fixtures().join(format!("rest-{job}.json"))).unwrap();
        let item = engine.import_file_bytes(&format!("rest-{job}.json"), &rest, None);
        assert_eq!(item.verdict, "upgraded");
        let info = item.transcript.unwrap();
        assert_eq!(info.source_format, "rest_json");
        assert_eq!(info.title, "Pricing interview");
        assert_eq!(
            info.source_url.as_deref(),
            Some("https://www.youtube.com/watch?v=Abc123XyZ_0")
        );
        // Re-importing the same file again is a duplicate.
        assert_eq!(
            engine
                .import_file_bytes(&format!("rest-{job}.json"), &rest, None)
                .verdict,
            "duplicate"
        );
        // The website's "Copy as Markdown" layout of the same job (no job id in its name) is
        // recognised as the same transcript, not a second copy.
        let copy = std::fs::read(fixtures().join(format!("copy-{job}.md"))).unwrap();
        let item = engine.import_file_bytes(&format!("copy-{job}.md"), &copy, None);
        assert_eq!(item.verdict, "duplicate", "{:?}", item.reason);
        assert_eq!(engine.transcript_count(), 1);
        // The richer format's link now powers seek links.
        let hit = engine.search("pricing fee").results.remove(0);
        assert_eq!(hit.link_kind, "source");
        assert!(hit
            .link
            .starts_with("https://www.youtube.com/watch?v=Abc123XyZ_0&t="));
    }

    #[test]
    fn folders_zips_and_rejections() {
        let engine = engine();
        let items = engine.import_paths(&[fixtures()], None);
        let imported = items.iter().filter(|i| i.verdict == "imported").count();
        assert_eq!(
            imported,
            3,
            "{:?}",
            items
                .iter()
                .map(|i| (&i.file, &i.verdict))
                .collect::<Vec<_>>()
        );
        // `.expected.json` files are not transcripts: rejected with a reason, never indexed.
        assert!(items
            .iter()
            .any(|i| i.file.ends_with(".expected.json") && i.verdict == "rejected"));
        assert_eq!(engine.transcript_count(), 3);
        let bad = engine.import_file_bytes("notes.json", b"{\"hello\": 1}", None);
        assert_eq!(bad.verdict, "rejected");
        assert!(bad.reason.unwrap().contains("not a MuteScroll transcript"));
        let missing = engine.import_paths(&[PathBuf::from("Z:/no/such/file.txt")], None);
        assert_eq!(missing[0].verdict, "rejected");
    }

    #[test]
    fn paste_and_library_target() {
        let engine = engine();
        let lib = engine.create_library("Inbox", None, true).unwrap();
        let item = engine.import_paste(
            "[00:01] Pasted pricing line.\n[00:04] Another.",
            Some("Call notes"),
            Some(&lib.id),
        );
        assert_eq!(item.verdict, "imported");
        let transcript = item.transcript.unwrap();
        assert_eq!(transcript.title, "Call notes");
        assert_eq!(transcript.libraries, vec![lib.id.clone()]);
        assert_eq!(engine.transcripts(Some(&lib.id)).unwrap().len(), 1);
        let unknown = engine.import_paste("[00:01] x", None, Some("lib_missing"));
        assert_eq!(unknown.verdict, "rejected");
        assert_eq!(engine.import_paste("  ", None, None).verdict, "rejected");
    }

    #[test]
    fn untimed_text_is_cited_by_paragraph() {
        let engine = engine();
        engine.import_paste(
            "First paragraph about apples.\n\nSecond paragraph about pricing.",
            Some("Notes"),
            None,
        );
        let hit = engine.search("pricing").results.remove(0);
        // Both short paragraphs share one chunk; the citation points at the matching one.
        assert_eq!(hit.timestamp, "¶ 2, no timestamp");
        assert_eq!(hit.text, "Second paragraph about pricing.");
        assert_eq!(hit.link_kind, "reader");
    }

    #[test]
    fn a_transcript_pasted_as_one_paragraph_is_accepted_at_every_length() {
        for (language, sentence) in [
            ("en", "He says you should post one plain idea every day."),
            (
                "el",
                "Λέει ότι πρέπει να ανεβάζεις μία απλή ιδέα κάθε μέρα.",
            ),
        ] {
            let engine = engine();
            for count in 1..70usize {
                // The number keeps the texts different, so none is a duplicate of another.
                let text = (0..count)
                    .map(|i| format!("{sentence} {}", (count * 131 + i) * 7919))
                    .collect::<Vec<_>>()
                    .join(". ");
                let file = format!("{language}-{count}.txt");
                let item = engine.import_file_bytes(&file, text.as_bytes(), None);
                assert_ne!(item.verdict, "rejected", "{file}: {:?}", item.reason);
            }
        }
        // Text that cannot be split at a word is still refused, with a reason.
        let blob = engine().import_file_bytes("blob.txt", "x".repeat(9_000).as_bytes(), None);
        assert_eq!(blob.verdict, "rejected");
        assert!(blob.reason.unwrap().contains("too long to search well"));
    }

    #[test]
    fn p95_helper() {
        assert_eq!(p95(&[]), 0);
        assert_eq!(p95(&[1, 2, 3, 4, 100]), 100);
    }
}
