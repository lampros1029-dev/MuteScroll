//! mutescroll-desktop-mcp bridge. Byte relay over the named pipe lands with the Tauri build.
//! stdout stays reserved for MCP bytes once the relay is live.

use msd_bridge::{parse_mode, self_test_report, standalone_error_json, version_line, BridgeMode};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_mode(&args) {
        BridgeMode::Version => {
            println!("{}", version_line());
        }
        BridgeMode::SelfTest => {
            let report = self_test_report(false);
            println!("{}", report.render());
            if !report.passed_without_signed_binary() {
                std::process::exit(1);
            }
            if !report.engine_running {
                std::process::exit(1);
            }
        }
        BridgeMode::Relay => {
            println!("{}", standalone_error_json());
            std::process::exit(1);
        }
        BridgeMode::Help => {
            eprintln!(
                "MuteScroll Desktop MCP bridge. Start the desktop app, then connect an assistant."
            );
        }
    }
}
