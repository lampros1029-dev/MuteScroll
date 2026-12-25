//! Memory guard before every model load (plan 2.6): available RAM must exceed the model file
//! × 1.05 + a KV estimate + 512 MB; GPU loads also need the DXGI budget minus current usage,
//! after a 1 GiB margin, to hold the model and its KV cache. The guard lowers the risk that
//! Windows pages the model out; it cannot rule it out.

use msd_types::api::GpuInfo;

pub fn can_load(available_mb: u64, model_mb: u64, kv_mb: u64) -> bool {
    available_mb > model_mb.saturating_mul(105) / 100 + kv_mb + 512
}

/// Conservative KV-cache estimate for a 2–4B model: 32 MB per 1k tokens of context.
pub fn kv_estimate_mb(ctx: u32) -> u64 {
    (ctx as u64 * 32).div_ceil(1024)
}

/// RAM still needed on the host when the model is offloaded to the GPU.
pub fn can_load_gpu_host(available_mb: u64, model_mb: u64) -> bool {
    available_mb > 512 + model_mb / 10
}

pub fn gpu_fits(gpu: &GpuInfo, model_mb: u64, kv_mb: u64) -> bool {
    msd_hw::tier::free_vram_after_margin_mb(gpu) > model_mb.saturating_mul(105) / 100 + kv_mb
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Guard {
    Ok,
    /// Not enough room on the GPU; the CPU may still work.
    GpuFull,
    /// Not enough free RAM for this load.
    RamLow {
        available_mb: u64,
        needed_mb: u64,
    },
}

pub fn check(model_mb: u64, ctx: u32, gpu: Option<&GpuInfo>, available_mb: Option<u64>) -> Guard {
    let kv = kv_estimate_mb(ctx);
    let Some(available) = available_mb else {
        return Guard::Ok;
    };
    match gpu {
        Some(g) => {
            if !gpu_fits(g, model_mb, kv) {
                Guard::GpuFull
            } else if !can_load_gpu_host(available, model_mb) {
                Guard::RamLow {
                    available_mb: available,
                    needed_mb: 512 + model_mb / 10,
                }
            } else {
                Guard::Ok
            }
        }
        None => {
            if can_load(available, model_mb, kv) {
                Guard::Ok
            } else {
                Guard::RamLow {
                    available_mb: available,
                    needed_mb: model_mb * 105 / 100 + kv + 512,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(budget: u64, usage: u64) -> GpuInfo {
        GpuInfo {
            name: "GPU".into(),
            dedicated_vram_mb: budget,
            budget_mb: Some(budget),
            usage_mb: Some(usage),
            discrete: true,
            ..GpuInfo::default()
        }
    }

    #[test]
    fn refuses_when_ram_is_tight() {
        assert!(!can_load(1000, 1281, 400));
        assert!(can_load(4096, 1281, 400));
        assert_eq!(kv_estimate_mb(8192), 256);
        assert_eq!(kv_estimate_mb(4096), 128);
    }

    #[test]
    fn gpu_and_cpu_guards() {
        // The starter model on the GTX 1660 SUPER with 2 GB of free RAM: fine on the GPU.
        assert_eq!(
            check(1222, 8192, Some(&gpu(5198, 0)), Some(2000)),
            Guard::Ok
        );
        // Same RAM on the CPU: refused, with the numbers.
        assert!(matches!(
            check(1222, 8192, None, Some(2000)),
            Guard::RamLow { .. }
        ));
        // A busy GPU: the CPU is the next try.
        assert_eq!(
            check(1222, 8192, Some(&gpu(5198, 3800)), Some(8000)),
            Guard::GpuFull
        );
        assert_eq!(check(1222, 4096, None, None), Guard::Ok);
    }
}
