//! Named-pipe MCP host stubs. Live pipe I/O waits for the Tauri build.
//! Self-test helpers do not need a signed bridge binary.

use msd_bridge::{pipe_name, self_test_helpers, self_test_report};
use msd_mcp::pipe::{host_ready, HostState};

pub fn host_pipe_name(user_sid_sha256_prefix: &str) -> String {
    pipe_name(user_sid_sha256_prefix)
}

pub fn host_state(engine_running: bool) -> HostState {
    if engine_running {
        HostState::Listening
    } else {
        HostState::Idle
    }
}

pub fn helpers_pass() -> bool {
    let pipe_ok = host_pipe_name("abcdef1234567890").contains("mutescroll-desktop");
    let idle = !host_ready(host_state(false));
    self_test_helpers().passed_without_signed_binary() && pipe_ok && idle
}

pub fn live_self_test(engine_running: bool) -> bool {
    helpers_pass()
        && host_ready(host_state(engine_running))
        && self_test_report(engine_running).engine_running
}
