//! Hardware probe (plan 4.3): RAM through GlobalMemoryStatusEx, CPU name and features through
//! CPUID, physical cores through GetLogicalProcessorInformationEx, graphics adapters and their
//! dedicated VRAM and budget through DXGI (never WMI `AdapterRAM`). No admin rights, under 2 s.

use msd_types::api::GpuInfo;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HardwareProfile {
    pub cpu_name: String,
    pub physical_cores: u32,
    pub logical_cpus: u32,
    pub avx: bool,
    pub avx2: bool,
    pub avx512: bool,
    pub ram_total_mb: u64,
    pub ram_available_mb: u64,
    pub gpus: Vec<GpuInfo>,
    /// x64 build running under emulation (Windows on ARM): chat is forced to CPU.
    pub emulated: bool,
}

impl HardwareProfile {
    pub fn ram_total_gb(&self) -> u32 {
        ((self.ram_total_mb as f64) / 1024.0).round() as u32
    }

    /// Threads for the chat server: physical cores (plan 4.4).
    pub fn chat_threads(&self) -> u32 {
        self.physical_cores.max(1)
    }

    /// Threads for the resident embedding server: max(2, cores / 2).
    pub fn embed_threads(&self) -> u32 {
        (self.physical_cores / 2).max(2)
    }

    /// Threads for the reranker, which only runs while a search waits: all physical cores but
    /// one, so the PC stays usable, and at least 2.
    pub fn rerank_threads(&self) -> u32 {
        self.physical_cores.saturating_sub(1).clamp(2, 8)
    }
}

pub fn probe() -> HardwareProfile {
    let logical_cpus = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    let (ram_total_mb, ram_available_mb) = memory_mb().unwrap_or((0, 0));
    HardwareProfile {
        cpu_name: cpu_brand().unwrap_or_default(),
        physical_cores: physical_cores().unwrap_or(logical_cpus),
        logical_cpus,
        avx: feature_avx(),
        avx2: feature_avx2(),
        avx512: feature_avx512(),
        ram_total_mb,
        ram_available_mb,
        gpus: gpus(),
        emulated: emulated(),
    }
}

/// Current available RAM in MB (for the memory guard before each chat-model load).
pub fn available_ram_mb() -> Option<u64> {
    memory_mb().map(|(_, available)| available)
}

fn feature_avx() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::is_x86_feature_detected!("avx")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

fn feature_avx2() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

fn feature_avx512() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        std::is_x86_feature_detected!("avx512f")
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

/// CPU brand string from CPUID leaves 0x80000002..=0x80000004.
pub fn cpu_brand() -> Option<String> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        // CPUID exists on every x86_64 CPU; leaf 0x80000000 reports the highest extended leaf.
        let max = __cpuid(0x8000_0000).eax;
        if max < 0x8000_0004 {
            return None;
        }
        let mut bytes = Vec::with_capacity(48);
        for leaf in 0x8000_0002u32..=0x8000_0004 {
            let r = __cpuid(leaf);
            for reg in [r.eax, r.ebx, r.ecx, r.edx] {
                bytes.extend_from_slice(&reg.to_le_bytes());
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        let name = text.trim_matches(char::from(0)).trim().to_string();
        (!name.is_empty()).then_some(name)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        None
    }
}

#[cfg(windows)]
fn memory_mb() -> Option<(u64, u64)> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a properly sized MEMORYSTATUSEX with dwLength set.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some((
        status.ullTotalPhys / (1024 * 1024),
        status.ullAvailPhys / (1024 * 1024),
    ))
}

#[cfg(not(windows))]
fn memory_mb() -> Option<(u64, u64)> {
    None
}

#[cfg(windows)]
fn physical_cores() -> Option<u32> {
    use windows::Win32::System::SystemInformation::{
        GetLogicalProcessorInformationEx, RelationProcessorCore,
        SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    };
    let mut len = 0u32;
    // SAFETY: first call only asks for the buffer size.
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: `buf` has `len` bytes as requested by the first call.
    unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(
                buf.as_mut_ptr()
                    .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>(),
            ),
            &mut len,
        )
    }
    .ok()?;
    let mut cores = 0u32;
    let mut offset = 0usize;
    while offset + 8 <= len as usize {
        // Each record starts with Relationship (u32) and Size (u32).
        let size = u32::from_le_bytes(buf[offset + 4..offset + 8].try_into().ok()?) as usize;
        if size == 0 {
            break;
        }
        cores += 1;
        offset += size;
    }
    (cores > 0).then_some(cores)
}

#[cfg(not(windows))]
fn physical_cores() -> Option<u32> {
    None
}

#[cfg(windows)]
fn emulated() -> bool {
    use windows::Win32::System::SystemInformation::IMAGE_FILE_MACHINE;
    use windows::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
    let mut process = IMAGE_FILE_MACHINE(0);
    let mut native = IMAGE_FILE_MACHINE(0);
    // SAFETY: valid pseudo-handle and out pointers.
    let ok = unsafe { IsWow64Process2(GetCurrentProcess(), &mut process, Some(&mut native)) };
    // 0xAA64 = IMAGE_FILE_MACHINE_ARM64. An x64 process on ARM64 is emulated.
    ok.is_ok() && cfg!(target_arch = "x86_64") && native.0 == 0xAA64
}

