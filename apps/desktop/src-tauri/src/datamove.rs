//! "Move data" (Repair and Storage, plan 6.2 and 6.8): move the whole data folder (libraries,
//! catalog, chats, sources, logs, backups, and the models when they live inside it) to another
//! local folder.
//!
//! It happens in two steps, so no database is open while files move:
//! 1. [`request`] checks the target (a local folder on this PC, not OneDrive or a network drive,
//!    not inside or around the current folder, empty or already ours, with room to spare) and
//!    writes `state\move-data.json`. The app then restarts.
//! 2. At the next start, before logging or any database opens, [`run_pending`] copies every
//!    file, checks each size, writes the data marker, records the folder as `DataRoot` under
//!    `HKCU\<key>` (the value the installer, the uninstaller and the bridge already read), and
//!    only then deletes the old files. On any failure the old folder stays in use and the
//!    partial copy is removed. The outcome is kept in `state\move-data-result.json` for the UI.
//!    A copy that the PC cut short (power loss) is known by its note [`COPYING_FILE`]: the next
//!    move there clears it first.
//!
//! Models moved separately (Settings → Storage) stay where they are. Assistant entries point at
//! the bridge in the old `bin` folder, so Connect shows "Needs repair" for them afterwards.
//!
//! Outside `%LOCALAPPDATA%` the new folder gets a private DACL (this user, SYSTEM,
//! Administrators) before anything is copied in: on another drive it would otherwise inherit
//! `Authenticated Users: Modify`, and other accounts could read the transcripts or replace the
//! bridge and the runtime (R1-W3-01). A folder another account owns is refused.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const REQUEST_FILE: &str = "move-data.json";
const RESULT_FILE: &str = "move-data-result.json";
/// In the target while files are copied into it: the folder they come from, and when.
const COPYING_FILE: &str = ".mutescroll-desktop-copying";
/// The same note in `state` of that folder. A new library at the old path (Windows installed
/// again) does not have it, and is no origin of the copy.
const ORIGIN_FILE: &str = "move-data-copying.txt";
/// In `state` of the old folder, locked while its files are copied: a second start waits.
const LOCK_FILE: &str = "move-data.lock";
/// Room left on the target after the copy.
const SPARE_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveRequest {
    pub target: String,
    pub requested_at: u64,
    /// The copy that asked; the move waits until it has exited.
    #[serde(default)]
    pub pid: u32,
}

