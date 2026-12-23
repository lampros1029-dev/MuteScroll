//! Safe mode: no GPU, no chat autoload, MCP stays available.

pub fn should_enter_safe_mode(failed_starts_in_last_three: u8, flag: bool) -> bool {
    flag || failed_starts_in_last_three >= 2
}

pub fn safe_mode_banner() -> &'static str {
    "MuteScroll Desktop started in safe mode after a problem. Your libraries are safe."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_loop_enters_safe_mode() {
        assert!(should_enter_safe_mode(2, false));
        assert!(!should_enter_safe_mode(1, false));
        assert!(should_enter_safe_mode(0, true));
    }
}
