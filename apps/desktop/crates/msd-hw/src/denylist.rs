//! Compiled-in GPU denylist (plan 4.3): graphics adapters and driver ranges known to crash or
//! give garbage with the Vulkan backend. A matching adapter never gets the T3 (GPU) tier; answers
//! run on the processor. Entries come from the GPU incidents the app records locally after a
//! crash or a display driver reset (`logs\gpu-incidents.json`, in the diagnostics zip the person
//! chooses to send); nothing is reported automatically.
//!
//! The signed components manifest (plan 7.5) may add entries later; until it exists this list
//! is the only source.

use msd_types::api::GpuInfo;

/// One denied adapter or driver range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DenyEntry {
    /// PCI vendor id (0x10de NVIDIA, 0x1002 AMD, 0x8086 Intel).
    pub vendor_id: u32,
    /// PCI device id; `None` matches every device of the vendor.
    pub device_id: Option<u32>,
    /// Drivers older than this (`a.b.c.d`) match; `None` matches every driver.
    pub driver_below: Option<[u16; 4]>,
    /// Why (for the log and the hardware card).
    pub reason: &'static str,
}

/// The shipped list. Empty until an incident shows a bad vendor, device and driver: add the
/// entry here with the incident's ids and the first driver that works.
pub const GPU_DENYLIST: &[DenyEntry] = &[];

/// `a.b.c.d` (fewer parts are padded with zeros).
pub fn parse_driver_version(text: &str) -> Option<[u16; 4]> {
    let mut out = [0u16; 4];
    let mut parts = text.trim().split('.');
    for slot in out.iter_mut() {
        match parts.next() {
            Some(p) => *slot = p.trim().parse().ok()?,
            None => break,
        }
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

impl DenyEntry {
    /// Does this entry deny `gpu`? An entry with a driver bound does not match an adapter whose
    /// driver version is unknown (the bound cannot be checked).
    pub fn matches(&self, gpu: &GpuInfo) -> bool {
        if gpu.vendor_id != self.vendor_id {
            return false;
        }
        if self.device_id.is_some_and(|d| d != gpu.device_id) {
            return false;
        }
        match self.driver_below {
            None => true,
            Some(bound) => gpu
                .driver_version
                .as_deref()
                .and_then(parse_driver_version)
                .is_some_and(|v| v < bound),
        }
    }
}

/// The first entry of `list` that denies `gpu`.
pub fn denied_by<'a>(gpu: &GpuInfo, list: &'a [DenyEntry]) -> Option<&'a DenyEntry> {
    list.iter().find(|e| e.matches(gpu))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(vendor_id: u32, device_id: u32, driver: Option<&str>) -> GpuInfo {
        GpuInfo {
            name: "GPU".into(),
            vendor_id,
            device_id,
            driver_version: driver.map(str::to_string),
            discrete: true,
            ..GpuInfo::default()
        }
    }

    #[test]
    fn driver_versions_compare_part_by_part() {
        assert_eq!(
            parse_driver_version("32.0.15.6094"),
            Some([32, 0, 15, 6094])
        );
        assert_eq!(parse_driver_version("31.0"), Some([31, 0, 0, 0]));
        assert_eq!(parse_driver_version("1.2.3.4.5"), None);
        assert_eq!(parse_driver_version("x.1"), None);
        assert!(parse_driver_version("31.0.101.2111") < parse_driver_version("31.0.101.4502"));
        assert!(parse_driver_version("9.0.0.0") < parse_driver_version("10.0.0.0"));
    }

    #[test]
    fn entries_match_vendor_device_and_driver_range() {
        let list = [
            DenyEntry {
                vendor_id: 0x1002,
                device_id: Some(0x15d8),
                driver_below: Some([31, 0, 12000, 0]),
                reason: "test: old Vega iGPU driver",
            },
            DenyEntry {
                vendor_id: 0x8086,
                device_id: None,
                driver_below: None,
                reason: "test: every Intel adapter",
            },
        ];
        let old_amd = gpu(0x1002, 0x15d8, Some("30.0.13025.1000"));
        let new_amd = gpu(0x1002, 0x15d8, Some("31.0.24027.1012"));
        let other_amd = gpu(0x1002, 0x73ff, Some("30.0.13025.1000"));
        let unknown_driver = gpu(0x1002, 0x15d8, None);
        let intel = gpu(0x8086, 0x9a49, None);
        let nvidia = gpu(0x10de, 0x21c4, Some("32.0.15.6094"));
        assert_eq!(
            denied_by(&old_amd, &list).map(|e| e.reason),
            Some(list[0].reason)
        );
        assert!(denied_by(&new_amd, &list).is_none());
        assert!(denied_by(&other_amd, &list).is_none());
        assert!(denied_by(&unknown_driver, &list).is_none());
        assert_eq!(denied_by(&intel, &list).map(|e| e.vendor_id), Some(0x8086));
        assert!(denied_by(&nvidia, &list).is_none());
        // The shipped list denies nothing on this PC's card.
        assert!(denied_by(&nvidia, GPU_DENYLIST).is_none());
    }
}
