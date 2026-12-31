//! Safe mode: no GPU, no chat autoload, no background embedding. MCP stays available.
//!
//! The startup journal (`state\startups.json`) records whether each start reached "started".
//! A start that never got there (crash, kill, hang) counts as failed at the next launch. Two
//! failed starts among the last three turn safe mode on.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const JOURNAL: &str = "startups.json";
const KEEP: usize = 3;
/// A start that is not healthy this many seconds after launch counts as failed (plan 7.5).
pub const HEALTHY_WITHIN_SECS: u64 = 60;

/// The journal folder the crash handlers write to (set once by the app at launch).
static CRASH_JOURNAL: OnceLock<PathBuf> = OnceLock::new();
/// This run's crash was recorded already.
static CRASH_RECORDED: AtomicBool = AtomicBool::new(false);

pub fn should_enter_safe_mode(failed_starts_in_last_three: u8, flag: bool) -> bool {
    flag || failed_starts_in_last_three >= 2
}

/// True while a Shift key is held down (holding Shift at launch asks for safe mode, plan 7.7).
pub fn shift_held() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
        // SAFETY: GetAsyncKeyState takes a virtual-key code and only reads keyboard state.
        let state = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT)) };
        (state as u16 & 0x8000) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Journal {
    /// Newest last: "ok" or "failed".
    #[serde(default)]
    history: Vec<String>,
    /// True between `begin_startup` and `mark_started`.
    #[serde(default)]
    pending: bool,
    /// The app version these starts belong to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupDecision {
    pub safe_mode: bool,
    /// Failed starts among the last three (including the one just detected).
    pub failed_recent: u8,
    /// True when the previous start did not finish.
    pub previous_failed: bool,
}

fn journal_path(state_dir: &Path) -> PathBuf {
    state_dir.join(JOURNAL)
}

