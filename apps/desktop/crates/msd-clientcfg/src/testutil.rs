//! Scratch folders for tests: `D:\msd-tmp\mcp` when drive D: exists (lane rule: large test
//! files stay off C:), else the system temp folder. Never a real assistant config folder.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn scratch(name: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let base = std::env::var_os("MSD_TEST_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let d = PathBuf::from(r"D:\msd-tmp\mcp");
            if PathBuf::from(r"D:\").exists() {
                d
            } else {
                std::env::temp_dir().join("msd-tmp-mcp")
            }
        });
    let unique = format!(
        "{name}-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    );
    let dir = base.join(unique);
    std::fs::create_dir_all(&dir).expect("scratch folder");
    dir
}
