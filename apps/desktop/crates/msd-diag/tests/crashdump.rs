//! A real native crash in a child process: the exception filter writes a small minidump and a
//! crash text into the logs folder, marks the start as failed, and the process ends quietly
//! (no Windows Error Reporting dialog). The child is this test binary run again.

#![cfg(windows)]

use std::path::PathBuf;
use std::process::Command;

const CHILD_ENV: &str = "MSD_CRASH_CHILD_DIR";

fn scratch() -> PathBuf {
    let base = std::env::var_os("MSD_TEST_SCRATCH")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(format!(
        "msd-crashchild-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

/// Runs only as the child (the parent sets the folder); a plain test run passes at once.
#[test]
fn child_crashes_on_purpose() {
    let Some(dir) = std::env::var_os(CHILD_ENV).map(PathBuf::from) else {
        return;
    };
    let logs = dir.join("logs");
    let state = dir.join("state");
    msd_diag::safemode::set_crash_journal(&state);
    msd_diag::begin_startup(&state, false);
    msd_diag::mark_started(&state);
    assert!(msd_diag::crashdump::install(logs, "0.1.0-test".to_string()));
    // SAFETY: none; this is the deliberate access violation the test is about.
    unsafe { std::ptr::null_mut::<u32>().write_volatile(7) };
    unreachable!("the write above crashes");
}

#[test]
fn a_native_crash_leaves_a_local_minidump_and_counts_as_a_failed_start() {
    let dir = scratch();
    std::fs::create_dir_all(&dir).unwrap();
    let exe = std::env::current_exe().unwrap();
    let status = Command::new(exe)
        .args(["--exact", "child_crashes_on_purpose", "--test-threads", "1"])
        .env(CHILD_ENV, &dir)
        .status()
        .unwrap();
    // STATUS_ACCESS_VIOLATION, ended by our filter (not a test failure, not a hang).
    assert_eq!(status.code().map(|c| c as u32), Some(0xC000_0005));
    let logs = dir.join("logs");
    let dumps = msd_diag::crashdump::dump_files(&logs);
    assert_eq!(dumps.len(), 1, "one dump in {}", logs.display());
    let bytes = std::fs::read(&dumps[0]).unwrap();
    assert_eq!(&bytes[..4], b"MDMP");
    let texts: Vec<PathBuf> = std::fs::read_dir(&logs)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("txt"))
        .collect();
    assert_eq!(texts.len(), 1);
    let text = std::fs::read_to_string(&texts[0]).unwrap();
    assert!(text.contains("exception 0xC0000005"), "{text}");
    assert!(text.contains(".dmp"), "{text}");
    // The good start became a failed one.
    let (history, pending) = msd_diag::safemode::history(&dir.join("state"));
    assert_eq!(history, vec!["failed".to_string()]);
    assert!(!pending);
    let _ = std::fs::remove_dir_all(dir);
}