#[cfg(not(windows))]
fn emulated() -> bool {
    false
}

/// Every DXGI adapter, in DXGI order. The Microsoft Basic Render Driver is marked `software`.
#[cfg(windows)]
pub fn gpus() -> Vec<GpuInfo> {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter3, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    };
    let mut out = Vec::new();
    // SAFETY: plain COM factory creation; all interfaces are released when dropped.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return out;
    };
    for index in 0..16u32 {
        // SAFETY: EnumAdapters1 returns DXGI_ERROR_NOT_FOUND past the last adapter.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        // SAFETY: valid adapter interface.
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let len = desc
            .Description
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len])
            .trim()
            .to_string();
        let software = desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0
            || desc.VendorId == 0x1414 && desc.DeviceId == 0x8c;
        let dedicated_vram_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
        let (budget_mb, usage_mb) = match adapter.cast::<IDXGIAdapter3>() {
            Ok(a3) => {
                let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                // SAFETY: node 0, local segment group, valid out pointer.
                match unsafe {
                    a3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
                } {
                    Ok(()) => (
                        Some(info.Budget / (1024 * 1024)),
                        Some(info.CurrentUsage / (1024 * 1024)),
                    ),
                    Err(_) => (None, None),
                }
            }
            Err(_) => (None, None),
        };
        // The user-mode driver version (the standard DXGI way to read it, no admin needed).
        // SAFETY: valid adapter interface and a static interface id.
        let driver_version = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }
            .ok()
            .map(format_driver_version);
        out.push(GpuInfo {
            name,
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            dedicated_vram_mb,
            budget_mb,
            usage_mb,
            discrete: is_discrete(desc.VendorId, dedicated_vram_mb, software),
            software,
            driver_version,
        });
    }
    out
}

#[cfg(not(windows))]
pub fn gpus() -> Vec<GpuInfo> {
    Vec::new()
}

/// DXGI's `UMDVersion` as `a.b.c.d` (four 16-bit parts, high to low), the form Device Manager
/// shows, for example `32.0.15.6094`.
pub fn format_driver_version(umd: i64) -> String {
    let v = umd as u64;
    format!(
        "{}.{}.{}.{}",
        (v >> 48) & 0xffff,
        (v >> 32) & 0xffff,
        (v >> 16) & 0xffff,
        v & 0xffff
    )
}

/// Integrated GPUs report a small dedicated carve-out (usually ≤ 512 MB); Intel iGPUs always
/// count as integrated even with a larger BIOS carve-out.
pub fn is_discrete(vendor_id: u32, dedicated_vram_mb: u64, software: bool) -> bool {
    const INTEL: u32 = 0x8086;
    !software && vendor_id != INTEL && dedicated_vram_mb >= 1024
}

/// Free bytes on the volume that holds `path` (nearest existing parent).
pub fn free_disk_bytes(path: &std::path::Path) -> Option<u64> {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            return None;
        }
    }
    free_disk_impl(&probe)
}

#[cfg(windows)]
fn free_disk_impl(path: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free = 0u64;
    // SAFETY: NUL-terminated wide path, valid out pointer.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(not(windows))]
fn free_disk_impl(_path: &std::path::Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_reads_this_pc() {
        let hw = probe();
        assert!(hw.logical_cpus >= 1);
        assert!(hw.physical_cores >= 1 && hw.physical_cores <= hw.logical_cpus);
        assert!(hw.embed_threads() >= 2);
        if cfg!(windows) {
            assert!(hw.ram_total_mb > 1024, "{hw:?}");
            assert!(hw.ram_available_mb > 0 && hw.ram_available_mb <= hw.ram_total_mb);
            assert!(!hw.cpu_name.is_empty());
            // Every Windows PC has at least the Basic Render Driver.
            assert!(!hw.gpus.is_empty(), "{hw:?}");
            assert!(free_disk_bytes(std::path::Path::new(".")).unwrap() > 0);
        }
        println!("{}", serde_json::to_string_pretty(&hw).unwrap());
    }

    #[test]
    fn driver_versions_read_like_device_manager() {
        let umd: i64 = (32 << 48) | (15 << 16) | 6094;
        assert_eq!(format_driver_version(umd), "32.0.15.6094");
        if cfg!(windows) {
            // A real adapter reports its driver (the Basic Render Driver has one too).
            let gpus = gpus();
            assert!(
                gpus.iter().any(|g| g
                    .driver_version
                    .as_deref()
                    .is_some_and(|d| d.split('.').count() == 4)),
                "{gpus:?}"
            );
        }
    }

    #[test]
    fn discrete_rule() {
        assert!(is_discrete(0x10de, 6144, false));
        assert!(!is_discrete(0x8086, 2048, false));
        assert!(!is_discrete(0x1002, 512, false));
        assert!(!is_discrete(0x10de, 6144, true));
    }
}
