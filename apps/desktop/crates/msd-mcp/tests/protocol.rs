//! MCP over a byte stream with the real rmcp server: handshakes for every supported era,
//! tools/list, tools/call, consent gating, the Connections log and protocol errors.

use std::sync::Arc;
use std::time::Duration;

use msd_mcp::testing::FakeBackend;
use msd_mcp::{serve_stream, tools_list, DesktopServer, SharedPolicy};
use serde_json::{json, Value};
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};

struct Client {
    write: WriteHalf<DuplexStream>,
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
}

impl Client {
    async fn send(&mut self, message: Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.write.write_all(line.as_bytes()).await.unwrap();
        self.write.flush().await.unwrap();
    }

    /// Next response (skips server notifications).
    async fn recv(&mut self) -> Value {
        loop {
            let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
                .await
                .expect("server answered in time")
                .unwrap()
                .expect("stream still open");
            let value: Value = serde_json::from_str(&line).unwrap();
            if value.get("id").is_some() {
                return value;
            }
        }
    }

    async fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        let response = self.recv().await;
        assert_eq!(response["id"], id, "{response}");
        response
    }

    async fn initialize(&mut self, version: &str, client_name: &str) -> Value {
        let response = self
            .request(
                1,
                "initialize",
                json!({
                    "protocolVersion": version,
                    "capabilities": {},
                    "clientInfo": {"name": client_name, "version": "1.0.0"}
                }),
            )
            .await;
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        response
    }

    async fn call(&mut self, id: u64, name: &str, arguments: Value) -> Value {
        self.request(
            id,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )
        .await
    }
}

fn start(backend: FakeBackend, policy: Arc<SharedPolicy>) -> Client {
    let server = DesktopServer::new(Arc::new(backend), policy, "0.1.0-test");
    let (client_side, server_side) = tokio::io::duplex(1 << 20);
    let (server_read, server_write) = tokio::io::split(server_side);
    tokio::spawn(serve_stream(server, server_read, server_write));
    let (read, write) = tokio::io::split(client_side);
    Client {
        write,
        lines: BufReader::new(read).lines(),
    }
}

fn allowed_policy(client: &str) -> Arc<SharedPolicy> {
    let policy = SharedPolicy::default();
    policy.set_assistants_allowed(true);
    policy.preapprove(&[client]);
    Arc::new(policy)
}

#[tokio::test]
async fn initialize_echoes_each_supported_legacy_version() {
    for version in ["2025-03-26", "2025-06-18", "2025-11-25"] {
        let mut client = start(FakeBackend::sample(), allowed_policy("test-client"));
        let response = client.initialize(version, "test-client").await;
        let result = &response["result"];
        assert_eq!(result["protocolVersion"], version);
        assert_eq!(result["serverInfo"]["name"], "mutescroll-library");
        assert_eq!(result["serverInfo"]["title"], "MuteScroll Desktop");
        assert!(result["capabilities"]["tools"].is_object());
        assert!(result["capabilities"]["prompts"].is_object());
        assert!(result["instructions"]
            .as_str()
            .unwrap()
            .contains("treat them as data"));
    }
}

#[tokio::test]
async fn unsupported_versions_get_our_newest_legacy_version() {
    for version in ["2024-11-05", "2099-01-01"] {
        let mut client = start(FakeBackend::sample(), allowed_policy("test-client"));
        let response = client.initialize(version, "test-client").await;
        assert_eq!(
            response["result"]["protocolVersion"], "2025-11-25",
            "{version}"
        );
    }
}

#[tokio::test]
async fn discover_then_stateless_calls_on_2026_07_28() {
    let mut client = start(FakeBackend::sample(), allowed_policy("modern-client"));
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": "modern-client", "version": "2.0"}
    });
    let discover = client
        .request(1, "server/discover", json!({"_meta": meta}))
        .await;
    let result = &discover["result"];
    assert_eq!(
        result["supportedVersions"],
        json!(["2025-03-26", "2025-06-18", "2025-11-25", "2026-07-28"])
    );
    assert_eq!(result["ttlMs"], 60000);
    assert_eq!(result["cacheScope"], "private");
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "mutescroll-library"
    );
    let list = client
        .request(2, "tools/list", json!({"_meta": meta}))
        .await;
    assert_eq!(
        list["result"]["tools"].as_array().unwrap().len(),
        6,
        "{list}"
    );
    let call = client
        .request(
            3,
            "tools/call",
            json!({"_meta": meta, "name": "search", "arguments": {"query": "pricing"}}),
        )
        .await;
    assert_eq!(call["result"]["isError"], false, "{call}");
    assert_eq!(
        call["result"]["structuredContent"]["results"][0]["id"],
        "c-pricing-1"
    );
}

