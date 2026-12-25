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

/// What the UI shows after a move (`kind` is a stable id for English and Greek text).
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
    if !msd_components::acl::owned_by_this_user(target) {
        return Err("not_owner");
    }
    let needed = data_size(current_root) + SPARE_BYTES;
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
    let state_dir = root.join("state");
    let Some(request) = pending(&state_dir) else {
        return root.to_path_buf();
    };
    // The copy that asked restarts the app: wait until it has closed its databases.
    if request.pid != std::process::id()
        && !msd_diag::system::wait_for_exit(request.pid, std::time::Duration::from_secs(30))
    {
        // Still running (for example a second launch right now): try again at a later start.
        return root.to_path_buf();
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
    let files = match files_under(root) {
        Ok(files) => files,
        Err(_) => return fail(result, "io"),
    };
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
        let (mut count, mut bytes) = (0u64, 0u64);
        for (path, size) in &files {
            let relative = path.strip_prefix(root).map_err(|_| "io")?;
            let dest = target.join(relative);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|_| "io")?;
            }
            let written = std::fs::copy(path, &dest).map_err(|e| {
                if e.raw_os_error() == Some(112) {
                    "disk_full"
                } else {
                    "io"
                }
            })?;
            copied.push(dest.clone());
            if written != *size || std::fs::metadata(&dest).map(|m| m.len()).ok() != Some(*size) {
                return Err("io");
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
        if was_empty {
            let _ = std::fs::remove_file(target.join(msd_components::datafolder::DATA_MARKER));
            remove_empty_dirs(&target);
        }
        return fail(result, "io");
    }
    // The copy is complete and recorded: now the old files go.
    let mut left = 0u64;
    for (path, _) in &files {
        if std::fs::remove_file(path).is_err() {
            left += 1;
        }
    }
    let _ = std::fs::remove_file(root.join(msd_components::datafolder::DATA_MARKER));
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
        for dir in [root, busy] {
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
