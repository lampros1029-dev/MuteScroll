//! Portable hardware probe. Windows DXGI details land with the MSVC build.

#[derive(Debug, Clone)]
pub struct HardwareProfile {
    pub avx: bool,
    pub avx2: bool,
    pub avx512: bool,
    pub logical_cpus: usize,
}

pub fn probe() -> HardwareProfile {
    HardwareProfile {
        avx: cfg!(target_arch = "x86_64") && is_x86_feature_detected_avx(),
        avx2: cfg!(target_arch = "x86_64") && is_x86_feature_detected_avx2(),
        avx512: cfg!(target_arch = "x86_64") && is_x86_feature_detected_avx512(),
        logical_cpus: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1),
    }
}

fn is_x86_feature_detected_avx() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::is_x86_feature_detected!("avx")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

fn is_x86_feature_detected_avx2() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

fn is_x86_feature_detected_avx512() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::is_x86_feature_detected!("avx512f")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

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
