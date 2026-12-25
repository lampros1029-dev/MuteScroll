//! Self-tests (plan 7.7).
//!
//! - [`quick_self_test`]: the notes the diagnostics screen shows.
//! - [`run_start_checks`]: the start self-test. Every check runs on its own thread and the whole
//!   test stays within a budget (2 s at start); a check that has not finished by then is reported
//!   as `late`, never as a failure, so a slow disk does not send anyone to Repair.
//! - [`webview2_check`]: the WebView2 Runtime floor (Astryx's Tier 1 floor, version 125).

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use msd_types::DiagReport;
use serde::{Deserialize, Serialize};

/// Oldest WebView2 Runtime major version the UI supports (plan 7.7, Appendix A row 25).
pub const WEBVIEW2_MIN_MAJOR: u32 = 125;
/// The start self-test budget (plan 7.7: "≤ 2 s").
pub const START_BUDGET: Duration = Duration::from_secs(2);

/// True when a file can be created and removed in `dir`.
pub fn check_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".msd-write-test-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

pub fn quick_self_test(data_root_writable: bool, search_ready: bool) -> DiagReport {
    let mut notes = Vec::new();
    if data_root_writable {
        notes.push("Data folder is writable.".to_string());
    } else {
        notes.push("Data folder is not writable.".to_string());
    }
    if search_ready {
        notes.push("Search is ready.".to_string());
    } else {
        notes.push("Search index is not ready yet.".to_string());
    }
    notes.push("Diagnostics stay on this PC.".to_string());
    DiagReport {
        ok: data_root_writable,
        path: None,
        notes,
    }
}

/// One start check. `kind` is a stable id the UI turns into English or Greek text with a next
/// step; `ok: false` always carries one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartCheck {
    pub id: String,
    pub ok: bool,
    #[serde(default)]
    pub kind: Option<String>,
    /// Numbers for the UI text (for example the WebView2 version), never paths or user text.
    #[serde(default)]
    pub detail: Option<String>,
    /// The check did not finish within the budget (reported, not failed).
    #[serde(default)]
    pub late: bool,
    pub ms: u64,
}

impl StartCheck {
    pub fn pass(id: &str) -> Self {
        Self {
            id: id.to_string(),
            ok: true,
            kind: None,
            detail: None,
            late: false,
            ms: 0,
        }
    }

    pub fn fail(id: &str, kind: &str, detail: Option<String>) -> Self {
        Self {
            id: id.to_string(),
            ok: false,
            kind: Some(kind.to_string()),
            detail,
            late: false,
            ms: 0,
        }
    }
}

/// The start self-test result (`app_self_test`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartReport {
    /// No check failed (late checks do not count).
    pub ok: bool,
    pub checks: Vec<StartCheck>,
    #[serde(default)]
    pub webview2_version: Option<String>,
    pub elapsed_ms: u64,
}

impl StartReport {
    /// Kinds of the failed checks, in check order.
    pub fn failed_kinds(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| !c.ok)
            .filter_map(|c| c.kind.clone())
            .collect()
    }
}

/// A named check for [`run_start_checks`].
pub type Check = (&'static str, Box<dyn FnOnce() -> StartCheck + Send>);

/// Run every check on its own thread; collect what finished within `budget`.
pub fn run_start_checks(checks: Vec<Check>, budget: Duration) -> StartReport {
    let started = Instant::now();
    let (tx, rx) = mpsc::channel::<(usize, StartCheck)>();
    let ids: Vec<&'static str> = checks.iter().map(|(id, _)| *id).collect();
    for (index, (id, check)) in checks.into_iter().enumerate() {
        let worker_tx = tx.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("msd-selftest-{id}"))
            .spawn(move || {
                let t = Instant::now();
                let mut result = check();
                result.ms = t.elapsed().as_millis() as u64;
                let _ = worker_tx.send((index, result));
            });
        if spawned.is_err() {
            let _ = tx.send((index, StartCheck::pass(id)));
        }
    }
    drop(tx);
    let mut results: Vec<Option<StartCheck>> = vec![None; ids.len()];
    let deadline = started + budget;
    while results.iter().any(Option::is_none) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok((index, result)) => results[index] = Some(result),
            Err(_) => break,
        }
    }
    let checks: Vec<StartCheck> = results
        .into_iter()
        .zip(ids)
        .map(|(result, id)| {
            result.unwrap_or_else(|| StartCheck {
                late: true,
                ms: budget.as_millis() as u64,
                ..StartCheck::pass(id)
            })
        })
        .collect();
    StartReport {
        ok: checks.iter().all(|c| c.ok),
        checks,
        webview2_version: None,
        elapsed_ms: started.elapsed().as_millis() as u64,
    }
}

