//! Update checks send only the app version. Install waits for a signed build.

pub fn user_agent(version: &str) -> String {
    format!("MuteScrollDesktop/{version}")
}

pub fn install_blocked_during_answer(answer_in_progress: bool) -> bool {
    answer_in_progress
}
