//! Hardware card and runtime status: RAM (GlobalMemoryStatusEx), CPU and features, graphics
//! adapters with dedicated VRAM from DXGI, the tier (T0–T3) and where answers run.

use msd_components::{EMBED_ID, RUNTIME_ID, STARTER_ID};
use msd_hw::tier::{self, Tier};
use msd_types::api::{RuntimeStatus, SystemProbe};

use crate::commands::components::manager;
use crate::setup::data_root;

pub fn probe_now() -> SystemProbe {
    let hw = msd_hw::probe();
    let root = data_root();
    // The runtime's own choice (with hysteresis) wins once it has started.
    // Before that, the same rule the runtime uses, compiled-in and signed GPU denylists included.
    let choice = msd_runtime::tier_choice().unwrap_or_else(|| {
        let history = tier::load_history(root);
        // An old processor runs answers only when the person asked for the answer model.
        let asked = manager().is_ready(STARTER_ID);
        tier::choose_tier_by(&hw, &history, asked, &msd_runtime::gpu_denied).0
    });
    let runtime = msd_runtime::status();
    let chat_device = match runtime.chat_device.as_str() {
        "gpu" | "cpu" if runtime.chat != "waiting" => runtime.chat_device.clone(),
        _ => match msd_hw::bench::load(root) {
            Some(bench) if choice.tier == Tier::T3 && !bench.chosen.is_empty() => bench.chosen,
            _ if choice.tier == Tier::T3 => "gpu".to_string(),
            _ => "cpu".to_string(),
        },
    };
    let components = manager();
    let folder = components.layout().root;
    SystemProbe {
        memory_gb: hw.ram_total_gb(),
        search_ready: true,
        ram_total_mb: hw.ram_total_mb,
        ram_available_mb: hw.ram_available_mb,
        cpu_name: hw.cpu_name.clone(),
        physical_cores: hw.physical_cores,
        logical_cpus: hw.logical_cpus,
        avx: hw.avx,
        avx2: hw.avx2,
        avx512: hw.avx512,
        gpus: hw.gpus.clone(),
        tier: choice.tier.key().to_string(),
        tier_reason: choice.reason,
        chat_device,
        free_disk_bytes: msd_hw::free_disk_bytes(&folder),
        emulated: hw.emulated,
        runtime_ready: components.is_ready(RUNTIME_ID),
        embed_ready: components.is_ready(EMBED_ID),
        answers_ready: components.is_ready(STARTER_ID),
        answers_possible: tier::answers_possible(&hw),
    }
}

/// `system_probe`: about 0.1 s (DXGI and CPUID); no admin rights.
#[tauri::command(async)]
pub fn system_probe() -> Result<SystemProbe, String> {
    Ok(probe_now())
}

/// `runtime_status`: what the embed and chat servers are doing.
#[tauri::command(async)]
pub fn runtime_status() -> Result<RuntimeStatus, String> {
    Ok(msd_runtime::status())
}

/// `app_take_screen`: the screen the app was opened for, once (`"connect"` after a click on
/// "«X» asked to search your libraries"), else `null`. The page calls it when it starts; a page
/// that is already running gets the `app://screen` event instead.
#[tauri::command]
pub fn app_take_screen() -> Result<Option<String>, String> {
    Ok(crate::setup::take_pending_screen())
}

/// `app_self_test`: the start self-test (plan 7.7), waiting up to 2.5 s while it still runs.
/// Failed checks carry a `kind` (`webview2_old`, `webview2_missing`, `data_not_writable`,
/// `disk_low`, `assistant_entry_broken`, plus the engine's and the runtime's own kinds).
#[tauri::command(async)]
pub fn app_self_test() -> Result<Option<msd_diag::selftest::StartReport>, String> {
    Ok(crate::startcheck::report(std::time::Duration::from_millis(
        2500,
    )))
}

/// One-time notices for the page (plan 7.7 table): the start's integrity recovery and the last
/// data-folder move. `integrity.kind` is `corpus_rebuilding`, `catalog_restored` (with
/// `backup_date`, `YYYY-MM-DD`) or `catalog_fresh`.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct AppNotices {
    pub integrity: Option<IntegrityNotice>,
    pub data_move: Option<crate::datamove::MoveResult>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct IntegrityNotice {
    pub kind: String,
    pub backup_date: Option<String>,
}

/// Integrity notice kinds (group EN's `Recovery.notice_kind`); the UI has text for each.
pub const INTEGRITY_KINDS: &[&str] = &["corpus_rebuilding", "catalog_restored", "catalog_fresh"];

#[tauri::command(async)]
pub fn app_notices() -> Result<AppNotices, String> {
    let integrity = crate::setup::integrity_notice();
    debug_assert!(integrity
        .as_ref()
        .is_none_or(|(kind, _)| INTEGRITY_KINDS.contains(&kind.as_str())));
    Ok(AppNotices {
        integrity: integrity.map(|(kind, backup_date)| IntegrityNotice { kind, backup_date }),
        data_move: crate::datamove::take_result(&crate::setup::state_dir()),
    })
}

#[cfg(test)]
mod notice_tests {
    #[test]
    fn every_integrity_kind_is_one_the_engine_writes() {
        for kind in super::INTEGRITY_KINDS {
            let recovery = msd_engine::integrity::Recovery {
                notice_kind: Some(kind.to_string()),
                catalog_backup_date: Some("2026-12-20".into()),
                ..Default::default()
            };
            for lang in msd_types::Lang::ALL {
                assert!(!recovery.notice(lang.code()).is_empty(), "{kind} {lang:?}");
            }
        }
    }
}