fn read(state_dir: &Path) -> Journal {
    fs::read(journal_path(state_dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write(state_dir: &Path, journal: &Journal) {
    if fs::create_dir_all(state_dir).is_err() {
        return;
    }
    let path = journal_path(state_dir);
    let tmp = state_dir.join(format!("{JOURNAL}.tmp"));
    if let Ok(bytes) = serde_json::to_vec(journal) {
        if fs::write(&tmp, bytes).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }
}

fn push(history: &mut Vec<String>, outcome: &str) {
    history.push(outcome.to_string());
    if history.len() > KEEP {
        let extra = history.len() - KEEP;
        history.drain(..extra);
    }
}

/// Call before [`begin_startup`]: the failed starts of another version say nothing about this
/// one, so a fixed version, or the previous one put back, does not open in safe mode for them.
pub fn starts_of_version(state_dir: &Path, version: &str) {
    let mut journal = read(state_dir);
    if journal.version.as_deref() == Some(version) {
        return;
    }
    if journal.version.is_some() {
        journal.history.clear();
        journal.pending = false;
    }
    journal.version = Some(version.to_string());
    write(state_dir, &journal);
}

/// Call once at launch, before anything that might crash. `flag` is `--safe-mode` (or Shift).
pub fn begin_startup(state_dir: &Path, flag: bool) -> StartupDecision {
    let mut journal = read(state_dir);
    let previous_failed = journal.pending;
    if previous_failed {
        push(&mut journal.history, "failed");
    }
    let failed = journal
        .history
        .iter()
        .filter(|outcome| outcome.as_str() == "failed")
        .count() as u8;
    journal.pending = true;
    write(state_dir, &journal);
    StartupDecision {
        safe_mode: should_enter_safe_mode(failed, flag),
        failed_recent: failed,
        previous_failed,
    }
}

/// Call when the app has been up long enough to count the start as good.
pub fn mark_started(state_dir: &Path) {
    let mut journal = read(state_dir);
    if !journal.pending {
        return;
    }
    journal.pending = false;
    push(&mut journal.history, "ok");
    write(state_dir, &journal);
}

/// Call when this start missed [`HEALTHY_WITHIN_SECS`]: it counts as failed now, not only at
/// the next launch.
pub fn mark_failed(state_dir: &Path) {
    let mut journal = read(state_dir);
    if !journal.pending {
        return;
    }
    journal.pending = false;
    push(&mut journal.history, "failed");
    write(state_dir, &journal);
}

/// This run crashed (a native crash or a Rust panic): its start counts as failed, also when it
/// had been counted as good already.
pub fn mark_crashed(state_dir: &Path) {
    let mut journal = read(state_dir);
    if journal.pending {
        journal.pending = false;
        push(&mut journal.history, "failed");
    } else if let Some(last) = journal.history.last_mut() {
        *last = "failed".to_string();
    } else {
        push(&mut journal.history, "failed");
    }
    write(state_dir, &journal);
}

/// Where [`record_crash`] writes (the app's `state` folder). Set once, at launch.
pub fn set_crash_journal(state_dir: &Path) {
    let _ = CRASH_JOURNAL.set(state_dir.to_path_buf());
}

/// Called by the panic hook and the native crash filter: mark this run's start as failed, once.
pub fn record_crash() {
    let Some(dir) = CRASH_JOURNAL.get() else {
        return;
    };
    if CRASH_RECORDED.swap(true, Ordering::SeqCst) {
        return;
    }
    mark_crashed(dir);
}

/// The last outcomes, oldest first (`ok` or `failed`), and whether a start is still running.
pub fn history(state_dir: &Path) -> (Vec<String>, bool) {
    let journal = read(state_dir);
    (journal.history, journal.pending)
}

/// Call on a clean exit that happened before `mark_started` (for example `--self-test`).
pub fn mark_clean_exit(state_dir: &Path) {
    let mut journal = read(state_dir);
    journal.pending = false;
    write(state_dir, &journal);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_loop_enters_safe_mode() {
        assert!(should_enter_safe_mode(2, false));
        assert!(!should_enter_safe_mode(1, false));
        assert!(should_enter_safe_mode(0, true));
        // Works without a window (the value depends on the keyboard right now).
        let _ = shift_held();
    }

    #[test]
    fn two_unfinished_starts_turn_safe_mode_on_and_good_starts_clear_it() {
        let dir = std::env::temp_dir().join(format!(
            "msd-startup-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        // First start, crashes before "started".
        let first = begin_startup(&dir, false);
        assert!(!first.safe_mode && !first.previous_failed);
        // Second start sees one failure, crashes again.
        let second = begin_startup(&dir, false);
        assert!(second.previous_failed);
        assert_eq!(second.failed_recent, 1);
        assert!(!second.safe_mode);
        // Third start: two failures in the last three -> safe mode.
        let third = begin_startup(&dir, false);
        assert!(third.safe_mode);
        mark_started(&dir);
        // History is now failed, failed, ok: still two failures.
        assert!(begin_startup(&dir, false).safe_mode);
        mark_started(&dir);
        // failed, ok, ok: normal again.
        let normal = begin_startup(&dir, false);
        assert!(!normal.safe_mode);
        mark_started(&dir);
        assert!(begin_startup(&dir, true).safe_mode);
        mark_clean_exit(&dir);
        assert!(!begin_startup(&dir, false).previous_failed);
        let _ = fs::remove_dir_all(dir);
    }

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "msd-startup-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn a_start_that_is_not_healthy_in_time_counts_as_failed_at_once() {
        let dir = scratch("unhealthy");
        assert!(!begin_startup(&dir, false).safe_mode);
        mark_failed(&dir);
        assert_eq!(history(&dir), (vec!["failed".to_string()], false));
        // A late "started" after the deadline changes nothing.
        mark_started(&dir);
        assert_eq!(history(&dir).0, vec!["failed".to_string()]);
        // The next start misses the deadline too: the one after it is in safe mode.
        assert!(!begin_startup(&dir, false).safe_mode);
        mark_failed(&dir);
        let third = begin_startup(&dir, false);
        assert!(third.safe_mode && !third.previous_failed);
        assert_eq!(third.failed_recent, 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_failed_starts_of_another_version_do_not_count() {
        let dir = scratch("version");
        let start = |version: &str| {
            starts_of_version(&dir, version);
            begin_startup(&dir, false)
        };
        // 0.2.0 crashes at every start: the third one is in safe mode, and stays so.
        assert!(!start("0.2.0").safe_mode);
        assert!(!start("0.2.0").safe_mode);
        assert!(start("0.2.0").safe_mode);
        // The previous version is put back: it opens normally, and its own starts count again.
        let back = start("0.1.0");
        assert!(!back.safe_mode && !back.previous_failed);
        assert_eq!(back.failed_recent, 0);
        assert_eq!(start("0.1.0").failed_recent, 1);
        // A journal written before versions were kept still counts.
        write(
            &dir,
            &Journal {
                history: vec!["failed".into(), "failed".into()],
                ..Journal::default()
            },
        );
        assert!(start("0.1.0").safe_mode);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_crash_after_a_good_start_still_counts_as_a_failed_start() {
        let dir = scratch("crashed");
        begin_startup(&dir, false);
        mark_started(&dir);
        mark_crashed(&dir);
        assert_eq!(history(&dir), (vec!["failed".to_string()], false));
        // A crash before "started" is one failure, not two.
        begin_startup(&dir, false);
        mark_crashed(&dir);
        assert_eq!(history(&dir).0, vec!["failed", "failed"]);
        assert!(begin_startup(&dir, false).safe_mode);
        // The handlers do nothing until the app names its journal folder.
        record_crash();
        let _ = fs::remove_dir_all(dir);
    }
}
