//! Integrity at start and self-heal (ULTRAPLAN 7.7, R3-M9), for group SH's start self-test.
//!
//! Order at start, before [`crate::Engine::open`]:
//! 1. `let unclean = integrity::mark_running(root);` (true when the last run did not exit
//!    cleanly; call [`mark_clean_exit`] on a normal shutdown).
//! 2. `let report = integrity::quick_check(root, budget);` (`PRAGMA quick_check` on
//!    `corpus.sqlite` and `catalog.sqlite`, stopped at `budget`; plan: only after an unclean
//!    exit, inside the 2 s start budget).
//! 3. `let recovery = integrity::recover(root, &report, &extra_backup_dirs)?;` moves a corrupt
//!    file to `backups\corrupt\`. A corrupt catalog is replaced by the newest good backup (a
//!    catalog snapshot in `backups\db\` or a backup zip), else the app starts with a fresh one.
//!    A corrupt corpus is rebuilt from `sources\`.
//! 4. Open the engine, then (on a background thread when `recovery.corpus_rebuild`)
//!    `integrity::finish_recovery(&engine, &recovery)`: keyword search comes back first (every
//!    source re-indexed), vectors follow from the embed worker, and libraries, sharing and
//!    renamed titles saved from the damaged file are put back.
//!
//! `recovery.notice_kind` and `notice(lang)` give the user-facing line in English or Greek.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

use crate::backup::{read_backup_staged, LibrariesFile, LibraryEntry};
use crate::engine::Engine;

/// Health of one database file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    Ok,
    /// Not there yet (a first start).
    Missing,
    /// `quick_check` did not finish inside the budget: not known to be damaged.
    Unknown,
    /// Damaged: the first problem SQLite reported.
    Corrupt(String),
}

