//! `llama-server --list-devices` parsing and the DXGI-to-Vulkan device mapping (plan 4.3).
//!
//! On hybrid-GPU laptops `Vulkan0` can be the integrated GPU, so the adapter chosen from DXGI is
//! matched to the `--list-devices` entry by name and the chat server gets `-dev VulkanN`.

use msd_types::api::GpuInfo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeDevice {
    /// For example `Vulkan0`.
    pub id: String,
    pub name: String,
    pub total_mib: Option<u64>,
    pub free_mib: Option<u64>,
}

/// Parse lines like `  Vulkan0: NVIDIA GeForce GTX 1660 SUPER (6180 MiB, 5411 MiB free)`.
pub fn parse_list_devices(output: &str) -> Vec<RuntimeDevice> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (id, rest) = line.split_once(':')?;
            let id = id.trim();
            let known = [
                "Vulkan", "CUDA", "ROCm", "SYCL", "Metal", "OpenCL", "CANN", "BLAS",
            ];
            if !known.iter().any(|k| id.starts_with(k)) || id.contains(' ') {
                return None;
            }
            let rest = rest.trim();
            let (name, mem) = match rest.rfind('(') {
                Some(pos) if rest.ends_with(')') => {
                    (rest[..pos].trim(), Some(&rest[pos + 1..rest.len() - 1]))
                }
                _ => (rest, None),
            };
            let mut total = None;
            let mut free = None;
            if let Some(mem) = mem {
                for part in mem.split(',') {
                    let part = part.trim();
                    let number = part
                        .split_whitespace()
                        .next()
                        .and_then(|n| n.parse::<u64>().ok());
                    if part.ends_with("free") {
                        free = number;
                    } else {
                        total = number;
                    }
                }
            }
            Some(RuntimeDevice {
                id: id.to_string(),
                name: name.to_string(),
                total_mib: total,
                free_mib: free,
            })
        })
        .collect()
}

fn normalize(name: &str) -> String {
    name.to_ascii_lowercase()
        .replace("(r)", "")
        .replace("(tm)", "")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// The runtime device that is the same adapter as `gpu` (by name, then by unique vendor word).
pub fn map_adapter<'a>(gpu: &GpuInfo, devices: &'a [RuntimeDevice]) -> Option<&'a RuntimeDevice> {
    let want = normalize(&gpu.name);
    if want.is_empty() {
        return None;
    }
    let vulkan: Vec<&RuntimeDevice> = devices
        .iter()
        .filter(|d| d.id.starts_with("Vulkan"))
        .collect();
    if let Some(exact) = vulkan.iter().find(|d| normalize(&d.name) == want) {
        return Some(exact);
    }
    if let Some(partial) = vulkan.iter().find(|d| {
        let have = normalize(&d.name);
        !have.is_empty() && (have.contains(&want) || want.contains(&have))
    }) {
        return Some(partial);
    }
    // Fall back to vendor: only when exactly one runtime device has the vendor's name.
    let vendor = match gpu.vendor_id {
        0x10de => "nvidia",
        0x1002 => "amd",
        0x8086 => "intel",
        _ => return None,
    };
    let mut matches = vulkan
        .iter()
        .filter(|d| normalize(&d.name).contains(vendor));
    let first = matches.next()?;
    matches.next().is_none().then_some(*first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(name: &str, vendor: u32) -> GpuInfo {
        GpuInfo {
            name: name.into(),
            vendor_id: vendor,
            discrete: vendor != 0x8086,
            ..GpuInfo::default()
        }
    }

    const SINGLE: &str =
        "Available devices:\n  Vulkan0: NVIDIA GeForce GTX 1660 SUPER (6180 MiB, 5411 MiB free)\n";
    const OPTIMUS: &str = "ggml_vulkan: Found 2 Vulkan devices:\nAvailable devices:\n  Vulkan0: Intel(R) UHD Graphics 630 (16259 MiB, 15000 MiB free)\n  Vulkan1: NVIDIA GeForce RTX 3060 Laptop GPU (6144 MiB, 5900 MiB free)\n";
    const AMD_SWITCHABLE: &str = "Available devices:\n  Vulkan0: AMD Radeon(TM) Graphics (2048 MiB, 1900 MiB free)\n  Vulkan1: AMD Radeon RX 6600M (8176 MiB, 8000 MiB free)\n";
    const IGPU_ONLY: &str =
        "Available devices:\n  Vulkan0: Intel(R) Iris(R) Xe Graphics (8000 MiB, 7600 MiB free)\n";
    const NONE: &str = "Available devices:\n";

    #[test]
    fn parses_this_pc() {
        let devices = parse_list_devices(SINGLE);
        assert_eq!(
            devices,
            vec![RuntimeDevice {
                id: "Vulkan0".into(),
                name: "NVIDIA GeForce GTX 1660 SUPER".into(),
                total_mib: Some(6180),
                free_mib: Some(5411),
            }]
        );
        let mapped = map_adapter(&gpu("NVIDIA GeForce GTX 1660 SUPER", 0x10de), &devices).unwrap();
        assert_eq!(mapped.id, "Vulkan0");
        assert!(parse_list_devices(NONE).is_empty());
    }

    #[test]
    fn optimus_maps_the_nvidia_gpu_to_vulkan1() {
        let devices = parse_list_devices(OPTIMUS);
        assert_eq!(devices.len(), 2);
        let mapped =
            map_adapter(&gpu("NVIDIA GeForce RTX 3060 Laptop GPU", 0x10de), &devices).unwrap();
        assert_eq!(mapped.id, "Vulkan1");
        let igpu = map_adapter(&gpu("Intel(R) UHD Graphics 630", 0x8086), &devices).unwrap();
        assert_eq!(igpu.id, "Vulkan0");
    }

    #[test]
    fn amd_switchable_maps_by_name_not_vendor() {
        let devices = parse_list_devices(AMD_SWITCHABLE);
        let mapped = map_adapter(&gpu("AMD Radeon RX 6600M", 0x1002), &devices).unwrap();
        assert_eq!(mapped.id, "Vulkan1");
        // Two AMD devices and no name match: no guess.
        assert!(map_adapter(&gpu("AMD Radeon Pro W7600", 0x1002), &devices).is_none());
    }

    #[test]
    fn igpu_only_has_no_discrete_match() {
        let devices = parse_list_devices(IGPU_ONLY);
        assert!(map_adapter(&gpu("NVIDIA GeForce GTX 1050", 0x10de), &devices).is_none());
    }
}
