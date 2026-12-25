//! `--self-test`: sends discover, initialize and tools/list through the pipe; prints PASS/FAIL.

use std::time::Duration;

use serde_json::{json, Value};

use crate::config::BridgeConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub ok: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    fn add(&mut self, ok: bool, text: impl Into<String>) {
        self.checks.push(Check {
            ok,
            text: text.into(),
        });
    }

    pub fn passed(&self) -> bool {
        !self.checks.is_empty() && self.checks.iter().all(|check| check.ok)
    }

    pub fn render(&self) -> String {
        self.checks
            .iter()
            .map(|check| format!("{} {}", if check.ok { "PASS" } else { "FAIL" }, check.text))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub const EXPECTED_TOOLS: usize = 6;

#[cfg(windows)]
pub async fn run(config: &BridgeConfig) -> Report {
    use crate::relay::{Line, LineSplitter};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut report = Report::default();
    let client = match crate::relay::connect(config, config.startup_wait, Duration::ZERO).await {
        Ok(client) => {
            report.add(true, "connected to MuteScroll Desktop");
            client
        }
        Err(reason) => {
            report.add(false, reason);
            return report;
        }
    };
    let (mut read, mut write) = tokio::io::split(client);
    let mut splitter = LineSplitter::default();
    let mut pending: Vec<Value> = Vec::new();
    let mut buffer = vec![0u8; 65_536];

    macro_rules! exchange {
        ($message:expr, $id:expr) => {{
            let mut line = $message.to_string();
            line.push('\n');
            let mut answer: Option<Value> = None;
            if write.write_all(line.as_bytes()).await.is_ok() && write.flush().await.is_ok() {
                let wait = tokio::time::timeout(Duration::from_secs(8), async {
                    loop {
                        if let Some(index) = pending.iter().position(|m| m["id"] == json!($id)) {
                            return Some(pending.remove(index));
                        }
                        match read.read(&mut buffer).await {
                            Ok(0) | Err(_) => return None,
                            Ok(n) => {
                                for line in splitter.push(&buffer[..n]) {
                                    if let Line::Text(bytes) = line {
                                        if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                                            pending.push(value);
                                        }
                                    }
                                }
                            }
                        }
                    }
                })
                .await;
                answer = wait.ok().flatten();
            }
            answer
        }};
    }

    let client_info =
        json!({"name": "mutescroll-desktop-self-test", "version": crate::BRIDGE_VERSION});
    let discover = json!({
        "jsonrpc": "2.0", "id": 1, "method": "server/discover",
        "params": {"_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": client_info
        }}
    });
    match exchange!(discover, 1) {
        Some(reply) => {
            let versions = reply["result"]["supportedVersions"].clone();
            let ok = versions
                .as_array()
                .map(|list| list.iter().any(|v| v == "2026-07-28"))
                .unwrap_or(false);
            report.add(ok, format!("server/discover lists {versions}"));
        }
        None => report.add(false, "server/discover did not answer"),
    }
    let initialize = json!({
        "jsonrpc": "2.0", "id": 2, "method": "initialize",
        "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": client_info}
    });
    match exchange!(initialize, 2) {
        Some(reply) => {
            let name = reply["result"]["serverInfo"]["name"].clone();
            let version = reply["result"]["protocolVersion"].clone();
            report.add(
                name == "mutescroll-library" && version == "2025-11-25",
                format!("initialize answered {version} from {name}"),
            );
        }
        None => report.add(false, "initialize did not answer"),
    }
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let mut line = initialized.to_string();
    line.push('\n');
    let _ = write.write_all(line.as_bytes()).await;
    let list = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}});
    match exchange!(list, 3) {
        Some(reply) => {
            let count = reply["result"]["tools"]
                .as_array()
                .map(Vec::len)
                .unwrap_or(0);
            report.add(
                count == EXPECTED_TOOLS,
                format!("tools/list returned {count} tools"),
            );
        }
        None => report.add(false, "tools/list did not answer"),
    }
    report
}

#[cfg(not(windows))]
pub async fn run(_config: &BridgeConfig) -> Report {
    let mut report = Report::default();
    report.add(false, "MuteScroll Desktop runs on Windows.");
    report
}
