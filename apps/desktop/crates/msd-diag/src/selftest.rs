//! Quick self-test notes. Full runtime checks wait until the Tauri binary can link.

use msd_types::DiagReport;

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
}
