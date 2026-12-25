//! Headless mode serves MCP for assistants without a window and without the chat model, and
//! the activity tracker that decides when the app may close or exit.
//!
//! Other lanes mark long work with [`begin`] (downloads, answers, imports, pipe clients). While
//! any guard is alive, closing the window hides it to the tray instead of quitting, and the
//! headless idle timer does not run.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Headless processes exit after this long with no window, no pipe client and no work.
pub const IDLE_EXIT_SECS: u64 = 15 * 60;

static BUSY: AtomicUsize = AtomicUsize::new(0);
static LAST_ACTIVITY: AtomicU64 = AtomicU64::new(0);
static KINDS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

pub fn is_headless(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--headless")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Record activity now (for example one MCP request).
pub fn touch() {
    LAST_ACTIVITY.store(now_secs(), Ordering::Relaxed);
}

/// Work that keeps the app alive. Drop the guard when the work ends.
#[must_use = "the work counts as running only while the guard is alive"]
pub struct BusyGuard {
    kind: &'static str,
}

/// Start a piece of work: `"download"`, `"answer"`, `"summary"`, `"import"`, `"embedding"`,
/// `"mcp_client"` or `"backup"`.
pub fn begin(kind: &'static str) -> BusyGuard {
    BUSY.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut kinds) = KINDS.lock() {
        kinds.push(kind);
    }
    touch();
    BusyGuard { kind }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, Ordering::SeqCst);
        if let Ok(mut kinds) = KINDS.lock() {
            if let Some(pos) = kinds.iter().position(|k| *k == self.kind) {
                kinds.remove(pos);
            }
        }
        touch();
    }
}

pub fn busy_count() -> usize {
    BUSY.load(Ordering::SeqCst)
}

/// How many pieces of work of this kind are running now (tests; the total is process-wide).
#[cfg(test)]
pub fn running(kind: &str) -> usize {
    KINDS
        .lock()
        .map(|kinds| kinds.iter().filter(|k| **k == kind).count())
        .unwrap_or(0)
}

/// The kinds of work running now (one entry per piece of work).
pub fn running_kinds() -> Vec<&'static str> {
    KINDS.lock().map(|kinds| kinds.clone()).unwrap_or_default()
}

/// True while downloads or answers run (the cases where closing the window hides it).
pub fn keeps_running_in_tray() -> bool {
    KINDS
        .lock()
        .map(|kinds| {
            kinds.iter().any(|kind| {
                matches!(
                    *kind,
                    "download" | "answer" | "summary" | "import" | "embedding" | "backup"
                )
            })
        })
        .unwrap_or(false)
}

pub fn idle_secs() -> u64 {
    let last = LAST_ACTIVITY.load(Ordering::Relaxed);
    if last == 0 {
        return 0;
    }
    now_secs().saturating_sub(last)
}

/// The headless exit rule, as a pure function.
pub fn should_exit(headless: bool, window_open: bool, busy: usize, idle_secs: u64) -> bool {
    headless && !window_open && busy == 0 && idle_secs >= IDLE_EXIT_SECS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags() {
        assert!(is_headless(&["app".into(), "--headless".into()]));
        assert!(!is_headless(&["app".into()]));
    }

    #[test]
    fn idle_rule() {
        assert!(should_exit(true, false, 0, IDLE_EXIT_SECS));
        assert!(!should_exit(true, false, 0, IDLE_EXIT_SECS - 1));
        assert!(!should_exit(true, true, 0, IDLE_EXIT_SECS * 2));
        assert!(!should_exit(true, false, 1, IDLE_EXIT_SECS * 2));
        assert!(!should_exit(false, false, 0, IDLE_EXIT_SECS * 2));
    }

    #[test]
    fn guards_count_and_tray_rule() {
        let before = busy_count();
        {
            let _client = begin("mcp_client");
            assert_eq!(busy_count(), before + 1);
            assert!(!keeps_running_in_tray() || before > 0);
            let _download = begin("download");
            assert!(keeps_running_in_tray());
            assert!(idle_secs() <= 1);
        }
        assert_eq!(busy_count(), before);
    }
}
