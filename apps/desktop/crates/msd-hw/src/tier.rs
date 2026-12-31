//! Tier rules (plan 4.3) with T3 hysteresis.
//!
//! T0 Search only: RAM < 6 GB, or no AVX2 (unless the user opted into chat anyway).
//! T1 Lite: RAM 6 to < 12 GB, no qualifying discrete GPU. Starter on CPU, ctx 4096.
//! T2 Standard: RAM ≥ 12 GB, no qualifying discrete GPU. CPU, ctx 8192.
//! T3 GPU: a discrete GPU whose budget − usage − 1 GiB ≥ 3.5 GB, RAM ≥ 8 GB. ctx 8192.
//! Once T3 is chosen it stays unless two consecutive launches measure < 3.0 GB.

use std::path::{Path, PathBuf};

use msd_types::api::GpuInfo;
use serde::{Deserialize, Serialize};

use crate::denylist::{self, DenyEntry};
use crate::probe::HardwareProfile;

pub const VRAM_MARGIN_MB: u64 = 1024;
pub const T3_FREE_VRAM_MB: u64 = 3584;
pub const T3_KEEP_VRAM_MB: u64 = 3072;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    T0,
    T1,
    T2,
    T3,
}

impl Tier {
    pub fn key(self) -> &'static str {
        match self {
            Tier::T0 => "t0",
            Tier::T1 => "t1",
            Tier::T2 => "t2",
            Tier::T3 => "t3",
        }
    }

    /// Chat context per tier (plan 4.4 / 4.5).
    pub fn chat_ctx(self) -> u32 {
        match self {
            Tier::T0 | Tier::T1 => 4096,
            Tier::T2 | Tier::T3 => 8192,
        }
    }

    /// Minutes of idle before the chat model unloads (plan 4.4).
    pub fn chat_idle_unload_mins(self) -> u64 {
        match self {
            Tier::T0 | Tier::T1 => 10,
            Tier::T2 | Tier::T3 => 30,
        }
    }

    /// T2 and T3 (12 GB of memory or more) load the reranker at the start and keep it; T1 loads
    /// it on the first search.
    pub fn eager_rerank(self) -> bool {
        matches!(self, Tier::T2 | Tier::T3)
    }

    /// T3 keeps the chat model resident from the start; T1/T2 load it on the first question.
    pub fn eager_chat(self) -> bool {
        self == Tier::T3
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TierChoice {
    pub tier: Tier,
    /// Plain reason for the hardware card.
    pub reason: String,
    /// Index into `HardwareProfile::gpus` of the adapter chat should use, if any.
    pub gpu: Option<usize>,
}

/// Remembered between launches in `state\hw.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TierHistory {
    #[serde(default)]
    pub last_tier: Option<Tier>,
    /// Consecutive launches that measured less than 3.0 GB free VRAM while on T3.
    #[serde(default)]
    pub low_vram_launches: u32,
    /// The user (or two GPU crashes) forced answers onto the CPU.
    #[serde(default)]
    pub force_cpu: bool,
}

pub fn free_vram_after_margin_mb(gpu: &GpuInfo) -> u64 {
    let budget = gpu.budget_mb.unwrap_or(gpu.dedicated_vram_mb);
    budget
        .saturating_sub(gpu.usage_mb.unwrap_or(0))
        .saturating_sub(VRAM_MARGIN_MB)
}

/// The discrete adapter with the most free VRAM.
pub fn best_discrete(gpus: &[GpuInfo]) -> Option<(usize, u64)> {
    best_discrete_allowed(gpus, &[])
}

/// The discrete adapter with the most free VRAM that `denied` does not list.
pub fn best_discrete_allowed(gpus: &[GpuInfo], denied: &[DenyEntry]) -> Option<(usize, u64)> {
    best_discrete_where(gpus, &|g| denylist::denied_by(g, denied).is_some())
}

/// The discrete adapter with the most free VRAM that `is_denied` lets through.
pub fn best_discrete_where(
    gpus: &[GpuInfo],
    is_denied: &dyn Fn(&GpuInfo) -> bool,
) -> Option<(usize, u64)> {
    gpus.iter()
        .enumerate()
        .filter(|(_, g)| g.discrete && !g.software)
        .filter(|(_, g)| !is_denied(g))
        .map(|(i, g)| (i, free_vram_after_margin_mb(g)))
        .max_by_key(|(_, free)| *free)
}

