//! Download the pinned components with the app's own downloader (dev and CI use).
//!
//!   $env:MSD_DATA_ROOT = "D:\msd-dev-data"
//!   cargo run -p msd-components --example fetch_components [-- <id> ...]
//!
//! Files go to `<data root>\components`. Each file is resumed if a part exists, verified against
//! the compiled-in SHA-256, and (for the runtime zip) unpacked. Nothing else is downloaded.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use msd_components::{Manager, Manifest, NetConfig};
use msd_types::paths;

fn main() {
    let root = paths::data_root();
    let dir = paths::components_dir_in(&root, None);
    println!("components folder: {}", dir.display());
    let manager = Manager::new(Manifest::compiled(), &dir, NetConfig::default());
    let last = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(10)));
    let printed = Arc::clone(&last);
    manager.set_listener(Some(Arc::new(
        move |e: &msd_types::api::ComponentProgress| {
            let mut at = printed.lock().unwrap();
            let important = e.status != "downloading";
            if important || at.elapsed() >= Duration::from_secs(5) {
                *at = Instant::now();
                println!(
                    "{:<8} {:<11} {:>5.1}%  {:>7.1} MB / {:>7.1} MB  {:>6} KB/s  eta {}{}",
                    e.id,
                    e.status,
                    e.received as f64 * 100.0 / e.total.max(1) as f64,
                    e.received as f64 / 1e6,
                    e.total as f64 / 1e6,
                    e.speed_bps.map(|s| s / 1000).unwrap_or(0),
                    e.eta_secs
                        .map(|s| format!("{s}s"))
                        .unwrap_or_else(|| "-".into()),
                    e.error
                        .as_ref()
                        .map(|m| format!("  ({m})"))
                        .unwrap_or_default()
                );
            }
        },
    )));
    let ids: Vec<String> = std::env::args().skip(1).collect();
    let started = Instant::now();
    if ids.is_empty() {
        manager.start_all();
    } else {
        for id in &ids {
            if let Err(e) = manager.start(id) {
                eprintln!("{id}: {e}");
            }
        }
    }
    if !manager.wait_idle(Duration::from_secs(3 * 3600)) {
        eprintln!("timed out");
        std::process::exit(2);
    }
    println!("finished in {:.1} s", started.elapsed().as_secs_f64());
    let failed = manager.verify_all();
    let mut ok = failed.is_empty();
    for row in manager.list() {
        println!(
            "{:<8} {:<8} {} {}",
            row.id,
            row.status,
            row.folder.unwrap_or_default(),
            row.error.unwrap_or_default()
        );
        if !ids.is_empty() && !ids.contains(&row.id) {
            continue;
        }
        ok &= row.status == "ready";
    }
    if !failed.is_empty() {
        eprintln!("verify failed: {failed:?}");
    }
    std::process::exit(if ok { 0 } else { 1 });
}
