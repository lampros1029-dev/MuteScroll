//! Safe mode: no GPU, no chat autoload, no background embedding. MCP stays available.
//!
//! The startup journal (`state\startups.json`) records whether each start reached "started".
//! A start that never got there (crash, kill, hang) counts as failed at the next launch. Two
//! failed starts among the last three turn safe mode on.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const JOURNAL: &str = "startups.json";
const KEEP: usize = 3;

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

pub fn safe_mode_banner() -> &'static str {
    "MuteScroll Desktop started in safe mode after a problem. Your libraries are safe."
}

pub fn safe_mode_banner_el() -> &'static str {
    "Το MuteScroll Desktop ξεκίνησε σε ασφαλή λειτουργία μετά από ένα πρόβλημα. Οι βιβλιοθήκες σου είναι ασφαλείς."
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Journal {
    /// Newest last: "ok" or "failed".
    #[serde(default)]
    history: Vec<String>,
    /// True between `begin_startup` and `mark_started`.
    #[serde(default)]
    pending: bool,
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
}