/// Below this the PC runs search only, whatever the person chose (plan 4.3: less than 6 GB; a
/// 6 GB PC reports a little less).
const ANSWERS_MIN_RAM_GB: f64 = 5.5;

/// False on a PC whose memory is too small for an answer model. Nothing should offer one there.
pub fn answers_possible(hw: &HardwareProfile) -> bool {
    hw.ram_total_mb as f64 / 1024.0 >= ANSWERS_MIN_RAM_GB
}

/// Tier choice with the compiled-in [`denylist::GPU_DENYLIST`].
pub fn choose_tier(
    hw: &HardwareProfile,
    history: &TierHistory,
    chat_opt_in_without_avx2: bool,
) -> (TierChoice, TierHistory) {
    choose_tier_with(
        hw,
        history,
        chat_opt_in_without_avx2,
        denylist::GPU_DENYLIST,
    )
}

/// Tier choice; a discrete adapter on `denied` never gets T3.
pub fn choose_tier_with(
    hw: &HardwareProfile,
    history: &TierHistory,
    chat_opt_in_without_avx2: bool,
    denied: &[DenyEntry],
) -> (TierChoice, TierHistory) {
    choose_tier_by(hw, history, chat_opt_in_without_avx2, &|g| {
        denylist::denied_by(g, denied).is_some()
    })
}

/// Tier choice; a discrete adapter `is_denied` accepts never gets T3 (the compiled-in list and,
/// once it exists, the signed manifest's `gpu_denylist`).
pub fn choose_tier_by(
    hw: &HardwareProfile,
    history: &TierHistory,
    chat_opt_in_without_avx2: bool,
    is_denied: &dyn Fn(&GpuInfo) -> bool,
) -> (TierChoice, TierHistory) {
    let ram_gb = hw.ram_total_mb as f64 / 1024.0;
    let mut next = history.clone();
    let choice = if !answers_possible(hw) {
        TierChoice {
            tier: Tier::T0,
            reason: "This PC has less than 6 GB of memory, so it runs search only.".into(),
            gpu: None,
        }
    } else if !hw.avx2 && !chat_opt_in_without_avx2 {
        TierChoice {
            tier: Tier::T0,
            reason: "This processor has no AVX2, so answers would be very slow. Search is instant."
                .into(),
            gpu: None,
        }
    } else {
        let gpu = if hw.emulated || history.force_cpu {
            None
        } else {
            best_discrete_where(&hw.gpus, is_denied)
        };
        // The best card is on the denylist (and no other card qualifies): say so.
        let deny_note = gpu.is_none()
            && !hw.emulated
            && !history.force_cpu
            && hw
                .gpus
                .iter()
                .any(|g| g.discrete && !g.software && is_denied(g));
        let was_t3 = history.last_tier == Some(Tier::T3);
        let t3 = match gpu {
            Some((index, free)) if ram_gb >= 7.5 => {
                // New PCs need 3.5 GB; a PC already on T3 keeps it down to 3.0 GB.
                let enough = free >= T3_FREE_VRAM_MB || (was_t3 && free >= T3_KEEP_VRAM_MB);
                if enough {
                    next.low_vram_launches = 0;
                    Some(index)
                } else if was_t3 && history.low_vram_launches < 1 {
                    // First low launch: stay on T3 (hysteresis), remember it.
                    next.low_vram_launches = history.low_vram_launches + 1;
                    Some(index)
                } else {
                    next.low_vram_launches = history.low_vram_launches + 1;
                    None
                }
            }
            _ => None,
        };
        match t3 {
            Some(index) => TierChoice {
                tier: Tier::T3,
                reason: format!(
                    "Answers run on the graphics card ({}).",
                    hw.gpus[index].name
                ),
                gpu: Some(index),
            },
            None if deny_note => TierChoice {
                tier: if ram_gb >= 11.5 { Tier::T2 } else { Tier::T1 },
                reason: "Answers run on the processor: this graphics card and driver have a known problem with the answer engine. A newer graphics driver may fix it.".into(),
                gpu: None,
            },
            None if ram_gb >= 11.5 => TierChoice {
                tier: Tier::T2,
                reason: "Answers run on the processor with the standard model.".into(),
                gpu: None,
            },
            None => TierChoice {
                tier: Tier::T1,
                reason: "Answers run on the processor with the small model.".into(),
                gpu: None,
            },
        }
    };
    next.last_tier = Some(choice.tier);
    (choice, next)
}

