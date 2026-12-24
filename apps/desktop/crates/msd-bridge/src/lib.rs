//! `mutescroll-desktop-mcp.exe`: relays an assistant's stdio to the MuteScroll Desktop pipe.
//!
//! Usage (ULTRAPLAN §5.2):
//! - `mutescroll-desktop-mcp.exe stdio [--managed-by=mutescroll-desktop]` (what assistants run)
//! - `--self-test` (discover, initialize and tools/list through the pipe; PASS/FAIL)
//! - `--version`
//! - `--unregister-assistants` (the uninstaller removes only our assistant entries)

pub mod config;
pub mod handover;
pub mod launch;
pub mod relay;
pub mod selftest;
#[cfg(windows)]
pub mod win;

pub const BRIDGE_NAME: &str = "mutescroll-desktop-mcp";
pub const BRIDGE_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SERVER_KEY: &str = "mutescroll-library";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeMode {
    Version,
    SelfTest,
    Relay,
    Unregister,
    Help,
}

pub fn parse_mode(args: &[String]) -> BridgeMode {
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        BridgeMode::Version
    } else if args.iter().any(|arg| arg == "--self-test") {
        BridgeMode::SelfTest
    } else if args.iter().any(|arg| arg == "--unregister-assistants") {
        BridgeMode::Unregister
    } else if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        BridgeMode::Help
    } else {
        // `stdio`, `--managed-by=…`, or no arguments at all: assistants expect the relay.
        BridgeMode::Relay
    }
}

pub fn version_line() -> String {
    format!("{BRIDGE_NAME} {BRIDGE_VERSION}")
}

pub fn help_text() -> &'static str {
    "MuteScroll Desktop MCP bridge.\n\
     Usage: mutescroll-desktop-mcp.exe stdio [--managed-by=mutescroll-desktop]\n\
            mutescroll-desktop-mcp.exe --self-test | --version | --unregister-assistants"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modes() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_mode(&args(&["--version"])), BridgeMode::Version);
        assert_eq!(parse_mode(&args(&["--self-test"])), BridgeMode::SelfTest);
        assert_eq!(
            parse_mode(&args(&["--unregister-assistants"])),
            BridgeMode::Unregister
        );
        assert_eq!(
            parse_mode(&args(&["stdio", "--managed-by=mutescroll-desktop"])),
            BridgeMode::Relay
        );
        assert_eq!(parse_mode(&args(&[])), BridgeMode::Relay);
        assert_eq!(parse_mode(&args(&["--help"])), BridgeMode::Help);
        assert!(version_line().starts_with("mutescroll-desktop-mcp 0."));
        assert_eq!(SERVER_KEY, "mutescroll-library");
    }
}