/// What the UI shows after a move (`kind` is a stable id for the page's own text).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveResult {
    pub ok: bool,
    #[serde(default)]
    pub kind: Option<String>,
    pub from: String,
    pub to: String,
    pub files: u64,
    pub bytes: u64,
    /// Old files that could not be deleted (for example a bridge an assistant still runs).
    #[serde(default)]
    pub left_behind: u64,
    pub at: u64,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Lower-case, `\\?\`-free form of the longest existing prefix of `path`, for comparisons.
fn resolved(path: &Path) -> String {
    let mut existing = path.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                existing = parent.to_path_buf();
            }
            _ => break,
        }
    }
    let mut full = std::fs::canonicalize(&existing).unwrap_or(existing);
    for name in rest.into_iter().rev() {
        full.push(name);
    }
    let text = full.to_string_lossy().replace('/', "\\");
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_string();
    text.trim_end_matches('\\').to_lowercase()
}

/// `a` and `b` are the same folder, or one holds the other.
pub fn nested(a: &Path, b: &Path) -> bool {
    let (a, b) = (resolved(a), resolved(b));
    a == b || a.starts_with(&format!("{b}\\")) || b.starts_with(&format!("{a}\\"))
}

/// Every file under `root` (iterative), with its size.
fn files_under(root: &Path) -> std::io::Result<Vec<(PathBuf, u64)>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(entry.path());
            } else {
                out.push((entry.path(), entry.metadata()?.len()));
            }
        }
    }
    Ok(out)
}

/// Bytes the move copies.
pub fn data_size(root: &Path) -> u64 {
    files_under(root)
        .map(|files| files.iter().map(|(_, size)| size).sum())
        .unwrap_or(0)
}

/// Whether a folder already holds a library, chats or backups: a move there would write over them.
/// Models, logs or an empty data folder of ours do not count.
fn holds_library(target: &Path) -> bool {
    let has_files = |dir: &str| {
        std::fs::read_dir(target.join(dir)).is_ok_and(|mut entries| entries.next().is_some())
    };
    msd_types::paths::corpus_db(target).exists()
        || msd_types::paths::catalog_db(target).exists()
        || has_files("sources")
        || has_files("backups")
}

/// Whether `target` holds what an earlier move from `root` copied before the PC cut it short.
fn is_unfinished_copy(target: &Path, root: &Path) -> bool {
    let origin = std::fs::read(root.join("state").join(ORIGIN_FILE)).unwrap_or_default();
    !origin.is_empty() && std::fs::read(target.join(COPYING_FILE)).is_ok_and(|note| note == origin)
}

/// Leaves the notes that [`is_unfinished_copy`] compares, on the disk before the first file.
fn start_copy(target: &Path, root: &Path) -> std::io::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let note = format!("{}\n{}\n", root.display(), now.as_nanos());
    for path in [
        root.join("state").join(ORIGIN_FILE),
        target.join(COPYING_FILE),
    ] {
        let mut file = std::fs::File::create(path)?;
        std::io::Write::write_all(&mut file, note.as_bytes())?;
        file.sync_all()?;
    }
    Ok(())
}

/// The copy is whole. Its note is emptied on the disk itself before the old files go: if a power
/// loss brought the note back, the next move there would clear the only library.
fn finish_copy(target: &Path) -> std::io::Result<()> {
    let note = target.join(COPYING_FILE);
    std::fs::File::create(&note)?.sync_all()?;
    let _ = std::fs::remove_file(note);
    Ok(())
}

/// Remove the library files of an unfinished copy. The originals are all still in the old folder
/// (it has the same note), and none of these were there before that move began
/// ([`holds_library`]). Left where they are, a talk deleted since would come back with them.
fn clear_unfinished_copy(target: &Path) -> std::io::Result<()> {
    for db in [
        msd_types::paths::corpus_db(target),
        msd_types::paths::catalog_db(target),
    ] {
        for suffix in ["", "-wal", "-shm"] {
            let mut file = db.clone().into_os_string();
            file.push(suffix);
            match std::fs::remove_file(&file) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
                _ => {}
            }
        }
    }
    for dir in ["sources", "backups"] {
        match std::fs::remove_dir_all(target.join(dir)) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    Ok(())
}

/// Check a move target and record the request. `free_bytes` is the target drive's free space.
pub fn request(
    state_dir: &Path,
    current_root: &Path,
    target: &Path,
    free_bytes: Option<u64>,
) -> Result<(), &'static str> {
    if !target.is_absolute() {
        return Err("not_local");
    }
    if msd_diag::location_problem(target).is_some() {
        return Err("not_local");
    }
    if nested(current_root, target) {
        return Err("nested");
    }
    let ours = msd_components::datafolder::has_marker(target);
    if !ours && !msd_components::datafolder::is_empty_or_missing(target) {
        return Err("not_empty");
    }
    let unfinished = is_unfinished_copy(target, current_root);
    if holds_library(target) && !unfinished {
        return Err("has_library");
    }
    if !msd_components::acl::owned_by_this_user(target) {
        return Err("not_owner");
    }
    let there = if unfinished { data_size(target) } else { 0 };
    let needed = data_size(current_root).saturating_sub(there) + SPARE_BYTES;
    if free_bytes.is_some_and(|free| free < needed) {
        return Err("disk_full");
    }
    let request = MoveRequest {
        target: target.display().to_string(),
        requested_at: now_secs(),
        pid: std::process::id(),
    };
    std::fs::create_dir_all(state_dir).map_err(|_| "io")?;
    let bytes = serde_json::to_vec_pretty(&request).map_err(|_| "io")?;
    std::fs::write(state_dir.join(REQUEST_FILE), bytes).map_err(|_| "io")?;
    Ok(())
}

pub fn pending(state_dir: &Path) -> Option<MoveRequest> {
    std::fs::read(state_dir.join(REQUEST_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

pub fn cancel(state_dir: &Path) {
    let _ = std::fs::remove_file(state_dir.join(REQUEST_FILE));
}

/// The last move's outcome, once (the UI shows it, then it is cleared).
pub fn take_result(state_dir: &Path) -> Option<MoveResult> {
    let path = state_dir.join(RESULT_FILE);
    let result = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let _ = std::fs::remove_file(path);
    result
}

fn write_result(state_dir: &Path, result: &MoveResult) {
    let _ = std::fs::create_dir_all(state_dir);
    if let Ok(bytes) = serde_json::to_vec_pretty(result) {
        let _ = std::fs::write(state_dir.join(RESULT_FILE), bytes);
    }
}

/// Remove empty folders under `root` (deepest first), then `root` itself when empty.
fn remove_empty_dirs(root: &Path) {
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    stack.push(entry.path());
                }
            }
        }
        dirs.push(dir);
    }
    for dir in dirs.into_iter().rev() {
        let _ = std::fs::remove_dir(dir);
    }
}

/// Run a pending move from `root` (start of the app, nothing open yet). Returns the folder to use
/// from now on: the new one after a good move, else `root`. `reg_key` is the app's key under
/// `HKEY_CURRENT_USER` (tests pass a throw-away key).
pub fn run_pending(root: &Path, reg_key: &str) -> PathBuf {
    // The folder in use is no unfinished copy, whatever stopped the move that made it.
    let _ = std::fs::remove_file(root.join(COPYING_FILE));
    let state_dir = root.join("state");
    // Where the data is after another start of the app moved it.
    let moved_by_another = || recorded_root(reg_key).unwrap_or_else(|| root.to_path_buf());
    let Some(request) = pending(&state_dir) else {
        // The app was started again while an earlier start still copies: what is added to the
        // old folder now would stay behind there.
        let Ok(lock) = std::fs::File::open(state_dir.join(LOCK_FILE)) else {
            return root.to_path_buf();
        };
        let _ = lock.lock();
        return moved_by_another();
    };
    // The copy that asked restarts the app: wait until it has closed its databases.
    if request.pid != std::process::id()
        && !msd_diag::system::wait_for_exit(request.pid, std::time::Duration::from_secs(30))
    {
        // Still running (for example a second launch right now): try again at a later start.
        return root.to_path_buf();
    }
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(state_dir.join(LOCK_FILE));
    let Ok(lock) = lock else {
        return root.to_path_buf();
    };
    let _ = lock.lock();
    if pending(&state_dir).is_none() {
        return moved_by_another();
    }
    // Never run twice, even if this start crashes half way.
    cancel(&state_dir);
    let target = PathBuf::from(&request.target);
    let mut result = MoveResult {
        from: root.display().to_string(),
        to: target.display().to_string(),
        at: now_secs(),
        ..MoveResult::default()
    };
    let fail = |mut result: MoveResult, kind: &str| {
        result.ok = false;
        result.kind = Some(kind.to_string());
        write_result(&state_dir, &result);
        tracing::warn!(
            kind,
            "data folder move did not finish; the old folder stays in use"
        );
        root.to_path_buf()
    };
    if nested(root, &target) {
        return fail(result, "nested");
    }
    let ours = msd_components::datafolder::has_marker(&target);
    let was_empty = msd_components::datafolder::is_empty_or_missing(&target);
    if !ours && !was_empty {
        return fail(result, "not_empty");
    }
    // Checked when it was asked for too, but the folder may have changed since.
    if is_unfinished_copy(&target, root) {
        if clear_unfinished_copy(&target).is_err() {
            return fail(result, "io");
        }
    } else if holds_library(&target) {
        return fail(result, "has_library");
    }
    let mut files = match files_under(root) {
        Ok(files) => files,
        Err(_) => return fail(result, "io"),
    };
    // The move's own files stay with the old folder.
    let own = [ORIGIN_FILE, LOCK_FILE].map(|name| state_dir.join(name));
    files.retain(|(path, _)| !own.contains(path));
    let mut copied: Vec<PathBuf> = Vec::new();
    let mut copy_all = || -> Result<(u64, u64), &'static str> {
        std::fs::create_dir_all(&target).map_err(|_| "io")?;
        if !msd_components::acl::owned_by_this_user(&target) {
            return Err("not_owner");
        }
        // Private before the first file lands, so every copy inherits it (on a drive that keeps
        // permissions; FAT32 and exFAT keep none).
        if !msd_components::acl::under_local_app_data(&target)
            && msd_components::acl::supports_acls(&target)
        {
            msd_components::acl::make_private(&target).map_err(|_| "io")?;
        }
        msd_components::datafolder::mark(&target, true).map_err(|_| "io")?;
        start_copy(&target, root).map_err(|_| "io")?;
        let (mut count, mut bytes) = (0u64, 0u64);
        for (path, size) in &files {
            let relative = path.strip_prefix(root).map_err(|_| "io")?;
            let dest = target.join(relative);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|_| "io")?;
            }
            // What a failed move takes back: only files that were not there before it.
            if !dest.exists() {
                copied.push(dest.clone());
            }
            let written = std::fs::copy(path, &dest).map_err(|e| {
                if e.raw_os_error() == Some(112) {
                    "disk_full"
                } else {
                    "io"
                }
            })?;
            if written != *size || std::fs::metadata(&dest).map(|m| m.len()).ok() != Some(*size) {
                return Err("io");
            }
            // On the disk, not only in memory: the original goes when all are copied.
            if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&dest) {
                file.sync_all().map_err(|_| "io")?;
            }
            count += 1;
            bytes += size;
        }
        Ok((count, bytes))
    };
    let outcome = copy_all();
    let (count, bytes) = match outcome {
        Ok(done) => done,
        Err(kind) => {
            for file in &copied {
                let _ = std::fs::remove_file(file);
            }
            let _ = std::fs::remove_file(target.join(COPYING_FILE));
            if was_empty {
                let _ = std::fs::remove_file(target.join(msd_components::datafolder::DATA_MARKER));
                remove_empty_dirs(&target);
            }
            return fail(result, kind);
        }
    };
    if msd_diag::reg::write_string(
        reg_key,
        msd_diag::reg::DATA_ROOT_VALUE,
        &target.display().to_string(),
    )
    .is_err()
    {
        for file in &copied {
            let _ = std::fs::remove_file(file);
        }
        let _ = std::fs::remove_file(target.join(COPYING_FILE));
        if was_empty {
            let _ = std::fs::remove_file(target.join(msd_components::datafolder::DATA_MARKER));
            remove_empty_dirs(&target);
        }
        return fail(result, "io");
    }
    // The copy is complete and recorded: now the old files go.
    let finished = finish_copy(&target).is_ok();
    let mut left = 0u64;
    for (path, _) in &files {
        if !finished || std::fs::remove_file(path).is_err() {
            left += 1;
        }
    }
    let _ = std::fs::remove_file(root.join(msd_components::datafolder::DATA_MARKER));
    drop(lock);
    if finished {
        for file in own {
            let _ = std::fs::remove_file(file);
        }
    }
    remove_empty_dirs(root);
    result.ok = true;
    result.files = count;
    result.bytes = bytes;
    result.left_behind = left;
    write_result(&target.join("state"), &result);
    tracing::info!(files = count, left_behind = left, "data folder moved");
    target
}

/// A data folder outside `%LOCALAPPDATA%` (moved by an earlier version, or its permissions
/// changed since) is made private again at start. Quiet when it already is.
pub fn protect_root(root: &Path) -> Result<bool, String> {
    if msd_components::acl::under_local_app_data(root)
        || !msd_components::acl::supports_acls(root)
        || msd_components::acl::is_private(root)
        || !msd_components::acl::owned_by_this_user(root)
    {
        return Ok(false);
    }
    msd_components::acl::make_private(root).map(|_| true)
}

/// The moved data folder recorded under `HKCU\<key>`, if it still holds our marker.
pub fn recorded_root(reg_key: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(msd_diag::reg::read_string(
        reg_key,
        msd_diag::reg::DATA_ROOT_VALUE,
    )?);
    msd_components::datafolder::has_marker(&dir).then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("MSD_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(format!(
            "msd-move-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn seed(root: &Path) {
        for (rel, body) in [
            ("catalog.sqlite", "catalog"),
            ("corpus.sqlite", "corpus"),
            ("sources/t1.json", "{\"title\":\"Ψωμί\"}"),
            ("logs/app.2026-12-24.log", "log"),
            ("components/models/answers.gguf", "model bytes"),
        ] {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
    }

    #[test]
    fn targets_are_checked_before_anything_moves() {
        let root = scratch("check-root");
        seed(&root);
        let state = root.join("state");
        assert_eq!(
            request(&state, &root, &root.join("inside"), None),
            Err("nested")
        );
        assert_eq!(
            request(&state, &root, root.parent().unwrap(), None),
            Err("nested")
        );
        assert_eq!(
            request(&state, &root, Path::new("relative"), None),
            Err("not_local")
        );
        let busy = scratch("check-busy");
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join("someone else's.txt"), "x").unwrap();
        assert_eq!(request(&state, &root, &busy, None), Err("not_empty"));
        // A data folder of an earlier install: ours, and full of the user's things.
        let earlier = scratch("check-earlier");
        for rel in [
            "corpus.sqlite",
            "catalog.sqlite",
            "sources/t.json",
            "backups/b.zip",
        ] {
            let file = earlier.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            msd_components::datafolder::mark(&earlier, true).unwrap();
            std::fs::write(&file, "earlier").unwrap();
            assert_eq!(
                request(&state, &root, &earlier, Some(u64::MAX)),
                Err("has_library"),
                "{rel}"
            );
            std::fs::remove_dir_all(&earlier).unwrap();
        }
        // Only models of ours: nothing of the user's to lose.
        std::fs::create_dir_all(earlier.join("components/models")).unwrap();
        std::fs::write(earlier.join("components/models/answers.gguf"), "x").unwrap();
        msd_components::datafolder::mark(&earlier, true).unwrap();
        request(&state, &root, &earlier, Some(u64::MAX)).unwrap();
        cancel(&state);
        let target = scratch("check-target");
        assert_eq!(request(&state, &root, &target, Some(10)), Err("disk_full"));
        assert!(pending(&state).is_none());
        request(&state, &root, &target, Some(u64::MAX)).unwrap();
        assert_eq!(
            pending(&state).unwrap().target,
            target.display().to_string()
        );
        cancel(&state);
        assert!(pending(&state).is_none());
        for dir in [root, busy, earlier] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_library_that_is_in_the_folder_by_the_next_start_is_not_overwritten() {
        let key = format!(
            r"Software\MuteScroll\DesktopTest-kept-{}",
            std::process::id()
        );
        let root = scratch("kept-root");
        seed(&root);
        let target = scratch("kept-target");
        request(&root.join("state"), &root, &target, Some(u64::MAX)).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        msd_components::datafolder::mark(&target, true).unwrap();
        std::fs::write(target.join("catalog.sqlite"), "years of chats").unwrap();
        assert_eq!(run_pending(&root, &key), root);
        let result = take_result(&root.join("state")).unwrap();
        assert_eq!(result.kind.as_deref(), Some("has_library"));
        assert_eq!(
            std::fs::read_to_string(target.join("catalog.sqlite")).unwrap(),
            "years of chats"
        );
        assert_eq!(recorded_root(&key), None);
        for dir in [root, target] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_move_the_pc_cut_short_can_be_asked_for_again() {
        let key = format!(
            r"Software\MuteScroll\DesktopTest-again-{}",
            std::process::id()
        );
        let root = scratch("again-root");
        seed(&root);
        let target = scratch("again-target");
        std::fs::create_dir_all(target.join("sources")).unwrap();
        msd_components::datafolder::mark(&target, true).unwrap();
        for rel in [
            "catalog.sqlite",
            "corpus.sqlite-wal",
            "sources/deleted.json",
        ] {
            std::fs::write(target.join(rel), "half").unwrap();
        }
        let state = root.join("state");
        // Without the note, or with one of another folder, it is somebody's library.
        assert_eq!(
            request(&state, &root, &target, Some(u64::MAX)),
            Err("has_library")
        );
        std::fs::create_dir_all(&state).unwrap();
        start_copy(&target, &root).unwrap();
        std::fs::write(state.join(ORIGIN_FILE), "another move").unwrap();
        assert_eq!(
            request(&state, &root, &target, Some(u64::MAX)),
            Err("has_library")
        );
        // Nor when the folder it came from is a new one at the same place.
        std::fs::remove_file(state.join(ORIGIN_FILE)).unwrap();
        assert_eq!(
            request(&state, &root, &target, Some(u64::MAX)),
            Err("has_library")
        );
        start_copy(&target, &root).unwrap();
        request(&state, &root, &target, Some(u64::MAX)).unwrap();
        assert_eq!(run_pending(&root, &key), target);
        assert_eq!(
            std::fs::read_to_string(target.join("catalog.sqlite")).unwrap(),
            "catalog"
        );
        for gone in [
            "corpus.sqlite-wal",
            "sources/deleted.json",
            COPYING_FILE,
            "state/move-data-copying.txt",
            "state/move-data.lock",
        ] {
            assert!(!target.join(gone).exists(), "{gone}");
        }
        assert!(!root.exists());
        // An emptied note names no folder.
        std::fs::write(target.join(COPYING_FILE), "").unwrap();
        assert!(!is_unfinished_copy(&target, &root));
        // A library in use is never taken for a copy.
        std::fs::write(target.join(COPYING_FILE), "x").unwrap();
        assert_eq!(run_pending(&target, &key), target);
        assert!(!target.join(COPYING_FILE).exists());
        msd_diag::reg::delete_test_key(&key).unwrap();
        let _ = std::fs::remove_dir_all(target);
    }

    #[test]
    fn a_start_during_the_move_waits_for_the_new_folder() {
        let key = format!(
            r"Software\MuteScroll\DesktopTest-second-{}",
            std::process::id()
        );
        let root = scratch("second-root");
        seed(&root);
        let target = scratch("second-target");
        std::fs::create_dir_all(&target).unwrap();
        msd_components::datafolder::mark(&target, true).unwrap();
        // The first start holds the lock and has taken the request.
        std::fs::create_dir_all(root.join("state")).unwrap();
        let copying = std::fs::File::create(root.join("state").join(LOCK_FILE)).unwrap();
        copying.lock().unwrap();
        let second = {
            let (root, key) = (root.clone(), key.clone());
            std::thread::spawn(move || run_pending(&root, &key))
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!second.is_finished(), "it waits");
        msd_diag::reg::write_string(
            &key,
            msd_diag::reg::DATA_ROOT_VALUE,
            &target.display().to_string(),
        )
        .unwrap();
        drop(copying);
        assert_eq!(second.join().unwrap(), target);
        msd_diag::reg::delete_test_key(&key).unwrap();
        // A lock file that a power loss left behind holds nobody up.
        assert_eq!(run_pending(&root, &key), root);
        for dir in [root, target] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_pending_move_copies_everything_records_the_folder_and_clears_the_old_one() {
        let key = format!(
            r"Software\MuteScroll\DesktopTest-move-{}",
            std::process::id()
        );
        let root = scratch("run-root");
        seed(&root);
        let target = scratch("run-target");
        request(&root.join("state"), &root, &target, Some(u64::MAX)).unwrap();
        let next = run_pending(&root, &key);
        assert_eq!(next, target);
        for rel in [
            "catalog.sqlite",
            "corpus.sqlite",
            "sources/t1.json",
            "logs/app.2026-12-24.log",
            "components/models/answers.gguf",
        ] {
            assert!(target.join(rel).is_file(), "{rel} moved");
        }
        assert_eq!(
            std::fs::read_to_string(target.join("sources/t1.json")).unwrap(),
            "{\"title\":\"Ψωμί\"}"
        );
        assert!(msd_components::datafolder::has_marker(&target));
        assert!(!root.exists(), "the old folder is gone");
        // Outside %LOCALAPPDATA% the moved folder and what is in it are private (R1-W3-01).
        #[cfg(windows)]
        if !msd_components::acl::under_local_app_data(&target) {
            assert!(msd_components::acl::is_private(&target));
            for rel in ["catalog.sqlite", "components/models/answers.gguf"] {
                let sddl = msd_components::acl::dacl_sddl(&target.join(rel)).unwrap();
                for group in [";AU)", ";BU)", ";WD)"] {
                    assert!(!sddl.contains(group), "{rel}: {sddl}");
                }
            }
            assert_eq!(protect_root(&target), Ok(false), "already private");
        } else {
            eprintln!(
                "scratch folder is under %LOCALAPPDATA%: the private-folder checks were skipped"
            );
        }
        assert_eq!(recorded_root(&key), Some(target.clone()));
        let result = take_result(&target.join("state")).unwrap();
        assert!(result.ok);
        assert_eq!(result.files, 5);
        assert_eq!(result.left_behind, 0);
        assert!(take_result(&target.join("state")).is_none(), "shown once");
        // Nothing pending: a normal start keeps its folder.
        assert_eq!(run_pending(&target, &key), target);
        msd_diag::reg::delete_test_key(&key).unwrap();
        assert_eq!(recorded_root(&key), None);
        let _ = std::fs::remove_dir_all(target);
    }

    #[cfg(windows)]
    #[test]
    fn a_data_folder_on_another_drive_is_made_private_at_start() {
        let root = scratch("protect");
        seed(&root);
        if msd_components::acl::under_local_app_data(&root) {
            eprintln!("scratch folder is under %LOCALAPPDATA%: nothing to protect");
            let _ = std::fs::remove_dir_all(root);
            return;
        }
        let was_private = msd_components::acl::is_private(&root);
        assert_eq!(protect_root(&root), Ok(!was_private));
        assert!(msd_components::acl::is_private(&root));
        let sddl = msd_components::acl::dacl_sddl(&root.join("sources/t1.json")).unwrap();
        assert!(!sddl.contains(";AU)") && !sddl.contains(";BU)"), "{sddl}");
        assert_eq!(protect_root(&root), Ok(false), "quiet the second time");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_another_account_owns_is_refused() {
        // System32 belongs to TrustedInstaller; a new folder belongs to this user.
        let system32 = Path::new(r"C:\Windows\System32");
        assert!(!msd_components::acl::owned_by_this_user(system32));
        let mine = scratch("owner");
        std::fs::create_dir_all(&mine).unwrap();
        assert!(msd_components::acl::owned_by_this_user(&mine));
        // NTFS here (the scratch drive and the system drive) keeps permissions.
        assert!(msd_components::acl::supports_acls(&mine));
        assert!(msd_components::acl::supports_acls(system32));
        assert!(msd_components::acl::owned_by_this_user(
            &mine.join("missing")
        ));
        let _ = std::fs::remove_dir_all(mine);
    }

    #[test]
    fn a_failed_move_keeps_the_old_folder_and_removes_the_partial_copy() {
        let key = format!(
            r"Software\MuteScroll\DesktopTest-movefail-{}",
            std::process::id()
        );
        let root = scratch("fail-root");
        seed(&root);
        let target = scratch("fail-target");
        request(&root.join("state"), &root, &target, Some(u64::MAX)).unwrap();
        // Someone put a file in the target after the request.
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("late.txt"), "x").unwrap();
        assert_eq!(run_pending(&root, &key), root);
        assert!(root.join("catalog.sqlite").is_file());
        assert!(target.join("late.txt").is_file(), "their file stays");
        assert!(!msd_components::datafolder::has_marker(&target));
        let result = take_result(&root.join("state")).unwrap();
        assert!(!result.ok);
        assert_eq!(result.kind.as_deref(), Some("not_empty"));
        assert_eq!(recorded_root(&key), None);
        assert!(
            pending(&root.join("state")).is_none(),
            "never retried by itself"
        );
        msd_diag::reg::delete_test_key(&key).unwrap();
        for dir in [root, target] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