pub fn state_dir(data_root: &Path) -> PathBuf {
    data_root.join("state")
}

pub fn load_history(data_root: &Path) -> TierHistory {
    std::fs::read_to_string(state_dir(data_root).join("hw.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_history(data_root: &Path, history: &TierHistory) -> std::io::Result<()> {
    let dir = state_dir(data_root);
    std::fs::create_dir_all(&dir)?;
    let text = serde_json::to_string_pretty(history).map_err(std::io::Error::other)?;
    std::fs::write(dir.join("hw.json"), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(ram_gb: u64, avx2: bool, gpus: Vec<GpuInfo>) -> HardwareProfile {
        HardwareProfile {
            cpu_name: "Test CPU".into(),
            physical_cores: 6,
            logical_cpus: 12,
            avx: true,
            avx2,
            avx512: false,
            ram_total_mb: ram_gb * 1024,
            ram_available_mb: ram_gb * 512,
            gpus,
            emulated: false,
        }
    }

    fn gtx1660s(usage_mb: u64) -> GpuInfo {
        GpuInfo {
            name: "NVIDIA GeForce GTX 1660 SUPER".into(),
            vendor_id: 0x10de,
            device_id: 0x21c4,
            dedicated_vram_mb: 5980,
            budget_mb: Some(5600),
            usage_mb: Some(usage_mb),
            discrete: true,
            software: false,
            driver_version: Some("32.0.15.6094".into()),
        }
    }

    fn intel_igpu() -> GpuInfo {
        GpuInfo {
            name: "Intel(R) UHD Graphics 620".into(),
            vendor_id: 0x8086,
            device_id: 0x5917,
            dedicated_vram_mb: 128,
            budget_mb: Some(3000),
            usage_mb: Some(100),
            discrete: false,
            software: false,
            driver_version: Some("31.0.101.2111".into()),
        }
    }

    #[test]
    fn operator_pc_is_t3_on_the_gtx_1660_super() {
        let hw = pc(16, true, vec![gtx1660s(600)]);
        let (choice, history) = choose_tier(&hw, &TierHistory::default(), false);
        assert_eq!(choice.tier, Tier::T3);
        assert_eq!(choice.gpu, Some(0));
        assert_eq!(history.last_tier, Some(Tier::T3));
        assert_eq!(Tier::T3.chat_ctx(), 8192);
        assert!(Tier::T3.eager_chat());
    }

    #[test]
    fn less_than_6_gb_never_gets_answers_and_an_old_processor_does_when_asked() {
        assert!(!answers_possible(&pc(4, true, vec![])));
        assert!(answers_possible(&pc(6, false, vec![])));
        let tier = |hw: HardwareProfile| choose_tier(&hw, &TierHistory::default(), true).0.tier;
        assert_eq!(tier(pc(4, false, vec![])), Tier::T0);
        assert_eq!(tier(pc(8, false, vec![])), Tier::T1);
    }

    #[test]
    fn small_and_old_pcs() {
        assert_eq!(
            choose_tier(&pc(4, true, vec![]), &TierHistory::default(), false)
                .0
                .tier,
            Tier::T0
        );
        assert_eq!(
            choose_tier(&pc(16, false, vec![]), &TierHistory::default(), false)
                .0
                .tier,
            Tier::T0
        );
        assert_eq!(
            choose_tier(&pc(16, false, vec![]), &TierHistory::default(), true)
                .0
                .tier,
            Tier::T2
        );
        assert_eq!(
            choose_tier(
                &pc(8, true, vec![intel_igpu()]),
                &TierHistory::default(),
                false
            )
            .0
            .tier,
            Tier::T1
        );
        assert_eq!(
            choose_tier(
                &pc(16, true, vec![intel_igpu()]),
                &TierHistory::default(),
                false
            )
            .0
            .tier,
            Tier::T2
        );
        assert_eq!(Tier::T1.chat_ctx(), 4096);
        assert_eq!(Tier::T1.chat_idle_unload_mins(), 10);
    }

    #[test]
    fn optimus_laptop_picks_the_nvidia_adapter() {
        let hw = pc(16, true, vec![intel_igpu(), gtx1660s(300)]);
        let (choice, _) = choose_tier(&hw, &TierHistory::default(), false);
        assert_eq!(choice.tier, Tier::T3);
        assert_eq!(choice.gpu, Some(1));
    }

    #[test]
    fn t3_hysteresis_needs_two_low_launches() {
        let hw_ok = pc(16, true, vec![gtx1660s(600)]);
        let (_, h1) = choose_tier(&hw_ok, &TierHistory::default(), false);
        // Budget 5600 − usage 2000 − 1024 = 2576 MB: below the 3.0 GB keep line.
        let hw_low = pc(16, true, vec![gtx1660s(2000)]);
        let (c2, h2) = choose_tier(&hw_low, &h1, false);
        assert_eq!(c2.tier, Tier::T3, "first low launch keeps T3");
        let (c3, h3) = choose_tier(&hw_low, &h2, false);
        assert_eq!(c3.tier, Tier::T2, "second low launch drops to T2");
        assert_eq!(h3.last_tier, Some(Tier::T2));
        // Between 3.0 and 3.5 GB a T3 PC stays, a new PC does not get T3.
        let hw_mid = pc(16, true, vec![gtx1660s(1300)]);
        assert_eq!(choose_tier(&hw_mid, &h1, false).0.tier, Tier::T3);
        assert_eq!(
            choose_tier(&hw_mid, &TierHistory::default(), false).0.tier,
            Tier::T2
        );
    }

    #[test]
    fn forced_cpu_and_emulation_skip_the_gpu() {
        let history = TierHistory {
            force_cpu: true,
            ..TierHistory::default()
        };
        assert_eq!(
            choose_tier(&pc(16, true, vec![gtx1660s(600)]), &history, false)
                .0
                .tier,
            Tier::T2
        );
        let mut arm = pc(16, true, vec![gtx1660s(600)]);
        arm.emulated = true;
        assert_eq!(
            choose_tier(&arm, &TierHistory::default(), false).0.tier,
            Tier::T2
        );
    }

    #[test]
    fn a_denied_card_and_driver_never_get_the_gpu_tier() {
        let deny = [DenyEntry {
            vendor_id: 0x10de,
            device_id: Some(0x21c4),
            driver_below: Some([32, 0, 15, 7000]),
            reason: "test",
        }];
        let hw = pc(16, true, vec![gtx1660s(600)]);
        let (choice, _) = choose_tier_with(&hw, &TierHistory::default(), false, &deny);
        assert_eq!(choice.tier, Tier::T2);
        assert_eq!(choice.gpu, None);
        assert!(choice.reason.contains("known problem"), "{}", choice.reason);
        // A newer driver is fine again.
        let mut newer = gtx1660s(600);
        newer.driver_version = Some("32.0.15.7216".into());
        let (choice, _) = choose_tier_with(
            &pc(16, true, vec![newer]),
            &TierHistory::default(),
            false,
            &deny,
        );
        assert_eq!(choice.tier, Tier::T3);
        // Another qualifying card is used instead of the denied one.
        let mut other = gtx1660s(600);
        other.device_id = 0x2504;
        let (choice, _) = choose_tier_with(
            &pc(16, true, vec![gtx1660s(600), other]),
            &TierHistory::default(),
            false,
            &deny,
        );
        assert_eq!((choice.tier, choice.gpu), (Tier::T3, Some(1)));
        // On 8 GB the processor tier is T1.
        let (choice, _) = choose_tier_with(
            &pc(8, true, vec![gtx1660s(600)]),
            &TierHistory::default(),
            false,
            &deny,
        );
        assert_eq!(choice.tier, Tier::T1);
        // The shipped list keeps this PC on T3.
        assert_eq!(
            choose_tier(&hw, &TierHistory::default(), false).0.tier,
            Tier::T3
        );
        // Any other check (the signed manifest's list) works the same way.
        let (choice, _) = choose_tier_by(&hw, &TierHistory::default(), false, &|g| {
            g.vendor_id == 0x10de
        });
        assert_eq!(choice.tier, Tier::T2);
        assert!(choice.reason.contains("known problem"));
    }

    #[test]
    fn history_round_trips() {
        let dir = std::env::var_os("MSD_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("msd-hw-{}", std::process::id()));
        let h = TierHistory {
            last_tier: Some(Tier::T3),
            low_vram_launches: 1,
            force_cpu: false,
        };
        save_history(&dir, &h).unwrap();
        assert_eq!(load_history(&dir), h);
        std::fs::remove_dir_all(&dir).ok();
    }
}
