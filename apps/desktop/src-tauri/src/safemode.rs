//! Safe mode: no GPU, no chat autoload, no background embedding, no update install.
//! MCP stays available. Entered by `--safe-mode`, or after two failed starts in the last three.

/// Process environment flag read by the runtime (L2) and the engine before loading models.
pub const SAFE_MODE_ENV: &str = "MSD_SAFE_MODE";

pub fn requested(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--safe-mode")
}

pub fn banner(language: &str) -> &'static str {
    if language == "el" {
        msd_diag::safemode::safe_mode_banner_el()
    } else {
        msd_diag::safe_mode_banner()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_and_banner() {
        assert!(requested(&["x".into(), "--safe-mode".into()]));
        assert!(!requested(&["x".into()]));
        assert!(banner("en").contains("safe mode"));
        assert!(banner("el").contains("ασφαλή"));
    }
}
