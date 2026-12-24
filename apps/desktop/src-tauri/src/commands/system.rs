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
    let choice = msd_runtime::tier_choice().unwrap_or_else(|| {
        let history = tier::load_history(root);
        tier::choose_tier(&hw, &history, false).0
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
    }
}

/// `system_probe`: about 0.1 s (DXGI and CPUID); no admin rights.
#[tauri::command(async)]
pub fn system_probe() -> Result<SystemProbe, String> {
    Ok(probe_now())
}

/// `runtime_status`: what the embed and chat servers are doing.
#[tauri::command]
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
