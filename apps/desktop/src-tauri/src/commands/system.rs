//! Portable probe until the Windows DXGI path can link.

use msd_hw::probe;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct ProbeResult {
    pub memory_gb: u32,
    pub search_ready: bool,
    pub avx2: bool,
    pub logical_cpus: usize,
}

#[tauri::command]
pub fn system_probe() -> Result<ProbeResult, String> {
    let hw = probe();
    Ok(ProbeResult {
        memory_gb: 0,
        search_ready: true,
        avx2: hw.avx2,
        logical_cpus: hw.logical_cpus,
    })
}
