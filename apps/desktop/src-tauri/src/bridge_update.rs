//! Bridge updates rename the running exe into bin\old. Live copy waits for install.

pub fn bridge_file_name() -> &'static str {
    "mutescroll-desktop-mcp.exe"
}

pub fn needs_replace(installed_hash: &str, bundled_hash: &str) -> bool {
    !installed_hash.is_empty() && installed_hash != bundled_hash
}