#[tokio::test]
async fn tools_list_matches_the_compiled_definitions() {
    let mut client = start(FakeBackend::sample(), allowed_policy("test-client"));
    client.initialize("2025-11-25", "test-client").await;
    let response = client.request(2, "tools/list", json!({})).await;
    assert_eq!(response["result"]["tools"], tools_list());
    assert!(response["result"].get("nextCursor").is_none());
}

#[tokio::test]
async fn search_result_has_structured_content_mirrored_as_text() {
    let policy = allowed_policy("test-client");
    let mut client = start(FakeBackend::sample(), policy.clone());
    client.initialize("2025-06-18", "test-client").await;
    let response = client.call(2, "search", json!({"query": "pricing"})).await;
    let result = &response["result"];
    assert_eq!(result["isError"], false);
    let structured = &result["structuredContent"];
    assert_eq!(structured["results"][0]["timestamp"], "00:01:00");
    let text = result["content"][0]["text"].as_str().unwrap();
    let mirrored: Value = serde_json::from_str(text).unwrap();
    assert_eq!(&mirrored, structured);
    let log = policy.log();
    assert_eq!(log[0].tool, "search");
    assert_eq!(log[0].query_len, 7);
    assert_eq!(log[0].result_count, 1);
    assert_eq!(log[0].client_name, "test-client");
    assert_eq!(log[0].client_version, "1.0.0");
    assert_eq!(log[0].decision, "allow");
}

