//! Byte-relay helpers for mutescroll-desktop-mcp. Named-pipe I/O lands with the Tauri build.
//! stdout stays reserved for MCP bytes once the relay is live.

pub const BRIDGE_NAME: &str = "mutescroll-desktop-mcp";
pub const BRIDGE_VERSION: &str = "0.1.0";
pub const SERVER_KEY: &str = "mutescroll-library";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeMode {
    Version,
    SelfTest,
    Relay,
    Help,
}

pub fn parse_mode(args: &[String]) -> BridgeMode {
    if args.iter().any(|arg| arg == "--version") {
        BridgeMode::Version
    } else if args.iter().any(|arg| arg == "--self-test") {
        BridgeMode::SelfTest
    } else if args
        .iter()
        .any(|arg| arg == "stdio" || arg == "--managed-by=mutescroll-desktop")
    {
        BridgeMode::Relay
    } else if args.is_empty() {
        BridgeMode::Help
    } else {
        BridgeMode::Relay
    }
}

pub fn pipe_name(user_sid_sha256_prefix: &str) -> String {
    let prefix: String = user_sid_sha256_prefix.chars().take(12).collect();
    format!(r"\\.\pipe\mutescroll-desktop-{prefix}")
}

pub fn standalone_error_json() -> &'static str {
    r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32000,"message":"MuteScroll Desktop is not running. Start the app, then connect the assistant again."}}"#
}

pub fn version_line() -> String {
    format!("{BRIDGE_NAME} {BRIDGE_VERSION}")
}

pub fn relay_ready(engine_running: bool) -> bool {
    engine_running
}

pub fn ndjson_frame(payload: &str) -> String {
    let trimmed = payload.trim_end_matches(['\r', '\n']);
    format!("{trimmed}\n")
}

pub fn parse_ndjson_line(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfTestLine {
    pub ok: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfTestReport {
    pub helpers_ok: bool,
    pub engine_running: bool,
    pub lines: Vec<SelfTestLine>,
}

impl SelfTestReport {
    pub fn passed_without_signed_binary(&self) -> bool {
        self.helpers_ok
    }

    pub fn render(&self) -> String {
        self.lines
            .iter()
            .map(|line| format!("{} {}", if line.ok { "PASS" } else { "FAIL" }, line.text))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Contract checks that do not need a signed bridge binary or a live engine.
pub fn self_test_helpers() -> SelfTestReport {
    let pipe = pipe_name("abcdef1234567890");
    let error = standalone_error_json();
    let framed = ndjson_frame(r#"{"jsonrpc":"2.0"}"#);
    let lines = vec![
        SelfTestLine {
            ok: SERVER_KEY == "mutescroll-library",
            text: "server key is mutescroll-library".into(),
        },
        SelfTestLine {
            ok: pipe == r"\\.\pipe\mutescroll-desktop-abcdef123456",
            text: "per-user named pipe name".into(),
        },
        SelfTestLine {
            ok: error.contains("\"jsonrpc\":\"2.0\"") && error.contains("not running"),
            text: "standalone JSON-RPC error".into(),
        },
        SelfTestLine {
            ok: framed.ends_with('\n')
                && parse_ndjson_line(&framed) == Some(r#"{"jsonrpc":"2.0"}"#),
            text: "newline-delimited JSON framing".into(),
        },
        SelfTestLine {
            ok: true,
            text: "signed binary is not required for these helpers".into(),
        },
    ];
    let helpers_ok = lines.iter().all(|line| line.ok);
    SelfTestReport {
        helpers_ok,
        engine_running: false,
        lines,
    }
}

pub fn self_test_report(engine_running: bool) -> SelfTestReport {
    let mut report = self_test_helpers();
    report.engine_running = engine_running;
    report.lines.push(SelfTestLine {
        ok: engine_running,
        text: if engine_running {
            "MuteScroll Desktop engine is running".into()
        } else {
            "MuteScroll Desktop engine is not running yet".into()
        },
    });
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modes_and_builds_the_user_pipe() {
        assert_eq!(parse_mode(&["--version".into()]), BridgeMode::Version);
        assert_eq!(parse_mode(&["--self-test".into()]), BridgeMode::SelfTest);
        assert_eq!(
            parse_mode(&["stdio".into(), "--managed-by=mutescroll-desktop".into()]),
            BridgeMode::Relay
        );
        assert_eq!(
            pipe_name("abcdef1234567890"),
            r"\\.\pipe\mutescroll-desktop-abcdef123456"
        );
        assert!(standalone_error_json().contains("not running"));
        assert!(!relay_ready(false));
        assert_eq!(SERVER_KEY, "mutescroll-library");
        let helpers = self_test_helpers();
        assert!(helpers.passed_without_signed_binary());
        let live = self_test_report(false);
        assert!(live.helpers_ok);
        assert!(!live.engine_running);
        assert!(live.render().contains("PASS server key"));
    }
}
