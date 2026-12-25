#![no_main]
// cargo +nightly fuzz run ingest_bytes (see fuzz/README.md)
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| msd_fuzz::ingest_bytes(data));
