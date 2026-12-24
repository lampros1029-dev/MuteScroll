//! Test-only pipe server: `msd-test-pipe-server <pipe name>` serves the desktop MCP (msd-mcp's
//! `DesktopServer` over `FakeBackend::sample()`) on that named pipe until its stdin closes, then
//! stops the host and exits 0. Every client is allowed (the consent flow is tested in msd-mcp);
//! each call is logged to stderr with the query length only.
//! Prints `READY <pipe name>` on stdout once the pipe accepts connections.

use std::io::{BufRead, Write};
use std::sync::Arc;

use msd_mcp::testing::FakeBackend;
use msd_mcp::{AccessPolicy, ClientDecision, DesktopServer, LogEntry, PipeHost};

struct AllowEveryClient;

impl AccessPolicy for AllowEveryClient {
    fn assistants_allowed(&self) -> bool {
        true
    }
    fn client_decision(&self, _client_name: &str) -> ClientDecision {
        ClientDecision::Allow
    }
    fn record(&self, entry: LogEntry) {
        eprintln!(
            "pipe-server: {} {} results={} query_len={} decision={}",
            entry.client_name, entry.tool, entry.result_count, entry.query_len, entry.decision
        );
    }
}

fn main() {
    let Some(pipe) = std::env::args().nth(1) else {
        eprintln!("usage: msd-test-pipe-server <pipe name, for example \\\\.\\pipe\\mutescroll-library-ci-1>");
        std::process::exit(2);
    };
    if !pipe.starts_with(r"\\.\pipe\") {
        eprintln!("the pipe name must start with \\\\.\\pipe\\");
        std::process::exit(2);
    }
    let server = DesktopServer::new(
        Arc::new(FakeBackend::sample()),
        Arc::new(AllowEveryClient),
        concat!("0.0.0-conformance-", env!("CARGO_PKG_VERSION")),
    );
    let host = match PipeHost::start(pipe.clone(), server) {
        Ok(host) => host,
        Err(err) => {
            eprintln!("pipe-server: could not serve {pipe}: {err}");
            std::process::exit(1);
        }
    };
    println!("READY {}", host.name());
    let _ = std::io::stdout().flush();
    // Serve until the parent closes stdin (or goes away).
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        if line.is_err() {
            break;
        }
    }
    host.stop();
}