impl Health {
    pub fn is_corrupt(&self) -> bool {
        matches!(self, Self::Corrupt(_))
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Missing => "missing",
            Self::Unknown => "unknown",
            Self::Corrupt(_) => "corrupt",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrityReport {
    pub corpus: Health,
    pub catalog: Health,
    pub took_ms: u64,
}

/// What [`recover`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recovery {
    /// The corpus was moved aside and must be rebuilt from `sources\` ([`finish_recovery`]).
    pub corpus_rebuild: bool,
    pub corpus_moved_to: Option<PathBuf>,
    pub catalog_moved_to: Option<PathBuf>,
    /// The backup the catalog came back from.
    pub catalog_restored_from: Option<PathBuf>,
    /// `YYYY-MM-DD` of that backup.
    pub catalog_backup_date: Option<String>,
    /// No good backup was found: the app starts with a fresh catalog.
    pub catalog_fresh: bool,
    /// Libraries, sharing and titles read from the damaged corpus (as much as was readable).
    pub salvage: LibrariesFile,
    /// `corpus_rebuilding`, `catalog_restored`, `catalog_fresh` (the catalog wins when both
    /// happened), or `None` when nothing was wrong.
    pub notice_kind: Option<String>,
}

impl Recovery {
    /// The notice for the user, English or Greek (`el`). Empty when nothing happened.
    pub fn notice(&self, lang: &str) -> String {
        let el = lang == "el";
        let date = self.catalog_backup_date.clone().unwrap_or_default();
        match self.notice_kind.as_deref() {
            Some("catalog_restored") => {
                if el {
                    format!("Το αρχείο ρυθμίσεων και συνομιλιών είχε φθαρεί. Επαναφέρθηκε από το αντίγραφο ασφαλείας της {date}. Το φθαρμένο αρχείο φυλάχτηκε στον φάκελο backups\\corrupt.")
                } else {
                    format!("The settings and chats file was damaged. It was restored from the backup of {date}. The damaged file was kept in backups\\corrupt.")
                }
            }
            Some("catalog_fresh") => {
                if el {
                    "Το αρχείο ρυθμίσεων και συνομιλιών είχε φθαρεί και δεν βρέθηκε αντίγραφο ασφαλείας. Η εφαρμογή ξεκινά με νέες ρυθμίσεις· οι απομαγνητοφωνήσεις σας είναι ασφαλείς. Το φθαρμένο αρχείο φυλάχτηκε στον φάκελο backups\\corrupt.".to_string()
                } else {
                    "The settings and chats file was damaged and no backup was found. The app starts with fresh settings; your transcripts are safe. The damaged file was kept in backups\\corrupt.".to_string()
                }
            }
            Some("corpus_rebuilding") => {
                if el {
                    "Ξαναχτίζεται η αναζήτηση για τις βιβλιοθήκες σας.".to_string()
                } else {
                    "Rebuilding search for your libraries".to_string()
                }
            }
            _ => String::new(),
        }
    }
}

const RUNNING_MARKER: &str = ".msd-running";

/// Write the "app is running" marker. Returns true when the previous run left it (an unclean
/// exit: crash, power loss, killed process).
pub fn mark_running(data_root: &Path) -> bool {
    let marker = data_root.join(RUNNING_MARKER);
    let unclean = marker.is_file();
    let _ = fs::create_dir_all(data_root);
    let _ = fs::write(&marker, now_ms().to_string());
    unclean
}

/// Remove the marker on a normal shutdown.
pub fn mark_clean_exit(data_root: &Path) {
    let _ = fs::remove_file(data_root.join(RUNNING_MARKER));
}

/// `PRAGMA quick_check` on both databases, stopped at `budget` in all (the corpus gets what the
/// catalog leaves). A file that cannot be opened as a database counts as corrupt.
pub fn quick_check(data_root: &Path, budget: Duration) -> IntegrityReport {
    let started = Instant::now();
    let catalog = check_file(&msd_types::paths::catalog_db(data_root), budget);
    let left = budget.saturating_sub(started.elapsed());
    let corpus = check_file(&msd_types::paths::corpus_db(data_root), left);
    IntegrityReport {
        corpus,
        catalog,
        took_ms: started.elapsed().as_millis() as u64,
    }
}

/// `PRAGMA quick_check` on one file, interrupted at `budget`.
pub fn check_file(path: &Path, budget: Duration) -> Health {
    if !path.is_file() {
        return Health::Missing;
    }
    if fs::metadata(path).map(|m| m.len()).unwrap_or(0) == 0 {
        // SQLite treats an empty file as a new database.
        return Health::Ok;
    }
    let mut conn = match Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(conn) => conn,
        Err(err) => return Health::Corrupt(err.to_string()),
    };
    let deadline = Instant::now() + budget;
    let stopped = Arc::new(AtomicBool::new(false));
    let flag = stopped.clone();
    let _ = conn.progress_handler(
        1_000,
        Some(move || {
            let over = Instant::now() > deadline;
            if over {
                flag.store(true, Ordering::SeqCst);
            }
            over
        }),
    );
    let rows: Result<Vec<String>, rusqlite::Error> = (|| {
        let mut stmt = conn.prepare("PRAGMA quick_check(5)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect()
    })();
    match rows {
        Ok(rows) if rows.len() == 1 && rows[0] == "ok" => Health::Ok,
        Ok(rows) => Health::Corrupt(rows.join("; ").chars().take(300).collect()),
        Err(_) if stopped.load(Ordering::SeqCst) => Health::Unknown,
        Err(err) => Health::Corrupt(err.to_string()),
    }
}

/// Move corrupt files aside and restore what can be restored (see the module docs). Healthy,
/// missing and unknown files are left alone. `extra_backup_dirs` are other folders with backup
/// zips (the scheduled-backup folder).
pub fn recover(
    data_root: &Path,
    report: &IntegrityReport,
    extra_backup_dirs: &[PathBuf],
) -> Result<Recovery, String> {
    let mut recovery = Recovery::default();
    let corrupt_dir = msd_types::paths::backups_dir(data_root).join("corrupt");
    let stamp = now_ms();
    if report.corpus.is_corrupt() {
        let corpus = msd_types::paths::corpus_db(data_root);
        recovery.salvage = salvage(&corpus);
        recovery.corpus_moved_to = Some(move_aside(&corpus, &corrupt_dir, "corpus", stamp)?);
        prune_corrupt(&corrupt_dir, "corpus-", 1);
        recovery.corpus_rebuild = true;
        recovery.notice_kind = Some("corpus_rebuilding".into());
    }
    if report.catalog.is_corrupt() {
        let catalog = msd_types::paths::catalog_db(data_root);
        recovery.catalog_moved_to = Some(move_aside(&catalog, &corrupt_dir, "catalog", stamp)?);
        prune_corrupt(&corrupt_dir, "catalog-", 5);
        match restore_newest_catalog(data_root, &catalog, extra_backup_dirs)? {
            Some((from, date)) => {
                recovery.catalog_restored_from = Some(from);
                recovery.catalog_backup_date = Some(date);
                recovery.notice_kind = Some("catalog_restored".into());
            }
            None => {
                recovery.catalog_fresh = true;
                recovery.notice_kind = Some("catalog_fresh".into());
            }
        }
    }
    Ok(recovery)
}

/// After [`recover`] moved a corrupt corpus aside: re-index every source (keyword search works
/// as each one lands; the embed worker adds vectors afterwards), then put back the libraries,
/// their members and sharing, and the renamed titles saved from the damaged file. Returns the
/// number of transcripts re-indexed.
pub fn finish_recovery(engine: &Engine, recovery: &Recovery) -> Result<usize, String> {
    if !recovery.corpus_rebuild {
        return Ok(0);
    }
    let count = engine.rebuild_from_sources()?;
    let ids: HashMap<String, String> = HashMap::new();
    if !recovery.salvage.libraries.is_empty() {
        crate::backup::restore_libraries(engine, &recovery.salvage, &ids)?;
    }
    crate::backup::restore_titles(engine, &recovery.salvage.titles, &ids);
    Ok(count)
}

/// Libraries, members, sharing switches and renamed titles: whatever of them the damaged file
/// still reads. Every query is tried on its own; a failing one just saves less.
fn salvage(corpus: &Path) -> LibrariesFile {
    let mut out = LibrariesFile {
        version: 1,
        ..Default::default()
    };
    let Ok(conn) = Connection::open_with_flags(
        corpus,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return out;
    };
    let libraries: Vec<(String, String, Option<String>, bool)> = conn
        .prepare("SELECT id, name, description, shared FROM library")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, i64>(3)? != 0,
                ))
            })?
            .collect()
        })
        .unwrap_or_default();
    let members: Vec<(String, String)> = conn
        .prepare("SELECT library_id, transcript_id FROM library_transcript")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .unwrap_or_default();
    for (id, name, description, shared) in libraries {
        let is_default = id == msd_index::DEFAULT_LIBRARY_ID;
        let transcripts = if is_default {
            Vec::new()
        } else {
            members
                .iter()
                .filter(|(lib, _)| *lib == id)
                .map(|(_, t)| t.clone())
                .collect()
        };
        out.libraries.push(LibraryEntry {
            id,
            name,
            description,
            shared,
            is_default,
            transcripts,
        });
    }
    let titles: BTreeMap<String, String> = conn
        .prepare("SELECT id, title_override FROM transcript WHERE title_override IS NOT NULL")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .unwrap_or_default();
    out.titles = titles;
    out
}