/// `159.0.4402.55` → 159. Prefixes such as `beta ` are ignored.
pub fn webview2_major(version: &str) -> Option<u32> {
    let digits = version.trim().rsplit(' ').next()?;
    digits.split('.').next()?.trim().parse().ok()
}

/// The WebView2 check from the version `GetAvailableCoreWebView2BrowserVersionString` gave
/// (`None`: no runtime was found).
pub fn webview2_check(version: Option<&str>) -> StartCheck {
    match version.and_then(webview2_major) {
        Some(major) if major >= WEBVIEW2_MIN_MAJOR => StartCheck::pass("webview2"),
        Some(_) => StartCheck::fail(
            "webview2",
            "webview2_old",
            version.map(|v| v.trim().to_string()),
        ),
        None => StartCheck::fail("webview2", "webview2_missing", None),
    }
}

/// Free space under `dir` is at least `min_free_bytes` (the data drive check).
pub fn disk_check(free_bytes: Option<u64>, min_free_bytes: u64) -> StartCheck {
    match free_bytes {
        Some(free) if free < min_free_bytes => StartCheck::fail(
            "disk",
            "disk_low",
            Some(format!("{}", free / (1024 * 1024))),
        ),
        _ => StartCheck::pass("disk"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_local_only() {
        let report = quick_self_test(true, true);
        assert!(report.ok);
        assert!(report.notes.iter().any(|note| note.contains("this PC")));
    }

    #[test]
    fn writable_probe() {
        let dir = std::env::temp_dir().join("msd-writable-probe");
        assert!(check_writable(&dir));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn webview2_floor_is_125() {
        assert_eq!(webview2_major("159.0.4402.55"), Some(159));
        assert_eq!(webview2_major("beta 126.0.2592.11"), Some(126));
        assert_eq!(webview2_major(""), None);
        assert!(webview2_check(Some("159.0.4402.55")).ok);
        assert!(webview2_check(Some("125.0.0.0")).ok);
        let old = webview2_check(Some("124.0.2478.80"));
        assert!(!old.ok);
        assert_eq!(old.kind.as_deref(), Some("webview2_old"));
        assert_eq!(old.detail.as_deref(), Some("124.0.2478.80"));
        assert_eq!(
            webview2_check(None).kind.as_deref(),
            Some("webview2_missing")
        );
    }

    #[test]
    fn the_start_test_keeps_its_budget_and_never_fails_a_late_check() {
        let checks: Vec<Check> = vec![
            ("fast", Box::new(|| StartCheck::pass("fast"))),
            (
                "slow",
                Box::new(|| {
                    std::thread::sleep(Duration::from_secs(3));
                    StartCheck::fail("slow", "should_not_show", None)
                }),
            ),
            ("webview2", Box::new(|| webview2_check(Some("120.0.0.0")))),
        ];
        let report = run_start_checks(checks, Duration::from_millis(300));
        assert!(report.elapsed_ms < 1_500, "{} ms", report.elapsed_ms);
        assert_eq!(report.checks.len(), 3);
        assert_eq!(report.checks[0].id, "fast");
        assert!(report.checks[0].ok && !report.checks[0].late);
        assert!(report.checks[1].late && report.checks[1].ok);
        assert_eq!(report.failed_kinds(), vec!["webview2_old".to_string()]);
        assert!(!report.ok);
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["checks"][2]["kind"], "webview2_old");
    }

    #[test]
    fn low_disk_is_reported_in_megabytes() {
        let low = disk_check(Some(512 * 1024 * 1024), 1024 * 1024 * 1024);
        assert_eq!(low.kind.as_deref(), Some("disk_low"));
        assert_eq!(low.detail.as_deref(), Some("512"));
        assert!(disk_check(Some(2 << 30), 1 << 30).ok);
        assert!(disk_check(None, 1 << 30).ok);
    }
}
