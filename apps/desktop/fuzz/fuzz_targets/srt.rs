#![no_main]
// cargo +nightly fuzz run srt (see fuzz/README.md)
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| msd_fuzz::srt(data));
