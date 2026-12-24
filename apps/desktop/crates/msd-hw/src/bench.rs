//! Benchmark results (`state\bench.json`), used for honest promises ("answers start in about
//! 4 s") and token budgets. The runtime measures them; this module stores and compares them.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BenchResult {
    /// `gpu` or `cpu`.
    #[serde(default)]
    pub device: String,
    /// Runtime device id, for example `Vulkan0` or `none`.
    #[serde(default)]
    pub runtime_device: String,
    #[serde(default)]
    pub model_id: String,
    /// Prompt tokens per second.
    pub pp_tps: f32,
    /// Generated tokens per second.
    pub tg_tps: f32,
    /// Time to first token for the benchmark prompt, in milliseconds.
    #[serde(default)]
    pub ttft_ms: u64,
    /// GPU driver or runtime version the result belongs to; a change triggers a rerun.
    #[serde(default)]
    pub driver: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BenchFile {
    #[serde(default)]
    pub results: Vec<BenchResult>,
    /// The device chat uses after the benchmark: `gpu` or `cpu`.
    #[serde(default)]
    pub chosen: String,
}

pub fn empty_bench() -> BenchResult {
    BenchResult::default()
}

/// Keep the faster passing backend. A GPU result is accepted only if its greedy output agreed
/// with the CPU run (`gpu_agrees`).
pub fn choose_device(
    cpu: Option<&BenchResult>,
    gpu: Option<&BenchResult>,
    gpu_agrees: bool,
) -> &'static str {
    match (cpu, gpu) {
        (_, Some(g)) if gpu_agrees && g.tg_tps > 0.0 => match cpu {
            Some(c) if c.tg_tps >= g.tg_tps => "cpu",
            _ => "gpu",
        },
        _ => "cpu",
    }
}

pub fn load(data_root: &Path) -> Option<BenchFile> {
    let text =
        std::fs::read_to_string(crate::tier::state_dir(data_root).join("bench.json")).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn save(data_root: &Path, file: &BenchFile) -> std::io::Result<()> {
    let dir = crate::tier::state_dir(data_root);
    std::fs::create_dir_all(&dir)?;
    let text = serde_json::to_string_pretty(file).map_err(std::io::Error::other)?;
    std::fs::write(dir.join("bench.json"), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(device: &str, tg: f32) -> BenchResult {
        BenchResult {
            device: device.into(),
            tg_tps: tg,
            pp_tps: tg * 10.0,
            ..BenchResult::default()
        }
    }

    #[test]
    fn faster_agreeing_backend_wins() {
        assert_eq!(
            choose_device(Some(&r("cpu", 8.0)), Some(&r("gpu", 40.0)), true),
            "gpu"
        );
        assert_eq!(
            choose_device(Some(&r("cpu", 8.0)), Some(&r("gpu", 40.0)), false),
            "cpu"
        );
        assert_eq!(
            choose_device(Some(&r("cpu", 50.0)), Some(&r("gpu", 40.0)), true),
            "cpu"
        );
        assert_eq!(choose_device(None, None, true), "cpu");
        assert_eq!(empty_bench().tg_tps, 0.0);
    }
}