/// Move `db` and its `-wal` / `-shm` files into `dir` as `<label>-<stamp>.sqlite[-wal|-shm]`.
fn move_aside(db: &Path, dir: &Path, label: &str, stamp: u64) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    let target = dir.join(format!("{label}-{stamp}.sqlite"));
    for suffix in ["", "-wal", "-shm"] {
        let from = PathBuf::from(format!("{}{suffix}", db.display()));
        if !from.exists() {
            continue;
        }
        let to = PathBuf::from(format!("{}{suffix}", target.display()));
        if fs::rename(&from, &to).is_err() {
            // Another volume or a locked file: copy, then remove.
            fs::copy(&from, &to).map_err(|err| err.to_string())?;
            fs::remove_file(&from).map_err(|err| err.to_string())?;
        }
    }
    Ok(target)
}

/// Keep the newest `keep` moved-aside files with this prefix (a corpus can be large).
fn prune_corrupt(dir: &Path, prefix: &str, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".sqlite"))
        })
        .collect();
    found.sort();
    if found.len() > keep {
        for old in &found[..found.len() - keep] {
            for suffix in ["", "-wal", "-shm"] {
                let _ = fs::remove_file(format!("{}{suffix}", old.display()));
            }
        }
    }
}

/// Candidates, newest first: catalog snapshots in `backups\db\` (`*.sqlite`) and backup zips
/// in `backups\` and `extra`. The first one whose catalog passes `quick_check` is copied in.
fn restore_newest_catalog(
    data_root: &Path,
    catalog: &Path,
    extra: &[PathBuf],
) -> Result<Option<(PathBuf, String)>, String> {
    let backups = msd_types::paths::backups_dir(data_root);
    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut dirs = vec![backups.join("db"), backups.clone()];
    dirs.extend(extra.iter().cloned());
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            if !matches!(ext.as_deref(), Some("sqlite") | Some("zip")) || !path.is_file() {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            candidates.push((modified, path));
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let stage = backups.join(format!("restore-check-{}", now_ms()));
    for (modified, path) in candidates {
        let is_zip = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        let restored = if is_zip {
            match read_backup_staged(&path, &stage) {
                Ok(staged) => match &staged.catalog {
                    Some(file) if check_file(file, Duration::from_secs(10)) == Health::Ok => {
                        fs::copy(file, catalog).is_ok()
                    }
                    _ => false,
                },
                Err(_) => false,
            }
        } else {
            check_file(&path, Duration::from_secs(10)) == Health::Ok
                && fs::copy(&path, catalog).is_ok()
        };
        if restored {
            let _ = fs::remove_dir_all(&stage);
            return Ok(Some((path, date_of(modified))));
        }
    }
    let _ = fs::remove_dir_all(&stage);
    Ok(None)
}

/// `YYYY-MM-DD` (UTC) of a file time.
fn date_of(time: SystemTime) -> String {
    let days = time
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or(0) as i64;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Howard Hinnant's days-to-civil algorithm.
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineOptions;
    use std::sync::Arc as StdArc;

    fn scratch(tag: &str) -> PathBuf {
        let base = std::env::var_os("MSD_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!(
            "msd-integrity-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn options() -> EngineOptions {
        EngineOptions {
            embedder: StdArc::new(|| None),
            reranker: StdArc::new(|| None),
            embed_worker: false,
            ..Default::default()
        }
    }

    const TALK: &[u8] =
        b"Harbour talk\n[00:05] The harbour opened in 1998.\n[00:12] Ships came every week.\n";

    /// Overwrite the middle of a file with garbage (a torn write).
    fn damage(path: &Path) {
        let mut bytes = fs::read(path).unwrap();
        let len = bytes.len();
        assert!(len > 8192, "file big enough to damage ({len})");
        for b in &mut bytes[4096..len.min(4096 * 3)] {
            *b = 0xA5;
        }
        fs::write(path, bytes).unwrap();
    }

    fn checkpoint_and_close(root: &Path) {
        let engine = Engine::open_with(root, options()).unwrap();
        engine.checkpoint(true).unwrap();
        drop(engine);
    }

    #[test]
    fn healthy_and_missing_files_are_left_alone() {
        let root = scratch("ok");
        assert_eq!(
            quick_check(&root, Duration::from_secs(2)).corpus,
            Health::Missing
        );
        {
            let mut engine = Engine::open_with(&root, options()).unwrap();
            engine.import_bytes("talk.txt", TALK).unwrap();
        }
        let report = quick_check(&root, Duration::from_secs(5));
        assert_eq!(report.corpus, Health::Ok);
        assert_eq!(report.catalog, Health::Ok);
        let recovery = recover(&root, &report, &[]).unwrap();
        assert_eq!(recovery, Recovery::default());
        assert_eq!(recovery.notice("en"), "");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn the_unclean_exit_marker_works() {
        let root = scratch("marker");
        assert!(!mark_running(&root));
        assert!(mark_running(&root), "a second start without a clean exit");
        mark_clean_exit(&root);
        assert!(!mark_running(&root));
        mark_clean_exit(&root);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_zero_budget_is_unknown_not_corrupt() {
        let root = scratch("budget");
        {
            let mut engine = Engine::open_with(&root, options()).unwrap();
            for i in 0..30 {
                let text = format!("Talk {i}\n[00:05] Line one of talk {i} about the harbour.\n[00:12] Line two {i}.\n");
                engine
                    .import_bytes(&format!("t{i}.txt"), text.as_bytes())
                    .unwrap();
            }
        }
        checkpoint_and_close(&root);
        let health = check_file(&msd_types::paths::corpus_db(&root), Duration::ZERO);
        assert_eq!(health, Health::Unknown);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_corrupt_corpus_is_moved_aside_and_rebuilt_with_its_libraries() {
        let root = scratch("corpus");
        let talk_id;
        {
            let mut engine = Engine::open_with(&root, options()).unwrap();
            for i in 0..40 {
                let text = format!("Talk {i}\n[00:05] Line one of talk {i} about the harbour.\n[00:12] Line two of talk {i}.\n");
                engine
                    .import_bytes(&format!("t{i}.txt"), text.as_bytes())
                    .unwrap();
            }
            let report = engine.import_bytes("talk.txt", TALK).unwrap();
            let _ = report;
            talk_id = engine
                .list_transcripts()
                .into_iter()
                .find(|(_, title, _)| title == "Harbour talk")
                .unwrap()
                .0;
            let lib = engine.create_library("Ports", None, false).unwrap();
            engine.add_to_library(&lib.id, &talk_id).unwrap();
            engine
                .set_transcript_title(&talk_id, Some("My harbour talk"))
                .unwrap();
            engine.checkpoint(true).unwrap();
        }
        // Salvage needs the library pages readable: damage only the FTS/segment area by
        // overwriting the tail half of the file.
        let corpus = msd_types::paths::corpus_db(&root);
        let mut bytes = fs::read(&corpus).unwrap();
        let len = bytes.len();
        for b in &mut bytes[len / 2..] {
            *b = 0x5A;
        }
        fs::write(&corpus, bytes).unwrap();
        let report = quick_check(&root, Duration::from_secs(10));
        assert!(report.corpus.is_corrupt(), "{:?}", report.corpus);
        assert_eq!(report.catalog, Health::Ok);
        let recovery = recover(&root, &report, &[]).unwrap();
        assert!(recovery.corpus_rebuild);
        assert!(recovery.corpus_moved_to.as_ref().unwrap().is_file());
        assert!(!corpus.exists());
        assert_eq!(recovery.notice_kind.as_deref(), Some("corpus_rebuilding"));
        assert_eq!(
            recovery.notice("en"),
            "Rebuilding search for your libraries"
        );
        assert!(recovery.notice("el").contains("αναζήτηση"));
        let engine = Engine::open_with(&root, options()).unwrap();
        let count = finish_recovery(&engine, &recovery).unwrap();
        assert_eq!(count, 41);
        assert!(!engine.search("harbour opened").results.is_empty());
        // The library table sits in the first pages, so it is still readable.
        assert!(recovery.salvage.libraries.iter().any(|l| l.name == "Ports"));
        let ports = engine
            .list_libraries()
            .unwrap()
            .into_iter()
            .find(|l| l.name == "Ports")
            .expect("the library came back");
        assert!(!ports.shared);
        assert_eq!(ports.transcript_count, 1);
        if recovery.salvage.titles.contains_key(&talk_id) {
            assert_eq!(
                engine.transcript(&talk_id).unwrap().unwrap().title,
                "My harbour talk"
            );
        }
        drop(engine);
        assert_eq!(
            quick_check(&root, Duration::from_secs(10)).corpus,
            Health::Ok
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_corrupt_catalog_comes_back_from_the_newest_good_backup_or_starts_fresh() {
        let root = scratch("catalog");
        {
            let engine = Engine::open_with(&root, options()).unwrap();
            let catalog = engine.catalog().unwrap();
            for i in 0..400 {
                catalog
                    .set_setting(&format!("k{i}"), &"x".repeat(200))
                    .unwrap();
            }
            catalog.set_setting("theme", "dark").unwrap();
            engine.checkpoint(true).unwrap();
            // A catalog snapshot in backups\db (what migrations and restores leave there).
            let db = msd_types::paths::backups_dir(&root).join("db");
            fs::create_dir_all(&db).unwrap();
            crate::backup::snapshot_sqlite(
                catalog.path(),
                &db.join("catalog-before-restore-1.sqlite"),
            )
            .unwrap();
        }
        let catalog_path = msd_types::paths::catalog_db(&root);
        let _ = fs::remove_file(format!("{}-wal", catalog_path.display()));
        damage(&catalog_path);
        let report = quick_check(&root, Duration::from_secs(10));
        assert!(report.catalog.is_corrupt(), "{:?}", report.catalog);
        let recovery = recover(&root, &report, &[]).unwrap();
        assert!(recovery.catalog_moved_to.as_ref().unwrap().is_file());
        assert!(recovery
            .catalog_restored_from
            .as_ref()
            .unwrap()
            .ends_with("catalog-before-restore-1.sqlite"));
        assert_eq!(recovery.notice_kind.as_deref(), Some("catalog_restored"));
        let date = recovery.catalog_backup_date.clone().unwrap();
        assert!(recovery.notice("en").contains(&date));
        assert!(recovery.notice("el").contains(&date));
        let engine = Engine::open_with(&root, options()).unwrap();
        assert_eq!(
            engine
                .catalog()
                .unwrap()
                .setting("theme")
                .unwrap()
                .as_deref(),
            Some("dark")
        );
        drop(engine);

        // Damage it again with no good backup left: a fresh catalog.
        fs::remove_dir_all(msd_types::paths::backups_dir(&root).join("db")).unwrap();
        damage(&catalog_path);
        let _ = fs::remove_file(format!("{}-wal", catalog_path.display()));
        let report = quick_check(&root, Duration::from_secs(10));
        assert!(report.catalog.is_corrupt());
        let recovery = recover(&root, &report, &[]).unwrap();
        assert!(recovery.catalog_fresh);
        assert_eq!(recovery.notice_kind.as_deref(), Some("catalog_fresh"));
        assert!(recovery.notice("el").contains("ασφαλείς"));
        let engine = Engine::open_with(&root, options()).unwrap();
        assert_eq!(engine.catalog().unwrap().setting("theme").unwrap(), None);
        drop(engine);
        let corrupt = msd_types::paths::backups_dir(&root).join("corrupt");
        let kept = fs::read_dir(&corrupt).unwrap().flatten().count();
        assert!(kept >= 2, "both damaged catalogs were kept");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn civil_dates_are_right() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_811), (2026, 12, 24));
    }
}
