//! "Back up my libraries": one zip with the canonical sources, a consistent snapshot of
//! `catalog.sqlite` (settings, chatbots, chats), the libraries with their sharing switches and
//! members plus the titles renamed in the app (`libraries.json`; they live in `corpus.sqlite`,
//! which is not copied) and a manifest with sizes and SHA-256 hashes. Models are excluded;
//! `corpus.sqlite` is rebuilt from the sources on restore.
//!
//! Restore never replaces a database file. The catalog is written through SQLite's backup API
//! and the sources are imported through the open library, so the handles other threads keep
//! (the cold-start warm-up reads `corpus.sqlite` for a few seconds after the library opens, the
//! app keeps a second catalog connection) stay valid. While another connection holds a write
//! lock, restore waits and tries again ([`BusyRetry`]) instead of failing.
//!
//! Restore checks every entry before anything changes: only `manifest.json`,
//! `catalog.sqlite`, `libraries.json` and `sources/<name>.json` are accepted (no zip-slip, no
//! absolute paths, no surprises), sizes and hashes must match the manifest, and size caps stop
//! zip bombs. Callers refuse OneDrive and network folders before calling in
//! (`msd_diag::location`).

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use std::collections::{BTreeMap, HashMap};

use msd_index::{library_name_norm, CatalogStore, DEFAULT_LIBRARY_ID};
use msd_types::CanonicalTranscript;
use rusqlite::backup::NO_PROGRESS;
use rusqlite::{Connection, MAIN_DB};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::engine::Engine;

pub const MANIFEST_NAME: &str = "manifest.json";
pub const CATALOG_NAME: &str = "catalog.sqlite";
pub const LIBRARIES_NAME: &str = "libraries.json";
pub const FORMAT: &str = "mutescroll-desktop-backup";
pub const FORMAT_VERSION: u64 = 2;
/// Catalog setting prefix where chatbot profiles keep their library scope (lane L3,
/// `src-tauri/src/commands/chatbot.rs`): `chatbot.libraries.<chatbot id>` → JSON id list.
pub const CHATBOT_LIBRARIES_PREFIX: &str = "chatbot.libraries.";
const MAX_LIBRARIES_BYTES: u64 = 64 * 1024 * 1024;

/// `libraries.json`: user libraries, their sharing switches and members.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibrariesFile {
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub libraries: Vec<LibraryEntry>,
    /// Transcript id (the `sources/<id>.json` stem) → the title the user gave it in the app.
    /// Backups made before this field existed have none; older apps ignore it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub titles: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub shared: bool,
    /// "All transcripts": only its sharing switch is restored.
    #[serde(default)]
    pub is_default: bool,
    /// Transcript ids (the `sources/<id>.json` stems). Empty for "All transcripts".
    #[serde(default)]
    pub transcripts: Vec<String>,
}

/// Libraries of `engine` for the backup. `None` when the engine has no library store.
pub fn libraries_snapshot(engine: &Engine) -> Option<LibrariesFile> {
    let libraries = engine.list_libraries().ok()?;
    let mut out = Vec::with_capacity(libraries.len());
    for library in libraries {
        let transcripts = if library.is_default || library.id == DEFAULT_LIBRARY_ID {
            Vec::new()
        } else {
            engine
                .transcripts(Some(&library.id))
                .map(|list| list.into_iter().map(|t| t.id).collect())
                .unwrap_or_default()
        };
        out.push(LibraryEntry {
            is_default: library.is_default || library.id == DEFAULT_LIBRARY_ID,
            id: library.id,
            name: library.name,
            description: library.description,
            shared: library.shared,
            transcripts,
        });
    }
    Some(LibrariesFile {
        version: 1,
        libraries: out,
        titles: renamed_titles(engine),
    })
}

/// Titles renamed in the app (`title_override`), by transcript id.
fn renamed_titles(engine: &Engine) -> BTreeMap<String, String> {
    let Ok(store) = engine.store() else {
        return BTreeMap::new();
    };
    store
        .list_rows(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|row| !row.title.is_empty() && row.title != row.original_title)
        .map(|row| (row.id, row.title))
        .collect()
}

const MAX_ENTRIES: usize = 200_000;
/// Restore streams every entry to a staging file (`read_backup_staged`) and reads one source at
/// a time, so memory stays at one entry; the caps stay as they were: the catalog (libraries,
/// settings, chats) up to 512 MiB, each source up to 64 MiB (imports are capped at 50 MB a
/// file) and 2 GiB in all.
const MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// The manifest is read whole into memory: one `{name, size, sha256}` line per entry, about 150
/// bytes each, so 256 bytes for each of the 200,000 entries allowed is ample (R1-W3-07).
const MAX_MANIFEST_BYTES: u64 = MAX_ENTRIES as u64 * 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub format: String,
    pub version: u64,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub transcripts: usize,
    #[serde(default)]
    pub models_included: bool,
    #[serde(default)]
    pub files: Vec<ManifestFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSummary {
    pub path: PathBuf,
    pub transcripts: usize,
    pub catalog_included: bool,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreSummary {
    /// Transcripts read from the backup.
    pub transcripts: usize,
    /// Transcripts the library did not have yet (or that changed).
    pub imported: usize,
    /// Transcripts that failed to import, with the file name.
    pub failed: Vec<String>,
    pub catalog_restored: bool,
    /// Copy of the catalog taken just before the restore replaced it.
    pub previous_catalog: Option<PathBuf>,
    /// User libraries restored (created, or matched by id or name).
    pub libraries: usize,
    /// Titles renamed in the app that the restore brought back.
    pub titles: usize,
}

/// How long a restore keeps trying while another connection holds a file it must write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusyRetry {
    /// Give up after this long and report the error.
    pub total: Duration,
    /// Wait between tries.
    pub pause: Duration,
}

impl Default for BusyRetry {
    fn default() -> Self {
        Self {
            total: Duration::from_secs(30),
            pause: Duration::from_millis(250),
        }
    }
}

/// A SQLite busy or locked error, or a Windows sharing violation (another handle has the file).
pub fn is_busy(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "database is locked",
        "database table is locked",
        "database is busy",
        "os error 32",
        "os error 33",
        "being used by another process",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

/// Run `op` again while it fails with a busy error, until `retry.total` has passed.
fn retry_busy<T>(retry: BusyRetry, mut op: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let deadline = Instant::now() + retry.total;
    loop {
        match op() {
            Err(err) if is_busy(&err) && Instant::now() < deadline => {
                std::thread::sleep(retry.pause);
            }
            other => return other,
        }
    }
}

/// Backup schedule setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupSchedule {
    Off,
    Weekly,
    Monthly,
}

impl BackupSchedule {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "weekly" => Some(Self::Weekly),
            "monthly" => Some(Self::Monthly),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
        }
    }

    pub fn interval_ms(&self) -> Option<u64> {
        const DAY: u64 = 86_400_000;
        match self {
            Self::Off => None,
            Self::Weekly => Some(7 * DAY),
            Self::Monthly => Some(30 * DAY),
        }
    }
}

/// True when a scheduled backup should run now.
pub fn backup_due(schedule: BackupSchedule, last_ms: Option<u64>, now_ms: u64) -> bool {
    match (schedule.interval_ms(), last_ms) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(interval), Some(last)) => now_ms >= last.saturating_add(interval) || now_ms < last,
    }
}

