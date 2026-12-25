//! The core user path with the real engine: import transcripts, then an assistant connects over
//! the named pipe and searches, fetches and reads them with timestamps. Sharing is enforced.
#![cfg(all(windows, feature = "engine"))]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use msd_engine::{Engine, EngineOptions};
use msd_mcp::engine_backend::{EngineBackend, EngineHandle};
use msd_mcp::{pipe, DesktopServer, PipeHost, SharedPolicy};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const TALK: &str = "[00:05] Speaker 1: Welcome to the pricing review.\n\
[01:12] Speaker 1: The annual plan costs 1,000 euros for the whole team.\n\
[01:40] Speaker 2: We agreed to keep the monthly option as well.\n\
[02:30] Speaker 1: Next week we look at the onboarding emails.\n";

const GREEK: &str = "1\n00:00:03,000 --> 00:00:07,000\nΗ οικονομία της Ελλάδας μεγαλώνει φέτος.\n\n2\n00:00:08,000 --> 00:00:12,000\nΟ τουρισμός έφερε 30 εκατομμύρια επισκέπτες.\n";

fn scratch() -> PathBuf {
    let base = if PathBuf::from(r"D:\").exists() {
        PathBuf::from(r"D:\msd-tmp\mcp")
    } else {
        std::env::temp_dir().join("msd-tmp-mcp")
    };
    let dir = base.join(format!(
        "engine-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Session {
    write: tokio::io::WriteHalf<tokio::net::windows::named_pipe::NamedPipeClient>,
    lines: tokio::io::Lines<
        BufReader<tokio::io::ReadHalf<tokio::net::windows::named_pipe::NamedPipeClient>>,
    >,
    next: u64,
}

impl Session {
    async fn open(name: &str) -> Self {
        let client = pipe::connect_client(name, Duration::from_secs(5))
            .await
            .unwrap();
        let (read, write) = tokio::io::split(client);
        let mut session = Self {
            write,
            lines: BufReader::new(read).lines(),
            next: 1,
        };
        let init = session
            .request(
                "initialize",
                json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "engine-test", "version": "1"}}),
            )
            .await;
        assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
        session
            .notify(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        session
    }

    async fn notify(&mut self, message: Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.write.write_all(line.as_bytes()).await.unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.notify(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        loop {
            let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let value: Value = serde_json::from_str(&line).unwrap();
            if value["id"] == json!(id) {
                return value;
            }
        }
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let response = self
            .request("tools/call", json!({"name": tool, "arguments": arguments}))
            .await;
        response["result"].clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn import_then_an_assistant_searches_fetches_and_reads() {
    let root = scratch();
    let engine = Engine::open_with(
        &root,
        EngineOptions {
            embed_worker: false,
            ..EngineOptions::default()
        },
    )
    .unwrap();
    let talk = engine.import_file_bytes("pricing-review.txt", TALK.as_bytes(), None);
    assert_eq!(talk.verdict, "imported", "{talk:?}");
    let greek = engine.import_file_bytes("oikonomia.srt", GREEK.as_bytes(), None);
    assert_eq!(greek.verdict, "imported", "{greek:?}");
    engine.set_library_shared("lib_all", true).unwrap();
    let engine = Arc::new(Mutex::new(engine));

    let policy = SharedPolicy::default();
    policy.set_assistants_allowed(true);
    policy.preapprove(&["engine-test"]);
    let backend = EngineBackend::new(EngineHandle::Shared(engine.clone()));
    let server = DesktopServer::new(Arc::new(backend), Arc::new(policy), "0.1.0-engine");
    let name = format!(
        r"\\.\pipe\mutescroll-library-engine-test-{}",
        std::process::id()
    );
    let host = PipeHost::start(&name, server).unwrap();
    let mut session = Session::open(&name).await;

    let libraries = session.call("list_libraries", json!({})).await;
    assert_eq!(libraries["isError"], false, "{libraries}");
    let all = &libraries["structuredContent"]["libraries"][0];
    assert_eq!(all["id"], "lib_all");
    assert_eq!(all["transcripts"], 2);

    let search = session
        .call("search", json!({"query": "annual plan euros"}))
        .await;
    assert_eq!(search["isError"], false, "{search}");
    let hit = &search["structuredContent"]["results"][0];
    assert!(
        hit["text"].as_str().unwrap().contains("1,000 euros"),
        "{hit}"
    );
    assert_eq!(hit["timestamp"], "01:12");
    assert_eq!(hit["start"], 72.0);
    assert!(hit["url"]
        .as_str()
        .unwrap()
        .starts_with("mutescroll-desktop://open?transcript="));
    assert_eq!(search["structuredContent"]["search_mode"], "keyword_only");

    let id = hit["id"].as_str().unwrap().to_string();
    let transcript_id = hit["transcript_id"].as_str().unwrap().to_string();
    let fetch = session
        .call("fetch", json!({"id": id, "context_seconds": 30}))
        .await;
    assert_eq!(fetch["isError"], false, "{fetch}");
    let text = fetch["structuredContent"]["text"].as_str().unwrap();
    assert!(
        text.contains("[01:12] Speaker 1: The annual plan costs 1,000 euros"),
        "{text}"
    );
    assert!(text.contains("[01:40] Speaker 2:"), "{text}");

    let read = session
        .call(
            "read_transcript",
            json!({"transcript_id": transcript_id, "start": "1:30"}),
        )
        .await;
    assert_eq!(read["isError"], false, "{read}");
    // Reading from 1:30 starts with the line that is being spoken at 1:30.
    assert_eq!(
        read["structuredContent"]["segments"][0]["timestamp"],
        "01:12"
    );
    assert_eq!(
        read["structuredContent"]["segments"][1]["timestamp"],
        "01:40"
    );

    let greek_hit = session
        .call("search", json!({"query": "οικονομία Ελλάδας"}))
        .await;
    assert_eq!(
        greek_hit["structuredContent"]["results"][0]["timestamp"], "00:03",
        "{greek_hit}"
    );

    let list = session
        .call("list_transcripts", json!({"language": "el"}))
        .await;
    assert_eq!(
        list["structuredContent"]["transcripts"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "{list}"
    );

    // No answer model is loaded in this test process.
    let ask = session
        .call("ask", json!({"question": "How much is the annual plan?"}))
        .await;
    assert_eq!(ask["isError"], true);
    assert!(ask["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("not ready"));

    // The user turns sharing off: every tool refuses, nothing leaks.
    engine
        .lock()
        .unwrap()
        .set_library_shared("lib_all", false)
        .unwrap();
    let hidden = session
        .call("search", json!({"query": "annual plan"}))
        .await;
    assert_eq!(hidden["isError"], true);
    assert!(hidden["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("No library is shared"));
    let gone = session.call("fetch", json!({"id": hit["id"]})).await;
    assert_eq!(gone["isError"], true);

    host.stop();
    drop(engine);
    let _ = std::fs::remove_dir_all(root);
}
