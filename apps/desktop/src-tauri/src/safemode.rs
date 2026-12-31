//! Safe mode: no GPU, no chat autoload, no background embedding, no update install.
//! MCP stays available. Entered by `--safe-mode`, or after two failed starts in the last three.

use msd_types::texts::texts;
use msd_types::Lang;

/// Process environment flag read by the runtime (L2) and the engine before loading models.
pub const SAFE_MODE_ENV: &str = "MSD_SAFE_MODE";

pub fn requested(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--safe-mode")
}

pub fn banner(language: &str) -> &'static str {
    texts(Lang::of(language)).safe_mode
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
