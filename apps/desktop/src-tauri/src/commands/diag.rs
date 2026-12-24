//! "Create diagnostics file" (D20 override): a redacted zip in `DATA_ROOT\diagnostics`.
//! Nothing uploads and nothing opens mail; Help shows the file in Explorer.

use std::path::Path;

use msd_diag::{check_writable, quick_self_test, write_diagnostics_zip, DiagBundleInput, Redactor};
use msd_types::api::DiagReport;
use msd_types::{models, paths};
use serde_json::{json, Value};
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use crate::setup::{current_settings, data_root, engine, mode, models_dir_override};

/// File names and sizes under a folder (no contents), newest components first.
fn folder_listing(dir: &Path, depth: usize) -> Vec<Value> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.filter_map(|e| e.ok()).take(200) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if depth > 0 {
                out.push(json!({ "folder": name, "files": folder_listing(&path, depth - 1) }));
            }
        } else {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(json!({ "file": name, "bytes": size }));
        }
    }
    out
}

/// The app's part of `report.json`: counts and states only, never transcript text.
pub fn app_report(search_ready: bool, transcripts: usize) -> Value {
    let root = data_root();
    let settings = current_settings();
    let registry = models();
    let components = paths::components_dir_in(root, models_dir_override().as_deref());
    json!({
        "mode": mode(),
        "settings": {
            "theme": settings.theme,
            "language": settings.language,
            "model": settings.model,
            "advanced": settings.advanced,
            "proxy_mode": settings.proxy_mode,
            "models_folder_moved": settings.models_dir.is_some(),
            "backup_schedule": settings.backup_schedule,
            "last_backup_unix_ms": settings.backup_last_at,
        },
        "library": {
            "transcripts": transcripts,
            "search_ready": search_ready,
        },
        "models": {
            "embedder": registry.embedder().map(|m| m.model_id()),
            "chat": registry.chat().map(|m| m.model_id()),
            "reranker": registry.reranker().map(|m| m.model_id()),
        },
        "disk": {
            "data_free_bytes": msd_diag::free_bytes(root),
            "components_free_bytes": msd_diag::free_bytes(&components),
        },
        "components": folder_listing(&components, 2),
        "databases": folder_listing(root, 0),
        "hardware": serde_json::to_value(crate::commands::system::probe_now()).unwrap_or(Value::Null),
        "runtime": serde_json::to_value(msd_runtime::status()).unwrap_or(Value::Null),
        "connections": connection_counts(),
    })
}

/// Connections log counts per assistant (allowed, denied). Never the search text (D22).
fn connection_counts() -> Value {
    let Some(store) = crate::setup::catalog() else {
        return Value::Null;
    };
    let Ok(rows) = store.lock().map(|guard| guard.list_connections()) else {
        return Value::Null;
    };
    let mut counts: std::collections::BTreeMap<String, (u64, u64)> = Default::default();
    for (client, allowed) in rows.unwrap_or_default() {
        let entry = counts.entry(client).or_default();
        if allowed {
            entry.0 += 1;
        } else {
            entry.1 += 1;
        }
    }
    Value::Array(
        counts
            .into_iter()
            .map(|(client, (allowed, denied))| {
                json!({ "client": client, "allowed": allowed, "denied": denied })
            })
            .collect(),
    )
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn diag_create(app: AppHandle, reveal: Option<bool>) -> Result<DiagReport, String> {
    let root = data_root();
    let writable = check_writable(root);
    let transcripts = engine()
        .lock()
        .map(|guard| guard.transcript_count())
        .unwrap_or(0);
    let search_ready = transcripts > 0;
    let mut report = quick_self_test(writable, search_ready);
    let input = DiagBundleInput {
        app_version: env!("CARGO_PKG_VERSION"),
        report: app_report(search_ready, transcripts),
        logs_dir: &paths::logs_dir(root),
        max_logs: 3,
    };
    let bundle =
        write_diagnostics_zip(&paths::diagnostics_dir(root), &input, &Redactor::from_env())?;
    let file_name = bundle
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if current_settings().language == "el" {
        report.notes.push(format!(
            "Αποθηκεύτηκε το {file_name} στον φάκελο διαγνωστικών. Δεν στάλθηκε τίποτα."
        ));
    } else {
        report.notes.push(format!(
            "Saved {file_name} in the diagnostics folder. Nothing was sent."
        ));
    }
    report.notes.extend(bundle.entries.iter().cloned());
    report.path = Some(bundle.path.to_string_lossy().into_owned());
    tracing::info!(bytes = bundle.bytes, "diagnostics file written");
    if reveal.unwrap_or(true) {
        if let Err(err) = app.opener().reveal_item_in_dir(&bundle.path) {
            tracing::warn!("diagnostics folder not shown: {err}");
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_has_counts_not_text() {
        let report = app_report(true, 3);
        assert_eq!(report["library"]["transcripts"], 3);
        assert!(report["settings"].get("proxy_url").is_none());
        assert!(report["settings"]["models_folder_moved"].is_boolean());
        assert!(report["hardware"]["ram_total_mb"].as_u64().unwrap_or(0) > 0);
        assert!(report["runtime"].get("embed").is_some());
        assert!(report.get("connections").is_some());
        let text = report.to_string();
        assert!(!text.contains("question"));
    }
}
