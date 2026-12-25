#![no_main]
// cargo +nightly fuzz run json (see fuzz/README.md)
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| msd_fuzz::json(data));
