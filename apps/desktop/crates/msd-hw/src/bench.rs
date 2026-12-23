//! Benchmark results are stored after the starter model lands.

#[derive(Debug, Clone, Default)]
pub struct BenchResult {
    pub pp_tps: f32,
    pub tg_tps: f32,
}

pub fn empty_bench() -> BenchResult {
    BenchResult::default()
}
