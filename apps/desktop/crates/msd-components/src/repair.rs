//! Repair actions the Help screen can offer. File replacement waits for the downloader.

pub fn repair_actions() -> [&'static str; 4] {
    [
        "Verify files",
        "Rebuild search index",
        "Restore database backup",
        "Reset settings",
    ]
}
