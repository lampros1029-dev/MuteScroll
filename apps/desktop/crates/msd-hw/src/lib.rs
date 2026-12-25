//! Hardware probe, tier rules, runtime device mapping and stored benchmark results.

pub mod bench;
pub mod denylist;
pub mod devices;
pub mod net;
pub mod probe;
pub mod tier;

pub use denylist::{DenyEntry, GPU_DENYLIST};
pub use devices::{map_adapter, parse_list_devices, RuntimeDevice};
pub use probe::{available_ram_mb, free_disk_bytes, probe, HardwareProfile};
pub use tier::{choose_tier, choose_tier_by, choose_tier_with, Tier, TierChoice, TierHistory};

/// Old helper kept for callers that only know RAM, VRAM and AVX2.
pub fn tier_guess(ram_gb: u32, discrete_vram_gb: f32, avx2: bool) -> &'static str {
    if ram_gb < 6 || !avx2 {
        "t0"
    } else if discrete_vram_gb >= 3.5 && ram_gb >= 8 {
        "t3"
    } else if ram_gb >= 12 {
        "t2"
    } else {
        "t1"
    }
}
