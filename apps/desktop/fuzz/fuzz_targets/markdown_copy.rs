#![no_main]
// cargo +nightly fuzz run markdown_copy (see fuzz/README.md)
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| msd_fuzz::markdown_copy(data));
