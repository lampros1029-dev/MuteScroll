#![no_main]
// cargo +nightly fuzz run docx (see fuzz/README.md)
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| msd_fuzz::docx(data));
