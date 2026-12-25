//! The start self-test (plan 7.7, ≤ 2 s): the data folder is writable, there is free space, the
//! assistant entries this app wrote are still valid, and the WebView2 Runtime is at least 125.
//! The engine's integrity check and the runtime's `--version` check join through
//! [`extra_checks`] when their groups' entry points exist.
//!
//! Results are kept for `app_self_test`; a WebView2 Runtime below the floor also gets a native
//! prompt (the page itself may not draw properly on an old runtime).

use std::sync::{Condvar, Mutex};
use std::time::Duration;

use msd_diag::selftest::{
    disk_check, run_start_checks, webview2_check, Check, StartCheck, StartReport, START_BUDGET,
};

/// Every failed-check kind the start test can report (the UI has text for each).
pub const START_KINDS: &[&str] = &[
    "webview2_old",
    "webview2_missing",
    "data_not_writable",
    "disk_low",
    "assistant_entry_broken",
];

/// Below this much free space on the data drive the start test says so.
pub const MIN_FREE_BYTES: u64 = 1024 * 1024 * 1024;

static REPORT: Mutex<Option<StartReport>> = Mutex::new(None);
static DONE: Condvar = Condvar::new();

/// The WebView2 Runtime version Windows reports (`GetAvailableCoreWebView2BrowserVersionString`).
pub fn webview2_version() -> Option<String> {
    #[cfg(windows)]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
        let mut info = windows_core::PWSTR::null();
        // SAFETY: a null folder asks for the installed runtime; `info` receives a CoTaskMem
        // string that `take_pwstr` frees.
        let result = unsafe {
            GetAvailableCoreWebView2BrowserVersionString(windows_core::PCWSTR::null(), &mut info)
        };
        if result.is_err() || info.is_null() {
            return None;
        }
        let text = webview2_com::take_pwstr(info);
        (!text.trim().is_empty()).then_some(text)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Assistant entries this app wrote whose file changed or whose bridge is missing.
fn assistants_check(root: &std::path::Path) -> StartCheck {
    let broken = msd_clientcfg::writer::needs_repair(root);
    if broken.is_empty() {
        StartCheck::pass("assistants")
    } else {
        StartCheck::fail(
            "assistants",
            "assistant_entry_broken",
            Some(broken.len().to_string()),
        )
    }
}

/// The answer engine runs (`llama-server --version` within 5 s, its DLLs present; group RT's
/// `msd_runtime::startcheck`). Its kind is a `RuntimeStatus.message_kind` (`blocked`,
/// `missing_vc_runtime`, `missing_dll`, `start_failed`, …). Not installed yet is not a failure.
fn runtime_check() -> StartCheck {
    let Some(exe) = crate::commands::components::manager().ready_path(msd_components::RUNTIME_ID)
    else {
        return StartCheck::pass("runtime");
    };
    let result = msd_runtime::startcheck::check_runtime(&exe);
    if result.is_ok() || matches!(result, msd_runtime::startcheck::StartCheck::NotInstalled) {
        return StartCheck::pass("runtime");
    }
    let message = msd_runtime::models::start_check_message(&result).unwrap_or_default();
    StartCheck::fail("runtime", msd_runtime::models::message_kind(&message), None)
}

/// Checks that need the app's own state (the components manager); left out of unit tests.
fn extra_checks() -> Vec<Check> {
    if cfg!(test) {
        return Vec::new();
    }
    vec![("runtime", Box::new(runtime_check))]
}

/// Every start check, for the data folder `root`.
pub fn checks(root: std::path::PathBuf, webview2: Option<String>) -> Vec<Check> {
    let writable_root = root.clone();
    let disk_root = root.clone();
    let mut list: Vec<Check> = vec![
        (
            "data",
            Box::new(move || {
                if msd_diag::check_writable(&writable_root) {
                    StartCheck::pass("data")
                } else {
                    StartCheck::fail("data", "data_not_writable", None)
                }
            }),
        ),
        (
            "disk",
            Box::new(move || disk_check(msd_diag::free_bytes(&disk_root), MIN_FREE_BYTES)),
        ),
        ("assistants", Box::new(move || assistants_check(&root))),
        (
            "webview2",
            Box::new(move || webview2_check(webview2.as_deref())),
        ),
    ];
    list.extend(extra_checks());
    list
}

/// Run the start test now (a thread at start). A debug build's test seam (`MSD_TEST_SEAMS`,
/// `webview2_version`) stands in for the installed runtime's version.
pub fn run() -> StartReport {
    let webview2 = crate::testseam::webview2_version().or_else(webview2_version);
    let mut report = run_start_checks(
        checks(crate::setup::data_root().to_path_buf(), webview2.clone()),
        START_BUDGET,
    );
    report.webview2_version = webview2;
    debug_assert!(report
        .checks
        .iter()
        .filter(|c| c.id != "runtime")
        .filter_map(|c| c.kind.as_deref())
        .all(|kind| START_KINDS.contains(&kind)));
    tracing::info!(
        ok = report.ok,
        ms = report.elapsed_ms,
        failed = ?report.failed_kinds(),
        "start self-test"
    );
    if let Ok(mut slot) = REPORT.lock() {
        *slot = Some(report.clone());
    }
    DONE.notify_all();
    report
}

/// The start test's result, waiting up to `wait` while it still runs.
pub fn report(wait: Duration) -> Option<StartReport> {
    let guard = REPORT.lock().ok()?;
    let (guard, _) = DONE
        .wait_timeout_while(guard, wait, |slot| slot.is_none())
        .ok()?;
    guard.clone()
}

/// The native prompt for an old WebView2 Runtime, in the app's language.
pub fn webview2_prompt(language: &str, version: Option<&str>) -> (String, String) {
    let version = version.unwrap_or("?");
    if language == "el" {
        (
            "Χρειάζεται νεότερο WebView2".to_string(),
            format!(
                "Το MuteScroll Desktop χρειάζεται το Microsoft Edge WebView2 Runtime 125 ή νεότερο. Αυτός ο υπολογιστής έχει την έκδοση {version}.\n\nΆνοιξε το Windows Update και εγκατάστησε τις ενημερώσεις. Αν τον υπολογιστή τον διαχειρίζεται εταιρεία ή σχολείο, ζήτησε από το τμήμα IT να ενημερώσει το WebView2 Runtime."
            ),
        )
    } else {
        (
            "A newer WebView2 is needed".to_string(),
            format!(
                "MuteScroll Desktop needs the Microsoft Edge WebView2 Runtime 125 or newer. This PC has version {version}.\n\nOpen Windows Update and install the updates. If your company or school manages this PC, ask your IT team to update the WebView2 Runtime."
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_has_a_webview2_runtime_above_the_floor() {
        // The dev PC runs WebView2 159 (plan amendments, 19 Dec 2026).
        let version = webview2_version().expect("WebView2 Runtime installed");
        assert!(webview2_check(Some(&version)).ok, "{version}");
    }

    #[test]
    fn the_start_test_passes_on_a_good_folder_within_two_seconds() {
        let root = std::env::var_os("MSD_TEST_SCRATCH")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("msd-startcheck-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let report = run_start_checks(
            checks(root.clone(), Some("159.0.4402.55".into())),
            START_BUDGET,
        );
        assert!(report.elapsed_ms <= 2_100, "{} ms", report.elapsed_ms);
        let ids: Vec<&str> = report.checks.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["data", "disk", "assistants", "webview2"]);
        assert!(report.checks.iter().find(|c| c.id == "data").unwrap().ok);
        assert!(
            report
                .checks
                .iter()
                .find(|c| c.id == "webview2")
                .unwrap()
                .ok
        );
        // An old runtime is the one failure and names the version.
        let old = run_start_checks(
            checks(root.clone(), Some("110.0.1587.41".into())),
            START_BUDGET,
        );
        let webview = old.checks.iter().find(|c| c.id == "webview2").unwrap();
        assert_eq!(webview.kind.as_deref(), Some("webview2_old"));
        let (title, body) = webview2_prompt("el", webview.detail.as_deref());
        assert!(title.contains("WebView2") && body.contains("110.0.1587.41"));
        assert!(webview2_prompt("en", None).1.contains("Windows Update"));
        let _ = std::fs::remove_dir_all(root);
    }
}
