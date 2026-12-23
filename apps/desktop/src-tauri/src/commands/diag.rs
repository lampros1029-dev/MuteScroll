//! Local diagnostics report. Nothing uploads and nothing opens mail.

use msd_diag::quick_self_test;
use msd_types::api::DiagReport;

use crate::setup::engine;

#[tauri::command]
pub fn diag_create() -> Result<DiagReport, String> {
    let search_ready = engine()
        .lock()
        .map(|guard| guard.transcript_count() > 0)
        .unwrap_or(false);
    Ok(quick_self_test(true, search_ready))
}
