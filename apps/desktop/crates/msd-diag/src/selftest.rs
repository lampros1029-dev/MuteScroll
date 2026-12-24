//! Quick self-test notes for the diagnostics screen.

use std::path::Path;

use msd_types::DiagReport;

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
}
