//! Ignored benchmark (ULTRAPLAN 3.15): 100k chunks, warm p95 search under 300 ms on this PC.
//! Run in release on the HDD/SSD you want to measure:
//! `cargo test -p msd-eval --release --test bench -- --ignored --nocapture`
//! (`MSD_BENCH_DIR` picks the folder; default `D:\msd-tmp\engine\bench-100k`).

#[test]
#[ignore]
fn search_p95_under_300_ms_at_100k_chunks() {
    let report = msd_eval::bench::run(&msd_eval::bench::default_dir(), 100_000, 300).unwrap();
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    assert!(report.chunks >= 100_000);
    assert!(
        report.keyword.p95_ms < 300.0,
        "keyword p95 {} ms",
        report.keyword.p95_ms
    );
    assert!(
        report.hybrid.p95_ms < 300.0,
        "hybrid p95 {} ms",
        report.hybrid.p95_ms
    );
}