/// File name for a scheduled backup made on `date` (`YYYY-MM-DD`).
pub fn scheduled_backup_name(date: &str) -> String {
    format!("MuteScroll Desktop backup {date}.zip")
}

/// Keep the newest `keep` scheduled backups in `dir` (names sort by date).
pub fn prune_scheduled(dir: &Path, keep: usize) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("MuteScroll Desktop backup ") && n.ends_with(".zip"))
        })
        .collect();
    found.sort();
    let mut removed = 0;
    if found.len() > keep {
        for old in &found[..found.len() - keep] {
            if fs::remove_file(old).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

/// Write a backup zip of `engine` to `dest`. The zip appears only when complete.
pub fn create_backup(engine: &Engine, dest: &Path) -> Result<BackupSummary, String> {
    let catalog = engine
        .catalog()
        .map(|catalog| catalog.path().to_path_buf())
        .filter(|path| path.is_file());
    let fallback: Vec<(String, CanonicalTranscript)> = if engine.sources_dir().is_none() {
        engine
            .list_transcripts()
            .into_iter()
            .map(|(id, _, _)| id)
            .zip(engine.stored_transcripts())
            .collect()
    } else {
        Vec::new()
    };
    // Committed pages only, so the sources and the catalog snapshot agree with the index.
    let _ = engine.checkpoint(true);
    let libraries = libraries_snapshot(engine);
    create_backup_from(
        catalog.as_deref(),
        engine.sources_dir(),
        &fallback,
        libraries.as_ref(),
        dest,
        env!("CARGO_PKG_VERSION"),
    )
}

/// Backup from explicit locations (the engine wrapper above, and tests).
pub fn create_backup_from(
    catalog_path: Option<&Path>,
    sources_dir: Option<&Path>,
    fallback: &[(String, CanonicalTranscript)],
    libraries: Option<&LibrariesFile>,
    dest: &Path,
    app_version: &str,
) -> Result<BackupSummary, String> {
    let parent = dest
        .parent()
        .ok_or_else(|| "Choose a folder for the backup.".to_string())?;
    fs::create_dir_all(parent).map_err(io_message)?;
    let partial = dest.with_extension("zip.partial");
    let snapshot = dest.with_extension("catalog.partial");
    let result = (|| {
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        let mut catalog_included = false;
        if let Some(path) = catalog_path {
            snapshot_sqlite(path, &snapshot)?;
            entries.push((
                CATALOG_NAME.to_string(),
                fs::read(&snapshot).map_err(io_message)?,
            ));
            catalog_included = true;
        }
        if let Some(libraries) = libraries {
            entries.push((
                LIBRARIES_NAME.to_string(),
                serde_json::to_vec_pretty(libraries).map_err(|err| err.to_string())?,
            ));
        }
        let mut transcripts = 0usize;
        if let Some(dir) = sources_dir.filter(|dir| dir.is_dir()) {
            let mut files: Vec<PathBuf> = fs::read_dir(dir)
                .map_err(io_message)?
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension().and_then(|e| e.to_str()) == Some("json")
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(source_name_ok)
                })
                .collect();
            files.sort();
            for path in files {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                entries.push((
                    format!("sources/{name}"),
                    fs::read(&path).map_err(io_message)?,
                ));
                transcripts += 1;
            }
        }
        for (id, transcript) in fallback {
            let name = format!("{}.json", safe_id(id));
            if entries
                .iter()
                .any(|(existing, _)| existing.ends_with(&name))
            {
                continue;
            }
            let bytes = serde_json::to_vec_pretty(transcript).map_err(|err| err.to_string())?;
            entries.push((format!("sources/{name}"), bytes));
            transcripts += 1;
        }
        let manifest = Manifest {
            format: FORMAT.to_string(),
            version: FORMAT_VERSION,
            app_version: app_version.to_string(),
            created_at: now_ms(),
            transcripts,
            models_included: false,
            files: entries
                .iter()
                .map(|(name, bytes)| ManifestFile {
                    name: name.clone(),
                    size: bytes.len() as u64,
                    sha256: sha256_hex(bytes),
                })
                .collect(),
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|err| err.to_string())?;
        {
            let file = fs::File::create(&partial).map_err(io_message)?;
            let mut zip = ZipWriter::new(file);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zip.start_file(MANIFEST_NAME, options)
                .map_err(|err| err.to_string())?;
            zip.write_all(&manifest_bytes).map_err(io_message)?;
            for (name, bytes) in &entries {
                zip.start_file(
                    name.as_str(),
                    options.large_file(bytes.len() as u64 > u32::MAX as u64),
                )
                .map_err(|err| err.to_string())?;
                zip.write_all(bytes).map_err(io_message)?;
            }
            let file = zip.finish().map_err(|err| err.to_string())?;
            file.sync_all().map_err(io_message)?;
        }
        fs::rename(&partial, dest).map_err(io_message)?;
        Ok(BackupSummary {
            path: dest.to_path_buf(),
            transcripts,
            catalog_included,
            bytes: fs::metadata(dest).map(|m| m.len()).unwrap_or(0),
        })
    })();
    let _ = fs::remove_file(&snapshot);
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

/// Consistent copy of a (WAL-mode) SQLite file: checkpoint, then the online backup API.
pub fn snapshot_sqlite(src: &Path, dest: &Path) -> Result<(), String> {
    let conn = Connection::open(src).map_err(|err| err.to_string())?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|err| err.to_string())?;
    // PASSIVE never waits for readers (a TRUNCATE would wait out the busy timeout while one
    // holds a snapshot). The backup API reads the WAL too, so the copy is complete either way.
    let _ = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
    let _ = fs::remove_file(dest);
    conn.backup(MAIN_DB, dest, NO_PROGRESS)
        .map_err(|err| format!("The catalog could not be copied: {err}"))
}

/// The checked contents of a backup zip, in memory (tests; restores stream entries to files).
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct BackupContents {
    pub manifest: Manifest,
    pub catalog: Option<Vec<u8>>,
    /// Libraries and their members (backups made before this file existed have none).
    pub libraries: Option<LibrariesFile>,
    /// (file name, bytes) for each source.
    pub sources: Vec<(String, Vec<u8>)>,
}