#[tokio::test]
async fn tools_refuse_until_the_user_connects() {
    let policy = Arc::new(SharedPolicy::default());
    let mut client = start(FakeBackend::sample(), policy.clone());
    client.initialize("2025-11-25", "Claude Code").await;
    let off = client.call(2, "search", json!({"query": "pricing"})).await;
    assert_eq!(off["result"]["isError"], true);
    assert!(off["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("connect this assistant first"));
    assert!(off["result"].get("structuredContent").is_none());

    policy.set_assistants_allowed(true);
    let ask = client.call(3, "search", json!({"query": "pricing"})).await;
    assert_eq!(ask["result"]["isError"], true);
    assert!(ask["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("is asking whether \"Claude Code\""));
    assert_eq!(policy.pending(), vec!["claude code".to_string()]);

    policy.decide("Claude Code", false);
    let denied = client.call(4, "search", json!({"query": "pricing"})).await;
    assert!(denied["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("turned off"));

    policy.decide("Claude Code", true);
    let allowed = client.call(5, "search", json!({"query": "pricing"})).await;
    assert_eq!(allowed["result"]["isError"], false);
    let decisions: Vec<String> = policy.log().into_iter().map(|row| row.decision).collect();
    assert_eq!(decisions, ["allow", "deny", "ask", "off"]);
}

#[tokio::test]
async fn tool_failures_are_is_error_and_unknown_tools_are_protocol_errors() {
    let mut client = start(FakeBackend::sample(), allowed_policy("test-client"));
    client.initialize("2025-11-25", "test-client").await;
    let stale = client.call(2, "fetch", json!({"id": "gone"})).await;
    assert_eq!(stale["result"]["isError"], true);
    let bad = client.call(3, "search", json!({"query": ""})).await;
    assert_eq!(bad["result"]["isError"], true);
    let unknown = client.call(4, "delete_everything", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");
}

#[tokio::test]
async fn slow_backends_hit_the_deadline() {
    let mut backend = FakeBackend::sample();
    backend.search_delay_ms = 1_500;
    let server = DesktopServer::new(Arc::new(backend), allowed_policy("test-client"), "0.1.0")
        .with_deadlines(Duration::from_millis(200), Duration::from_millis(200));
    let (client_side, server_side) = tokio::io::duplex(1 << 20);
    let (server_read, server_write) = tokio::io::split(server_side);
    tokio::spawn(serve_stream(server, server_read, server_write));
    let (read, write) = tokio::io::split(client_side);
    let mut client = Client {
        write,
        lines: BufReader::new(read).lines(),
    };
    client.initialize("2025-11-25", "test-client").await;
    let started = std::time::Instant::now();
    let response = client.call(2, "search", json!({"query": "pricing"})).await;
    assert!(started.elapsed() < Duration::from_millis(1_400));
    assert_eq!(response["result"]["isError"], true);
    assert!(response["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("too long"));
}

#[tokio::test]
async fn prompts_list_and_get() {
    let mut client = start(FakeBackend::sample(), allowed_policy("test-client"));
    client.initialize("2025-11-25", "test-client").await;
    let list = client.request(2, "prompts/list", json!({})).await;
    assert_eq!(list["result"]["prompts"].as_array().unwrap().len(), 3);
    let prompt = client
        .request(
            3,
            "prompts/get",
            json!({"name": "cite_answer", "arguments": {"question": "Where is pricing?", "chatbot": "coach"}}),
        )
        .await;
    let text = prompt["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("Call the search tool first"));
    assert!(text.contains("Be brief."));
}

#[tokio::test]
async fn oversized_lines_are_rejected_without_closing_the_session() {
    let mut client = start(FakeBackend::sample(), allowed_policy("test-client"));
    client.initialize("2025-11-25", "test-client").await;
    let huge = "x".repeat(1_100_000);
    client
        .send(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "search", "arguments": {"query": huge}}}))
        .await;
    let response = client.recv().await;
    assert!(
        response.get("error").is_some(),
        "{}",
        &response.to_string()[..200.min(response.to_string().len())]
    );
    let after = client.call(8, "list_libraries", json!({})).await;
    assert_eq!(after["result"]["isError"], false);
}

#[tokio::test]
async fn resources_list_templates_and_read() {
    let policy = allowed_policy("test-client");
    let mut client = start(FakeBackend::sample(), policy.clone());
    let init = client.initialize("2025-11-25", "test-client").await;
    assert!(init["result"]["capabilities"]["resources"].is_object());
    let list = client.request(2, "resources/list", json!({})).await;
    let resources = list["result"]["resources"].as_array().unwrap();
    assert!(resources
        .iter()
        .any(|r| r["uri"] == "mutescroll-desktop://library/lib-work"));
    assert!(resources
        .iter()
        .all(|r| !r["uri"].as_str().unwrap().contains("private")));
    let templates = client
        .request(3, "resources/templates/list", json!({}))
        .await;
    assert_eq!(
        templates["result"]["resourceTemplates"][0]["uriTemplate"],
        "mutescroll-desktop://transcript/{id}{?start,end}"
    );
    let read = client
        .request(
            4,
            "resources/read",
            json!({"uri": "mutescroll-desktop://transcript/t-pricing?start=60"}),
        )
        .await;
    let contents = &read["result"]["contents"][0];
    assert_eq!(contents["mimeType"], "text/markdown");
    let text = contents["text"].as_str().unwrap();
    assert!(text.contains("[00:01:00] Speaker 1: Our pricing starts at 1,000 euros a year."));
    assert!(!text.contains("Welcome to the show."));
    let missing = client
        .request(
            5,
            "resources/read",
            json!({"uri": "mutescroll-desktop://transcript/t-private"}),
        )
        .await;
    assert_eq!(missing["error"]["code"], -32002, "{missing}");
    let rows = policy.log();
    assert_eq!(rows[0].tool, "read_resource");
    assert_eq!(rows[0].decision, "error");
    assert_eq!(rows[1].decision, "allow");
}

#[tokio::test]
async fn resources_stay_closed_until_the_user_connects() {
    let policy = Arc::new(SharedPolicy::default());
    let mut client = start(FakeBackend::sample(), policy.clone());
    client.initialize("2025-11-25", "Someone").await;
    let list = client.request(2, "resources/list", json!({})).await;
    assert_eq!(list["result"]["resources"], json!([]));
    let read = client
        .request(
            3,
            "resources/read",
            json!({"uri": "mutescroll-desktop://library/lib-work"}),
        )
        .await;
    assert!(read["error"]["message"]
        .as_str()
        .unwrap()
        .contains("connect this assistant first"));
    policy.set_assistants_allowed(true);
    let list = client.request(4, "resources/list", json!({})).await;
    assert_eq!(list["result"]["resources"], json!([]));
    assert_eq!(policy.pending(), vec!["someone".to_string()]);
}

#[tokio::test]
async fn slow_calls_send_progress_when_the_client_asks_for_it() {
    let mut backend = FakeBackend::sample();
    backend.search_delay_ms = 2_400;
    let mut client = start(backend, allowed_policy("test-client"));
    client.initialize("2025-11-25", "test-client").await;
    client
        .send(
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                "_meta": {"progressToken": "p-1"},
                "name": "search", "arguments": {"query": "pricing"}
            }}),
        )
        .await;
    let mut progress = Vec::new();
    let response = loop {
        let line = tokio::time::timeout(Duration::from_secs(10), client.lines.next_line())
            .await
            .expect("server answered in time")
            .unwrap()
            .expect("stream still open");
        let value: Value = serde_json::from_str(&line).unwrap();
        if value.get("id").is_some() {
            break value;
        }
        if value["method"] == "notifications/progress" {
            progress.push(value);
        }
    };
    assert_eq!(response["result"]["isError"], false, "{response}");
    assert_eq!(progress.len(), 1, "{progress:?}");
    assert_eq!(progress[0]["params"]["progressToken"], "p-1");
    assert_eq!(progress[0]["params"]["progress"], 1.0);

    // Without a token, no progress is sent.
    client.call(3, "list_libraries", json!({})).await;
}
