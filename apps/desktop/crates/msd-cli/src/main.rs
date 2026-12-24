//! Developer CLI (not shipped). Works on the library in `MSD_DATA_ROOT` (or the default data
//! root), never on a real assistant config.
//!
//! - `msd-cli import <file>...`         import transcripts
//! - `msd-cli search <query>`           search with timestamps
//! - `msd-cli tools-hash`               sha256 of the desktop tools/list
//! - `msd-cli mcp-stdio --dev-allow`    serve the desktop MCP over stdio (for the MCP Inspector);
//!   every client is allowed, so this is for development only

use std::process;
use std::sync::{Arc, Mutex};

use msd_engine::{Engine, EngineOptions};
use msd_mcp::engine_backend::{EngineBackend, EngineHandle};
use msd_mcp::{serve_stream, DesktopServer};

fn usage() -> ! {
    eprintln!(
        "usage: msd-cli import <file>... | search <query> | tools-hash | mcp-stdio --dev-allow"
    );
    process::exit(2);
}

fn open_engine() -> Engine {
    let root = msd_types::paths::data_root();
    Engine::open_with(
        &root,
        EngineOptions {
            embed_worker: false,
            ..EngineOptions::default()
        },
    )
    .unwrap_or_else(|err| {
        eprintln!("could not open the library in {}: {err}", root.display());
        process::exit(1);
    })
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(command) = args.next() else { usage() };
    match command.as_str() {
        "import" => {
            let files: Vec<String> = args.collect();
            if files.is_empty() {
                usage();
            }
            let engine = open_engine();
            for file in files {
                let bytes = std::fs::read(&file).unwrap_or_else(|err| {
                    eprintln!("could not read {file}: {err}");
                    process::exit(1);
                });
                let item = engine.import_file_bytes(&file, &bytes, None);
                println!(
                    "{file}: {} {}",
                    item.verdict,
                    item.reason.unwrap_or_default()
                );
            }
        }
        "search" => {
            let query = args.collect::<Vec<_>>().join(" ");
            if query.trim().is_empty() {
                usage();
            }
            let response = open_engine().search(&query);
            println!(
                "confidence {} mode {}",
                response.confidence, response.search_mode
            );
            for hit in response.results {
                println!("{}  {}  {}", hit.timestamp, hit.title, hit.text);
            }
        }
        "tools-hash" => println!("{}", msd_mcp::tools_hash()),
        "mcp-stdio" => {
            if !args.any(|a| a == "--dev-allow") {
                eprintln!("mcp-stdio allows every client; pass --dev-allow to confirm (development only).");
                process::exit(2);
            }
            eprintln!("msd-cli: serving the desktop MCP over stdio; every client is allowed.");
            let engine = Arc::new(Mutex::new(open_engine()));
            let policy = Arc::new(DevPolicy);
            let backend = EngineBackend::new(EngineHandle::Shared(engine));
            let server = DesktopServer::new(Arc::new(backend), policy, env!("CARGO_PKG_VERSION"));
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            runtime.block_on(serve_stream(
                server,
                tokio::io::stdin(),
                tokio::io::stdout(),
            ));
        }
        other => {
            eprintln!("unknown command {other}");
            usage();
        }
    }
}

/// Development policy: everything allowed, rows printed to stderr (query length only).
struct DevPolicy;

impl msd_mcp::AccessPolicy for DevPolicy {
    fn assistants_allowed(&self) -> bool {
        true
    }
    fn client_decision(&self, _client_name: &str) -> msd_mcp::ClientDecision {
        msd_mcp::ClientDecision::Allow
    }
    fn record(&self, entry: msd_mcp::LogEntry) {
        eprintln!(
            "msd-cli: {} {} results={} query_len={}",
            entry.client_name, entry.tool, entry.result_count, entry.query_len
        );
    }
}