/// Open and check a backup, entries in memory (tests). Nothing on disk changes. Restores use
/// [`read_backup_staged`], which keeps one entry in memory at a time.
#[cfg(test)]
pub fn read_backup(src: &Path) -> Result<BackupContents, String> {
    // A counter too: tests run in parallel, and two reads in the same millisecond shared one
    // staging folder (one read's cleanup removed the other's entries: a flaky "damaged" check).
    static READS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let stage = std::env::temp_dir().join(format!(
        "msd-backup-read-{}-{}-{}",
        std::process::id(),
        now_ms(),
        READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let staged = read_backup_staged(src, &stage)?;
    let read = |path: &Path| fs::read(path).map_err(io_message);
    let catalog = match &staged.catalog {
        Some(path) => Some(read(path)?),
        None => None,
    };
    let mut sources = Vec::with_capacity(staged.sources.len());
    for (name, path) in &staged.sources {
        sources.push((name.clone(), read(path)?));
    }
    Ok(BackupContents {
        manifest: staged.manifest.clone(),
        catalog,
        libraries: staged.libraries.clone(),
        sources,
    })
}

/// A checked backup whose entries were streamed to files in a staging folder (R1-05). The
/// folder is deleted when this value is dropped.
#[derive(Debug)]
pub struct StagedBackup {
    pub manifest: Manifest,
    pub catalog: Option<PathBuf>,
    pub libraries: Option<LibrariesFile>,
    /// (file name, staged path) for each source.
    pub sources: Vec<(String, PathBuf)>,
    dir: PathBuf,
}

impl StagedBackup {
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for StagedBackup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Copies to a file while hashing and counting.
struct HashingFile {
    file: fs::File,
    hasher: Sha256,
    written: u64,
}

impl std::io::Write for HashingFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.file.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Open and check a backup, streaming each entry to `stage` (created; removed with the
/// result, or right away on an error). The caps are the same as before: the catalog up to
/// 512 MiB, each source 64 MiB, 2 GiB in all, 200,000 entries; sizes and SHA-256 are checked
/// against the manifest as the bytes arrive, so no entry is ever held in memory whole.
pub fn read_backup_staged(src: &Path, stage: &Path) -> Result<StagedBackup, String> {
    fs::create_dir_all(stage).map_err(io_message)?;
    let result = stage_entries(src, stage);
    if result.is_err() {
        let _ = fs::remove_dir_all(stage);
    }
    result
}

fn stage_entries(src: &Path, stage: &Path) -> Result<StagedBackup, String> {
    let file = fs::File::open(src).map_err(io_message)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| "This file is not a MuteScroll Desktop backup.".to_string())?;
    if archive.len() > MAX_ENTRIES {
        return Err("This backup has too many files.".to_string());
    }
    let mut manifest: Option<Manifest> = None;
    let mut catalog: Option<PathBuf> = None;
    let mut libraries_path: Option<PathBuf> = None;
    let mut sources: Vec<(String, PathBuf)> = Vec::new();
    // (entry name, size, sha256) of every staged entry except the manifest.
    let mut hashed: Vec<(String, u64, String)> = Vec::new();
    let mut total: u64 = 0;
    let mut seen: Vec<String> = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| format!("The backup is damaged: {err}"))?;
        let name = entry
            .name()
            .map_err(|_| "The backup has a file name that cannot be read.".to_string())?
            .to_string();
        if entry.is_dir() {
            if name == "sources/" {
                continue;
            }
            return Err(format!(
                "The backup has an unexpected folder: {}",
                printable(&name)
            ));
        }
        let kind = entry_kind(&name)
            .ok_or_else(|| format!("The backup has an unexpected file: {}", printable(&name)))?;
        if entry.enclosed_name().is_none() {
            return Err(format!(
                "The backup has an unsafe file path: {}",
                printable(&name)
            ));
        }
        if seen.contains(&name) {
            return Err(format!(
                "The backup lists a file twice: {}",
                printable(&name)
            ));
        }
        seen.push(name.clone());
        let declared = entry.size();
        let cap = match kind {
            EntryKind::Source => MAX_SOURCE_BYTES,
            EntryKind::Libraries => MAX_LIBRARIES_BYTES,
            EntryKind::Manifest => MAX_MANIFEST_BYTES,
            _ => MAX_ENTRY_BYTES,
        };
        if declared > cap {
            return Err(format!(
                "A file in the backup is too large: {}",
                printable(&name)
            ));
        }
        total = total.saturating_add(declared);
        if total > MAX_TOTAL_BYTES {
            return Err("This backup is too large to restore.".to_string());
        }
        let damaged = || format!("A file in the backup is damaged: {}", printable(&name));
        if kind == EntryKind::Manifest {
            // The manifest is small (its own cap, checked above) and read in memory.
            let mut bytes = Vec::new();
            (&mut entry)
                .take(declared + 1)
                .read_to_end(&mut bytes)
                .map_err(|err| format!("The backup is damaged: {err}"))?;
            if bytes.len() as u64 != declared {
                return Err(damaged());
            }
            let parsed: Manifest = serde_json::from_slice(&bytes)
                .map_err(|_| "The backup manifest could not be read.".to_string())?;
            manifest = Some(parsed);
            continue;
        }
        let staged = stage.join(format!("entry-{index:06}.bin"));
        let mut out = HashingFile {
            file: fs::File::create(&staged).map_err(io_message)?,
            hasher: Sha256::new(),
            written: 0,
        };
        std::io::copy(&mut (&mut entry).take(declared + 1), &mut out)
            .map_err(|err| format!("The backup is damaged: {err}"))?;
        std::io::Write::flush(&mut out).map_err(io_message)?;
        if out.written != declared {
            return Err(damaged());
        }
        let sha: String = out
            .hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        hashed.push((name.clone(), declared, sha));
        match kind {
            EntryKind::Manifest => {}
            EntryKind::Catalog => catalog = Some(staged),
            EntryKind::Libraries => libraries_path = Some(staged),
            EntryKind::Source => {
                let file_name = name.trim_start_matches("sources/").to_string();
                sources.push((file_name, staged));
            }
        }
    }
    let manifest = manifest.ok_or_else(|| "The backup manifest is missing.".to_string())?;
    match manifest.version {
        1 => {}
        FORMAT_VERSION => {
            if manifest.format != FORMAT {
                return Err("This file is not a MuteScroll Desktop backup.".to_string());
            }
            verify_against_manifest(&manifest, &hashed)?;
        }
        _ => {
            return Err(
                "This backup was made by a newer MuteScroll Desktop. Update the app first."
                    .to_string(),
            )
        }
    }
    if let Some(path) = &catalog {
        let mut head = [0u8; 16];
        let ok = fs::File::open(path)
            .and_then(|mut f| f.read_exact(&mut head))
            .is_ok();
        if !ok || &head != b"SQLite format 3\0" {
            return Err("The catalog in this backup is damaged.".to_string());
        }
    }
    let libraries = match libraries_path {
        Some(path) => {
            let file = fs::File::open(&path).map_err(io_message)?;
            Some(
                serde_json::from_reader::<_, LibrariesFile>(std::io::BufReader::new(file))
                    .map_err(|_| "The library list in this backup is damaged.".to_string())?,
            )
        }
        None => None,
    };
    Ok(StagedBackup {
        manifest,
        catalog,
        libraries,
        sources,
        dir: stage.to_path_buf(),
    })
}

/// Sizes and hashes measured while streaming must match the manifest, entry for entry.
fn verify_against_manifest(
    manifest: &Manifest,
    present: &[(String, u64, String)],
) -> Result<(), String> {
    if present.len() != manifest.files.len() {
        return Err("The backup does not match its manifest.".to_string());
    }
    for (name, size, sha) in present {
        let listed = manifest
            .files
            .iter()
            .find(|file| file.name == *name)
            .ok_or_else(|| "The backup does not match its manifest.".to_string())?;
        if listed.size != *size || !listed.sha256.eq_ignore_ascii_case(sha) {
            return Err(format!(
                "A file in the backup is damaged: {}",
                printable(name)
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Manifest,
    Catalog,
    Libraries,
    Source,
}

/// Only these names are accepted. Everything else (absolute paths, `..`, backslashes, drive
/// letters, alternate data streams, nested folders) is refused.
fn entry_kind(name: &str) -> Option<EntryKind> {
    match name {
        MANIFEST_NAME => Some(EntryKind::Manifest),
        CATALOG_NAME => Some(EntryKind::Catalog),
        LIBRARIES_NAME => Some(EntryKind::Libraries),
        _ => {
            let rest = name.strip_prefix("sources/")?;
            if source_name_ok(rest) {
                Some(EntryKind::Source)
            } else {
                None
            }
        }
    }
}

fn source_name_ok(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json") else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 128
        && !stem.starts_with('.')
        && !stem.contains("..")
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn safe_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    if cleaned.is_empty() {
        "transcript".to_string()
    } else {
        cleaned
    }
}

fn printable(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .take(120)
        .collect()
}

/// Restore a backup into `engine`: replace the catalog (after keeping a copy of the current
/// one in `previous_dir`), re-import every source so search is rebuilt, then bring back the
/// libraries, their sharing switches and members, and the renamed titles. Transcripts already
/// on this PC stay. Busy files are waited for ([`BusyRetry::default`]).
pub fn restore_backup(
    engine: &Engine,
    src: &Path,
    previous_dir: &Path,
) -> Result<RestoreSummary, String> {
    restore_backup_with(engine, src, previous_dir, BusyRetry::default())
}

/// [`restore_backup`] with an explicit wait for busy files.
pub fn restore_backup_with(
    engine: &Engine,
    src: &Path,
    previous_dir: &Path,
    retry: BusyRetry,
) -> Result<RestoreSummary, String> {
    // R1-05: entries are streamed to a staging folder next to the previous catalog, then read
    // back one at a time; the folder goes when `contents` is dropped.
    let stage = previous_dir.join(format!("restore-stage-{}", now_ms()));
    let contents = read_backup_staged(src, &stage)?;
    let mut summary = RestoreSummary {
        transcripts: contents.sources.len(),
        imported: 0,
        failed: Vec::new(),
        catalog_restored: false,
        previous_catalog: None,
        libraries: 0,
        titles: 0,
    };
    let live_catalog = engine
        .catalog()
        .map(|catalog| catalog.path().to_path_buf())
        .filter(|path| path.is_file());
    if let (Some(staged), Some(live)) = (&contents.catalog, live_catalog) {
        let (restored, previous) = restore_catalog_file(&live, staged, previous_dir, retry)?;
        summary.catalog_restored = restored;
        summary.previous_catalog = previous;
    }
    // Backup transcript id (the source file stem) → id in this library.
    let mut ids: HashMap<String, String> = HashMap::new();
    for (name, staged) in &contents.sources {
        let stem = name.trim_end_matches(".json").to_string();
        let Ok(bytes) = fs::read(staged) else {
            summary.failed.push(name.clone());
            continue;
        };
        let payload = match import_payload(&bytes) {
            Ok(payload) => payload,
            Err(_) => {
                summary.failed.push(name.clone());
                continue;
            }
        };
        let file_name = format!("{stem}.json");
        let item = retry_busy(retry, || {
            let item = engine.import_file_as(&file_name, &payload, None, Some(&stem));
            match item.reason.as_deref() {
                Some(reason) if item.verdict == "rejected" && is_busy(reason) => {
                    Err(reason.to_string())
                }
                _ => Ok(item),
            }
        })
        .unwrap_or_else(|reason| msd_types::api::ImportItem {
            file: file_name.clone(),
            verdict: "rejected".to_string(),
            reason: Some(reason),
            ..Default::default()
        });
        if item.verdict == "rejected" {
            summary.failed.push(name.clone());
            continue;
        }
        summary.imported += 1;
        let id = item
            .transcript
            .map(|t| t.id)
            .unwrap_or_else(|| stem.clone());
        ids.insert(stem, id);
    }
    if let Some(libraries) = &contents.libraries {
        let renamed = restore_libraries(engine, libraries, &ids)?;
        summary.libraries = libraries
            .libraries
            .iter()
            .filter(|entry| !entry.is_default)
            .count();
        if let Some(catalog) = engine.catalog() {
            remap_chatbot_libraries(catalog, &renamed);
        }
        summary.titles = restore_titles(engine, &libraries.titles, &ids);
    }
    Ok(summary)
}

/// Give restored transcripts the titles they had in the app. A transcript this PC already
/// renamed keeps its own title. Returns how many titles changed.
pub fn restore_titles(
    engine: &Engine,
    titles: &BTreeMap<String, String>,
    transcript_ids: &HashMap<String, String>,
) -> usize {
    let mut restored = 0;
    for (old, title) in titles {
        let here = transcript_ids.get(old).unwrap_or(old);
        let row = match engine.store() {
            Ok(store) => store.transcript_row(here).ok().flatten(),
            Err(_) => None,
        };
        let Some(row) = row else {
            continue;
        };
        if row.title != row.original_title || row.title == *title {
            continue;
        }
        if engine.set_transcript_title(here, Some(title)).is_ok() {
            restored += 1;
        }
    }
    restored
}

/// Recreate the libraries of a backup. A library that already exists here (same id, or the same
/// name ignoring case and accents) is reused. Returns backup library id → id here, for the ones
/// that differ.
pub fn restore_libraries(
    engine: &Engine,
    file: &LibrariesFile,
    transcript_ids: &HashMap<String, String>,
) -> Result<HashMap<String, String>, String> {
    let mut renamed = HashMap::new();
    for entry in &file.libraries {
        if entry.is_default || entry.id == DEFAULT_LIBRARY_ID {
            engine.set_library_shared(DEFAULT_LIBRARY_ID, entry.shared)?;
            continue;
        }
        let existing = engine.list_libraries()?;
        let norm = library_name_norm(&entry.name);
        let found = existing
            .iter()
            .find(|lib| lib.id == entry.id)
            .or_else(|| {
                existing
                    .iter()
                    .find(|lib| !lib.is_default && library_name_norm(&lib.name) == norm)
            })
            .map(|lib| lib.id.clone());
        let id = match found {
            Some(id) => {
                engine.set_library_shared(&id, entry.shared)?;
                id
            }
            None => {
                engine
                    .create_library(&entry.name, entry.description.as_deref(), entry.shared)?
                    .id
            }
        };
        if id != entry.id {
            renamed.insert(entry.id.clone(), id.clone());
        }
        for old in &entry.transcripts {
            let here = transcript_ids.get(old).unwrap_or(old);
            if engine.transcript(here).ok().flatten().is_some() {
                engine.add_to_library(&id, here)?;
            }
        }
    }
    Ok(renamed)
}

/// Point chatbot library scopes in the restored catalog at the libraries' ids on this PC.
fn remap_chatbot_libraries(catalog: &CatalogStore, renamed: &HashMap<String, String>) {
    if renamed.is_empty() {
        return;
    }
    let Ok(bots) = catalog.list_chatbots() else {
        return;
    };
    for bot in bots {
        let key = format!("{CHATBOT_LIBRARIES_PREFIX}{}", bot.id);
        let Some(list) = catalog
            .setting(&key)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        else {
            continue;
        };
        let mapped: Vec<String> = list
            .iter()
            .map(|id| renamed.get(id).cloned().unwrap_or_else(|| id.clone()))
            .collect();
        if mapped != list {
            if let Ok(raw) = serde_json::to_string(&mapped) {
                let _ = catalog.set_setting(&key, &raw);
            }
        }
    }
}

/// Replace the live catalog with `bytes` through SQLite's backup API, so open connections stay
/// valid. Returns whether it ran and where the previous catalog was kept.
pub fn restore_catalog(
    live: &Path,
    bytes: &[u8],
    previous_dir: &Path,
) -> Result<(bool, Option<PathBuf>), String> {
    restore_catalog_with(live, bytes, previous_dir, BusyRetry::default())
}

/// [`restore_catalog`] that waits while another connection holds the catalog. Each try is one
/// SQLite backup transaction: a try that meets a lock rolls back whole, so a retry starts clean.
pub fn restore_catalog_with(
    live: &Path,
    bytes: &[u8],
    previous_dir: &Path,
    retry: BusyRetry,
) -> Result<(bool, Option<PathBuf>), String> {
    fs::create_dir_all(previous_dir).map_err(io_message)?;
    let staged = previous_dir.join(format!("catalog-restore-{}.partial", now_ms()));
    fs::write(&staged, bytes).map_err(io_message)?;
    let result = restore_catalog_file(live, &staged, previous_dir, retry);
    let _ = fs::remove_file(&staged);
    result
}

/// [`restore_catalog_with`] from a staged file (a streamed restore never loads the catalog
/// into memory). The staged file is checked with `PRAGMA quick_check` first and left in place.
pub fn restore_catalog_file(
    live: &Path,
    staged: &Path,
    previous_dir: &Path,
    retry: BusyRetry,
) -> Result<(bool, Option<PathBuf>), String> {
    fs::create_dir_all(previous_dir).map_err(io_message)?;
    let ts = now_ms();
    let previous = previous_dir.join(format!("catalog-before-restore-{ts}.sqlite"));
    retry_busy(retry, || snapshot_sqlite(live, &previous))?;
    let staged = staged.to_path_buf();
    let result = (|| {
        let check = Connection::open(&staged).map_err(|err| err.to_string())?;
        let ok: String = check
            .query_row("PRAGMA quick_check", [], |row| row.get(0))
            .map_err(|_| "The catalog in this backup is damaged.".to_string())?;
        drop(check);
        if ok != "ok" {
            return Err("The catalog in this backup is damaged.".to_string());
        }
        retry_busy(retry, || {
            let mut conn = Connection::open(live).map_err(|err| err.to_string())?;
            // Short per try: the retry loop does the long wait.
            conn.busy_timeout(Duration::from_millis(500))
                .map_err(|err| err.to_string())?;
            conn.restore(MAIN_DB, &staged, NO_PROGRESS)
                .map_err(|err| format!("The catalog could not be restored: {err}"))
        })
    })();
    result.map(|_| (true, Some(previous)))
}

/// Canonical source JSON → MuteScroll export JSON that `msd-ingest` reads back with timings,
/// speakers, uncertain spans and the source link intact. Other JSON passes through.
fn import_payload(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let Ok(transcript) = serde_json::from_slice::<CanonicalTranscript>(bytes) else {
        return Ok(bytes.to_vec());
    };
    let language = msd_normalize::language_of_stored(
        transcript.language.as_deref(),
        &transcript.joined_text(),
    );
    let seconds = |ms: Option<u64>| ms.map(|ms| ms as f64 / 1000.0);
    let segments: Vec<Value> = transcript
        .segments
        .iter()
        .map(|segment| {
            json!({
                "start": seconds(segment.start_ms),
                "end": seconds(segment.end_ms),
                "speaker": segment.speaker,
                "text": segment.text,
            })
        })
        .collect();
    let value = json!({
        "title": transcript.title,
        "job_id": transcript.job_id,
        "metadata": {
            "title": transcript.title,
            "language": language,
            "source_url": transcript.source_url,
            "method": transcript.method,
            "platform": transcript.platform,
            "content_type": transcript.content_type,
            "duration": transcript.duration_s,
            "author": transcript.creator,
            "job_id": transcript.job_id,
        },
        "segments": segments,
        "uncertain_spans": transcript.uncertain_spans,
    });
    serde_json::to_vec(&value).map_err(|err| err.to_string())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn io_message(err: std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::PermissionDenied || err.raw_os_error() == Some(5) {
        "Windows security blocked saving to this folder. Save to Downloads instead?".to_string()
    } else {
        err.to_string()
    }
}

/// Staging a restore or a start-up recovery leaves behind when a crash, a kill or a power loss
/// cuts it short (`backups\db\restore-stage-*`, `backups\restore-check-*`,
/// `backups\db\catalog-restore-*.partial`). Run at start, before anything restores (R1-W3-08).
/// Backups, the kept catalogs and the damaged copies in `backups\corrupt` are never touched.
pub fn sweep_stale_staging(backups: &Path) -> usize {
    let db = backups.join("db");
    let mut removed = 0;
    for (dir, is_stale) in [
        (
            db.as_path(),
            (|name: &str, is_dir: bool| {
                (is_dir && name.starts_with("restore-stage-"))
                    || (!is_dir
                        && name.starts_with("catalog-restore-")
                        && name.ends_with(".partial"))
            }) as fn(&str, bool) -> bool,
        ),
        (
            backups,
            (|name: &str, is_dir: bool| is_dir && name.starts_with("restore-check-"))
                as fn(&str, bool) -> bool,
        ),
    ] {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_stale(&name, kind.is_dir()) {
                continue;
            }
            let gone = if kind.is_dir() {
                fs::remove_dir_all(entry.path())
            } else {
                fs::remove_file(entry.path())
            };
            if gone.is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "msd-backup-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const CLIP: &[u8] =
        b"[00:12] We kept the words as they were said.\n[00:20] We sold 1,250 units in 2025.\n";

    #[test]
    fn a_talk_of_an_older_backup_keeps_the_id_its_chats_point_to() {
        let root = scratch("old-id");
        let mut old = msd_ingest::ingest_bytes(
            "precios.txt",
            "[00:01] Hemos decidido subir los precios a 10.000 euros en marzo.\n\
             [00:06] Los clientes que ya pagan se quedan con su precio.\n"
                .as_bytes(),
        )
        .unwrap()
        .transcript;
        // Version 0.1.0 called it English and made its id from the English words.
        old.language = Some("en".into());
        let data = root.join("data");
        let engine = Engine::open(&data).unwrap();
        let id = engine.store().unwrap().upsert(old.clone()).unwrap().id;
        fs::create_dir_all(data.join("sources")).unwrap();
        fs::write(
            data.join("sources").join(format!("{id}.json")),
            serde_json::to_vec(&old).unwrap(),
        )
        .unwrap();
        let zip_path = root.join("backup.zip");
        create_backup(&engine, &zip_path).unwrap();

        let fresh = root.join("fresh");
        let restored = Engine::open(&fresh).unwrap();
        for _ in 0..2 {
            let outcome = restore_backup(&restored, &zip_path, &fresh.join("backups")).unwrap();
            assert!(outcome.failed.is_empty());
            let talks = restored.stored_transcripts();
            assert_eq!(talks.len(), 1);
            assert_eq!(talks[0].language.as_deref(), Some("es"));
            assert!(restored.transcript(&id).unwrap().is_some());
        }
        drop(engine);
        drop(restored);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn round_trip_keeps_transcripts_catalog_and_timings() {
        let root = scratch("roundtrip");
        let data = root.join("data");
        let mut engine = Engine::open(&data).unwrap();
        engine.import_bytes("clip.txt", CLIP).unwrap();
        engine
            .catalog()
            .unwrap()
            .set_setting("theme", "dark")
            .unwrap();
        let zip_path = root.join("out").join("backup.zip");
        let summary = create_backup(&engine, &zip_path).unwrap();
        assert_eq!(summary.transcripts, 1);
        assert!(summary.catalog_included);
        assert!(zip_path.is_file());
        assert!(!zip_path.with_extension("zip.partial").exists());

        let contents = read_backup(&zip_path).unwrap();
        assert_eq!(contents.manifest.version, FORMAT_VERSION);
        assert!(!contents.manifest.models_included);
        assert_eq!(contents.sources.len(), 1);

        // A new PC: empty data folder.
        let fresh = root.join("fresh");
        let restored = Engine::open(&fresh).unwrap();
        let outcome = restore_backup(&restored, &zip_path, &fresh.join("backups")).unwrap();
        assert_eq!(outcome.transcripts, 1);
        assert_eq!(outcome.imported, 1);
        assert!(outcome.failed.is_empty());
        assert!(outcome.catalog_restored);
        assert!(outcome.previous_catalog.as_ref().unwrap().is_file());
        assert_eq!(restored.transcript_count(), 1);
        assert_eq!(
            restored
                .catalog()
                .unwrap()
                .setting("theme")
                .unwrap()
                .as_deref(),
            Some("dark")
        );
        let segments = restored
            .read_transcript(&restored.list_transcripts()[0].0)
            .unwrap();
        assert_eq!(segments[0].start_ms, Some(12_000));
        assert!(segments[1].text.contains("1,250"));
        let response = restored.search("kept the words");
        assert!(!response.results.is_empty());
        // R1-05: the restore staged its entries next to the previous catalog and cleaned up.
        let left: Vec<String> = fs::read_dir(fresh.join("backups"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("restore-stage-") || n.ends_with(".partial"))
            .collect();
        assert!(left.is_empty(), "staging left behind: {left:?}");
        drop(engine);
        drop(restored);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn staging_left_by_a_crash_is_swept_and_nothing_else() {
        let root = scratch("sweep");
        let backups = root.join("backups");
        let db = backups.join("db");
        for dir in [
            db.join("restore-stage-1798000000000"),
            backups.join("restore-check-1798000000001"),
            backups.join("corrupt"),
        ] {
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("entry-000001.bin"), b"x").unwrap();
        }
        for file in [
            db.join("catalog-restore-1798000000002.partial"),
            db.join("catalog-before-restore-1798000000003.sqlite"),
            backups.join("MuteScroll-backup-2026-12-24.zip"),
            backups.join("restore-check-notes.txt"),
        ] {
            fs::write(&file, b"keep?").unwrap();
        }
        assert_eq!(sweep_stale_staging(&backups), 3);
        assert!(!db.join("restore-stage-1798000000000").exists());
        assert!(!backups.join("restore-check-1798000000001").exists());
        assert!(!db.join("catalog-restore-1798000000002.partial").exists());
        assert!(db
            .join("catalog-before-restore-1798000000003.sqlite")
            .is_file());
        assert!(backups.join("MuteScroll-backup-2026-12-24.zip").is_file());
        assert!(backups.join("corrupt").join("entry-000001.bin").is_file());
        assert!(
            backups.join("restore-check-notes.txt").is_file(),
            "only folders of that name"
        );
        assert_eq!(sweep_stale_staging(&backups), 0);
        assert_eq!(sweep_stale_staging(&root.join("missing")), 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_staged_read_streams_entries_to_files_and_removes_them() {
        let root = scratch("staged");
        let data = root.join("data");
        let mut engine = Engine::open(&data).unwrap();
        engine.import_bytes("clip.txt", CLIP).unwrap();
        engine.import_bytes("two.txt", CLIP_TWO).unwrap();
        let zip_path = root.join("backup.zip");
        create_backup(&engine, &zip_path).unwrap();
        let stage = root.join("stage");
        let staged = read_backup_staged(&zip_path, &stage).unwrap();
        assert_eq!(staged.sources.len(), 2);
        // corpus.sqlite (and its query cache) is rebuilt from the sources, never backed up.
        assert!(staged.manifest.files.iter().all(|f| f.name == CATALOG_NAME
            || f.name == LIBRARIES_NAME
            || f.name.starts_with("sources/")));
        for (name, path) in &staged.sources {
            let listed = staged
                .manifest
                .files
                .iter()
                .find(|f| f.name == format!("sources/{name}"))
                .unwrap();
            assert_eq!(fs::metadata(path).unwrap().len(), listed.size);
            assert!(path.starts_with(&stage));
        }
        assert!(staged.catalog.as_ref().unwrap().is_file());
        drop(staged);
        assert!(!stage.exists(), "the staging folder goes with the value");
        // A damaged backup leaves no staging folder behind.
        let bad = root.join("bad.zip");
        fs::write(&bad, b"not a zip").unwrap();
        assert!(read_backup_staged(&bad, &root.join("stage2")).is_err());
        assert!(!root.join("stage2").exists());
        drop(engine);
        let _ = fs::remove_dir_all(root);
    }

    const CLIP_TWO: &[u8] = b"[00:05] Second talk about the harbour.\n[00:09] It opened in 1998.\n";

    #[test]
    fn libraries_members_sharing_and_chatbot_scope_survive_a_restore() {
        let root = scratch("libraries");
        let engine = Engine::open(root.join("data")).unwrap();
        let first = engine.import_file_bytes("clip.txt", CLIP, None);
        let second = engine.import_file_bytes("harbour.txt", CLIP_TWO, None);
        let first_id = first.transcript.unwrap().id;
        let second_id = second.transcript.unwrap().id;
        let research = engine
            .create_library("Research", Some("Interviews"), false)
            .unwrap();
        engine.add_to_library(&research.id, &second_id).unwrap();
        engine
            .set_library_shared(DEFAULT_LIBRARY_ID, false)
            .unwrap();
        engine
            .set_transcript_title(&first_id, Some("Founders' talk"))
            .unwrap();
        let catalog = engine.catalog().unwrap();
        let key = format!("{CHATBOT_LIBRARIES_PREFIX}ask-my-transcripts");
        catalog
            .save_chatbot(&msd_index::ChatbotRecord::default_profile())
            .unwrap();
        catalog
            .set_setting(&key, &serde_json::to_string(&[&research.id]).unwrap())
            .unwrap();
        let zip_path = root.join("backup.zip");
        create_backup(&engine, &zip_path).unwrap();
        let contents = read_backup(&zip_path).unwrap();
        let listed = contents.libraries.as_ref().unwrap();
        let entry = listed
            .libraries
            .iter()
            .find(|l| l.name == "Research")
            .unwrap();
        assert_eq!(entry.transcripts, vec![second_id.clone()]);
        assert!(!entry.shared);
        // Only the renamed transcript is listed, with the title from the app.
        assert_eq!(
            listed.titles,
            BTreeMap::from([(first_id.clone(), "Founders' talk".to_string())])
        );
        assert!(contents
            .manifest
            .files
            .iter()
            .any(|f| f.name == LIBRARIES_NAME));

        // A new PC: the library comes back with a new id, its member, its sharing switch, and the
        // chatbot that searched it now points at the new id.
        let fresh = Engine::open(root.join("fresh")).unwrap();
        let outcome = restore_backup(&fresh, &zip_path, &root.join("prev")).unwrap();
        assert_eq!(outcome.imported, 2);
        assert_eq!(outcome.libraries, 1);
        assert_eq!(outcome.titles, 1);
        assert_eq!(
            fresh.transcript(&first_id).unwrap().unwrap().title,
            "Founders' talk"
        );
        assert_ne!(
            fresh.transcript(&second_id).unwrap().unwrap().title,
            "Founders' talk"
        );
        let libs = fresh.list_libraries().unwrap();
        let all = libs.iter().find(|l| l.id == DEFAULT_LIBRARY_ID).unwrap();
        assert!(!all.shared);
        let back = libs.iter().find(|l| l.name == "Research").unwrap();
        assert!(!back.shared);
        assert_eq!(back.description.as_deref(), Some("Interviews"));
        let members: Vec<String> = fresh
            .transcripts(Some(&back.id))
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(members, vec![second_id.clone()]);
        assert!(fresh.transcript(&first_id).unwrap().is_some());
        let scope: Vec<String> =
            serde_json::from_str(&fresh.catalog().unwrap().setting(&key).unwrap().unwrap())
                .unwrap();
        assert_eq!(scope, vec![back.id.clone()]);

        // Restoring again onto the same PC reuses the library instead of failing on the name,
        // and a title this PC gave the transcript since then stays.
        fresh
            .set_transcript_title(&first_id, Some("Renamed here"))
            .unwrap();
        let again = restore_backup(&fresh, &zip_path, &root.join("prev")).unwrap();
        assert!(again.failed.is_empty());
        assert_eq!(again.titles, 0);
        assert_eq!(
            fresh.transcript(&first_id).unwrap().unwrap().title,
            "Renamed here"
        );
        let count = fresh
            .list_libraries()
            .unwrap()
            .iter()
            .filter(|l| l.name == "Research")
            .count();
        assert_eq!(count, 1);
        drop(engine);
        drop(fresh);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn busy_errors_are_recognised() {
        for busy in [
            "The catalog could not be restored: database is locked",
            "database table is locked",
            "The process cannot access the file because it is being used by another process. (os error 32)",
        ] {
            assert!(is_busy(busy), "{busy}");
        }
        assert!(!is_busy("The catalog in this backup is damaged."));
        assert!(!is_busy("No transcript lines were found in this file."));
    }

    /// Restore right after the library opens (the cold-start warm-up thread still reading
    /// `corpus.sqlite`), with a reader holding a snapshot of both databases for the whole
    /// restore and writers holding the catalog for 2.5 s (longer than one try of the catalog
    /// copy) and the corpus for 8.5 s (the first import try gives up after the library's own
    /// 5 s busy timeout). The restore waits for them instead of failing.
    #[test]
    fn restore_waits_for_busy_databases_while_the_library_is_open() {
        use rusqlite::OpenFlags;
        use std::sync::mpsc;
        let root = scratch("busy");
        let source = Engine::open(root.join("data")).unwrap();
        let first = source.import_file_bytes("clip.txt", CLIP, None);
        let first_id = first.transcript.unwrap().id;
        source
            .catalog()
            .unwrap()
            .set_setting("theme", "dark")
            .unwrap();
        let zip_path = root.join("backup.zip");
        create_backup(&source, &zip_path).unwrap();
        drop(source);

        let here = root.join("fresh");
        // `Engine::open` starts the warm-up thread (embed_worker is on by default).
        let target = Engine::open(&here).unwrap();
        assert!(crate::engine::EngineOptions::default().embed_worker);
        let corpus = msd_types::paths::corpus_db(&here);
        let catalog = msd_types::paths::catalog_db(&here);
        let reader_flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let corpus_reader = Connection::open_with_flags(&corpus, reader_flags).unwrap();
        corpus_reader.execute_batch("BEGIN").unwrap();
        let _: i64 = corpus_reader
            .query_row("SELECT COUNT(*) FROM transcript", [], |row| row.get(0))
            .unwrap();
        let catalog_reader = Connection::open_with_flags(&catalog, reader_flags).unwrap();
        catalog_reader.execute_batch("BEGIN").unwrap();
        let _: i64 = catalog_reader
            .query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))
            .unwrap();

        let (ready_tx, ready_rx) = mpsc::channel();
        let mut holders = Vec::new();
        for (path, hold_ms) in [(catalog.clone(), 2_500u64), (corpus.clone(), 8_500u64)] {
            let ready = ready_tx.clone();
            holders.push(std::thread::spawn(move || {
                let conn = Connection::open(&path).unwrap();
                conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                ready.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(hold_ms));
                conn.execute_batch("COMMIT").unwrap();
            }));
        }
        ready_rx.recv().unwrap();
        ready_rx.recv().unwrap();

        let started = Instant::now();
        let retry = BusyRetry {
            total: Duration::from_secs(30),
            pause: Duration::from_millis(100),
        };
        let outcome = restore_backup_with(&target, &zip_path, &root.join("prev"), retry).unwrap();
        let waited = started.elapsed();
        for holder in holders {
            holder.join().unwrap();
        }
        assert!(outcome.catalog_restored);
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        assert_eq!(outcome.imported, 1);
        assert!(
            waited >= Duration::from_millis(8_400),
            "restore returned after {waited:?}, before the corpus lock was released"
        );
        assert!(target.transcript(&first_id).unwrap().is_some());
        assert_eq!(
            target
                .catalog()
                .unwrap()
                .setting("theme")
                .unwrap()
                .as_deref(),
            Some("dark")
        );
        assert!(!target.search("kept the words").results.is_empty());

        // With no time to wait, the same lock is reported instead of hanging.
        let holder = Connection::open(&catalog).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let quick = BusyRetry {
            total: Duration::ZERO,
            pause: Duration::from_millis(10),
        };
        let err = restore_backup_with(&target, &zip_path, &root.join("prev"), quick).unwrap_err();
        assert!(is_busy(&err), "{err}");
        holder.execute_batch("COMMIT").unwrap();
        drop(holder);
        drop(corpus_reader);
        drop(catalog_reader);
        drop(target);
        let _ = fs::remove_dir_all(root);
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn a_catalog_declared_larger_than_the_cap_is_refused_before_it_is_read() {
        let root = scratch("cap");
        let zip_path = root.join("big.zip");
        write_zip(
            &zip_path,
            &[
                ("manifest.json", br#"{"version":1}"#),
                (CATALOG_NAME, b"SQLite format 3\0tiny"),
            ],
        );
        let mut bytes = fs::read(&zip_path).unwrap();
        // Patch the central-directory record of the catalog to claim 600 MiB.
        let needle = CATALOG_NAME.as_bytes();
        let record = (0..bytes.len() - 46)
            .find(|&i| {
                bytes[i..i + 4] == *b"PK\x01\x02"
                    && bytes.get(i + 46..i + 46 + needle.len()) == Some(needle)
            })
            .unwrap();
        let huge = (600u32 * 1024 * 1024).to_le_bytes();
        bytes[record + 24..record + 28].copy_from_slice(&huge);
        fs::write(&zip_path, &bytes).unwrap();
        let err = read_backup(&zip_path).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_manifest_declared_larger_than_its_cap_is_refused_before_it_is_read() {
        let root = scratch("manifest-cap");
        let zip_path = root.join("big-manifest.zip");
        write_zip(
            &zip_path,
            &[
                ("manifest.json", br#"{"version":1}"#),
                (CATALOG_NAME, b"SQLite format 3\0tiny"),
            ],
        );
        let mut bytes = fs::read(&zip_path).unwrap();
        let needle = b"manifest.json";
        let record = (0..bytes.len() - 46)
            .find(|&i| {
                bytes[i..i + 4] == *b"PK\x01\x02"
                    && bytes.get(i + 46..i + 46 + needle.len()) == Some(&needle[..])
            })
            .unwrap();
        // Over the manifest cap, far under the catalog's 512 MiB.
        let size = (MAX_MANIFEST_BYTES as u32 + 1).to_le_bytes();
        bytes[record + 24..record + 28].copy_from_slice(&size);
        fs::write(&zip_path, &bytes).unwrap();
        let stage = root.join("stage");
        let err = read_backup_staged(&zip_path, &stage).err().unwrap();
        assert!(err.contains("too large"), "{err}");
        const { assert!(MAX_MANIFEST_BYTES < MAX_ENTRY_BYTES / 8) };
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_zip_slip_and_unexpected_entries() {
        let root = scratch("slip");
        let manifest = br#"{"version":1}"#;
        for bad in [
            "../evil.json",
            "sources/../../evil.json",
            "/abs.json",
            "C:/Windows/evil.json",
            "sources\\..\\evil.json",
            "sources/a/b.json",
            "sources/evil.exe",
            "sources/x.json:stream",
            "run.bat",
        ] {
            let zip_path = root.join("bad.zip");
            write_zip(&zip_path, &[("manifest.json", manifest), (bad, b"{}")]);
            let err = read_backup(&zip_path).unwrap_err();
            assert!(
                err.contains("unexpected") || err.contains("unsafe"),
                "{bad}: {err}"
            );
        }
        let zip_path = root.join("nomanifest.zip");
        write_zip(&zip_path, &[("sources/a.json", b"{}")]);
        assert!(read_backup(&zip_path).unwrap_err().contains("manifest"));
        let not_zip = root.join("not.zip");
        fs::write(&not_zip, b"hello").unwrap();
        assert!(read_backup(&not_zip)
            .unwrap_err()
            .contains("not a MuteScroll"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_tampered_files_and_newer_versions() {
        let root = scratch("tamper");
        let data = root.join("data");
        let mut engine = Engine::open(&data).unwrap();
        engine.import_bytes("clip.txt", CLIP).unwrap();
        let good = root.join("good.zip");
        create_backup(&engine, &good).unwrap();
        let contents = read_backup(&good).unwrap();
        let manifest = serde_json::to_vec(&contents.manifest).unwrap();
        let catalog = contents.catalog.clone().unwrap();
        let libraries = {
            let mut archive = ZipArchive::new(fs::File::open(&good).unwrap()).unwrap();
            let mut entry = archive.by_name(LIBRARIES_NAME).unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            bytes
        };
        let (source_name, source) = contents.sources[0].clone();
        let mut changed = source.clone();
        changed[10] ^= 1;
        let tampered = root.join("tampered.zip");
        write_zip(
            &tampered,
            &[
                ("manifest.json", &manifest),
                ("catalog.sqlite", &catalog),
                (LIBRARIES_NAME, &libraries),
                (&format!("sources/{source_name}"), &changed),
            ],
        );
        assert!(read_backup(&tampered).unwrap_err().contains("damaged"));

        let mut edited = libraries.clone();
        edited.push(b' ');
        let libraries_changed = root.join("libraries-changed.zip");
        write_zip(
            &libraries_changed,
            &[
                ("manifest.json", &manifest),
                ("catalog.sqlite", &catalog),
                (LIBRARIES_NAME, &edited),
                (&format!("sources/{source_name}"), &source),
            ],
        );
        assert!(read_backup(&libraries_changed)
            .unwrap_err()
            .contains("damaged"));

        let extra = root.join("extra.zip");
        write_zip(
            &extra,
            &[
                ("manifest.json", &manifest),
                ("catalog.sqlite", &catalog),
                (LIBRARIES_NAME, &libraries),
                (&format!("sources/{source_name}"), &source),
                ("sources/added.json", b"{}"),
            ],
        );
        assert!(read_backup(&extra).unwrap_err().contains("manifest"));

        let newer = root.join("newer.zip");
        write_zip(&newer, &[("manifest.json", br#"{"version":9}"#)]);
        assert!(read_backup(&newer).unwrap_err().contains("newer"));
        drop(engine);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_version_one_backups_still_restore() {
        let root = scratch("legacy");
        let transcript = msd_ingest::ingest_bytes("clip.txt", CLIP)
            .unwrap()
            .transcript;
        let source = serde_json::to_vec_pretty(&transcript).unwrap();
        let zip_path = root.join("legacy.zip");
        write_zip(
            &zip_path,
            &[
                ("sources/0000.json", &source),
                (
                    "manifest.json",
                    br#"{"version":1,"created_at":1,"transcripts":1,"models_included":false}"#,
                ),
            ],
        );
        let engine = Engine::open(root.join("data")).unwrap();
        let outcome = restore_backup(&engine, &zip_path, &root.join("prev")).unwrap();
        assert_eq!(outcome.imported, 1);
        assert_eq!(outcome.libraries, 0);
        assert_eq!(engine.transcript_count(), 1);
        drop(engine);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn schedule_rules() {
        let day = 86_400_000;
        assert!(!backup_due(BackupSchedule::Off, None, 10 * day));
        assert!(backup_due(BackupSchedule::Weekly, None, 10 * day));
        assert!(!backup_due(
            BackupSchedule::Weekly,
            Some(10 * day),
            16 * day
        ));
        assert!(backup_due(BackupSchedule::Weekly, Some(10 * day), 17 * day));
        assert!(!backup_due(
            BackupSchedule::Monthly,
            Some(10 * day),
            39 * day
        ));
        assert!(backup_due(
            BackupSchedule::Monthly,
            Some(10 * day),
            40 * day
        ));
        // A clock that went backwards runs a backup rather than waiting for years.
        assert!(backup_due(BackupSchedule::Weekly, Some(40 * day), 10 * day));
        assert_eq!(
            BackupSchedule::parse("weekly"),
            Some(BackupSchedule::Weekly)
        );
        assert_eq!(BackupSchedule::parse("daily"), None);
        let root = scratch("prune");
        for d in 1..=7 {
            fs::write(
                root.join(scheduled_backup_name(&format!("2026-12-0{d}"))),
                b"z",
            )
            .unwrap();
        }
        fs::write(root.join("mine.zip"), b"z").unwrap();
        assert_eq!(prune_scheduled(&root, 5), 2);
        assert!(root.join("mine.zip").exists());
        assert!(!root.join(scheduled_backup_name("2026-12-01")).exists());
        let _ = fs::remove_dir_all(root);
    }
}
