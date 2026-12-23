//! Safe mode: no GPU, no chat autoload. MCP stays available.

pub fn requested(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--safe-mode")
}

pub fn banner() -> &'static str {
    msd_diag::safe_mode_banner()
}
