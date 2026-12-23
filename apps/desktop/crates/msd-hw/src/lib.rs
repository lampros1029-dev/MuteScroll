//! Hardware probe and later benchmark.

pub mod bench;
pub mod probe;

pub use probe::{probe, tier_guess, HardwareProfile};
