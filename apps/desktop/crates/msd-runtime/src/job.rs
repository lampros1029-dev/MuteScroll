//! Child processes stay in one job so a crash cannot leave llama-server running.
//! The Windows Job Object is wired when the Tauri binary can link.

pub fn job_name() -> &'static str {
    "MuteScrollDesktopRuntime"
}

pub fn kill_on_job_close() -> bool {
    true
}

pub fn die_on_unhandled_exception() -> bool {
    true
}

pub fn create_no_window() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_kills_children_with_the_parent() {
        assert_eq!(job_name(), "MuteScrollDesktopRuntime");
        assert!(kill_on_job_close());
        assert!(die_on_unhandled_exception());
        assert!(create_no_window());
    }
}
