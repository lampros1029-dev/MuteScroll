//! End to end: the MCP host runs in this test process on a test pipe name, the real
//! `mutescroll-desktop-mcp.exe` is spawned as a child, and the test speaks MCP JSON-RPC over the
//! bridge's stdio (initialize, tools/list, tools/call search), then checks reconnect after a
//! host restart, the standalone error mode and `--self-test`.
#![cfg(windows)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use msd_mcp::testing::FakeBackend;
use msd_mcp::{tools_list, DesktopServer, PipeHost, SharedPolicy};
use serde_json::{json, Value};

const BRIDGE: &str = env!("CARGO_BIN_EXE_mutescroll-desktop-mcp");

fn unique_pipe(tag: &str) -> String {
    format!(
        r"\\.\pipe\mutescroll-library-test-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

fn host(pipe: &str) -> PipeHost {
    let policy = SharedPolicy::default();
    policy.set_assistants_allowed(true);
    policy.preapprove(&["e2e-client"]);
    let server = DesktopServer::new(
        Arc::new(FakeBackend::sample()),
        Arc::new(policy),
        "0.1.0-e2e",
    );
    PipeHost::start(pipe, server).expect("pipe host starts")
}

struct Bridge {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Bridge {
    fn spawn(pipe: &str, trusted_server: bool, reconnect_ms: u64) -> Self {
        let mut command = Command::new(BRIDGE);
        command
            .args(["stdio", "--managed-by=mutescroll-desktop"])
            .env("MSD_PIPE_NAME", pipe)
            .env("MSD_BRIDGE_NO_LAUNCH", "1")
            .env("MSD_BRIDGE_STARTUP_MS", "3000")
            .env("MSD_BRIDGE_RECONNECT_MS", reconnect_ms.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if trusted_server {
            // The pipe server is this test process.
            command.env("MSD_APP_EXE", std::env::current_exe().unwrap());
        } else {
            command.env("MSD_APP_EXE", r"C:\definitely\not\MuteScrollDesktop.exe");
        }
        let mut child = command.spawn().expect("bridge starts");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
        }
    }

    fn send(&mut self, message: Value) {
        writeln!(self.stdin, "{message}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn recv(&self) -> Value {
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(15))
            .expect("bridge answered in time");
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("stdout carries only JSON: {line}"))
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let message = self.recv();
            if message.get("id") == Some(&json!(id)) {
                return message;
            }
        }
    }

    fn initialize(&mut self) -> Value {
        let response = self.request(
            1,
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "e2e-client", "version": "1"}}),
        );
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        response
    }

    fn close(mut self) -> std::process::ExitStatus {
        drop(self.stdin);
        for _ in 0..100 {
            if let Ok(Some(status)) = self.child.try_wait() {
                return status;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        panic!("bridge did not exit after stdin closed");
    }
}

#[test]
fn initialize_list_and_search_through_the_bridge() {
    let pipe = unique_pipe("main");
    let host = host(&pipe);
    let mut bridge = Bridge::spawn(&pipe, true, 5_000);
    let init = bridge.initialize();
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "mutescroll-library");
    assert_eq!(init["result"]["serverInfo"]["title"], "MuteScroll Desktop");

    let list = bridge.request(2, "tools/list", json!({}));
    assert_eq!(list["result"]["tools"], tools_list());

    let search = bridge.request(
        3,
        "tools/call",
        json!({"name": "search", "arguments": {"query": "pricing"}}),
    );
    let result = &search["result"];
    assert_eq!(result["isError"], false, "{search}");
    let first = &result["structuredContent"]["results"][0];
    assert_eq!(first["id"], "c-pricing-1");
    assert_eq!(first["timestamp"], "00:01:00");
    assert_eq!(
        first["url"],
        "mutescroll-desktop://open?transcript=t-pricing&t=60"
    );
    assert!(result["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("c-pricing-1"));

    assert!(bridge.close().success());
    host.stop();
}

#[test]
fn the_bridge_reconnects_and_replays_initialize_after_a_restart() {
    let pipe = unique_pipe("restart");
    let first = host(&pipe);
    let mut bridge = Bridge::spawn(&pipe, true, 10_000);
    bridge.initialize();
    assert_eq!(
        bridge.request(2, "tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .len(),
        6
    );

    // The app restarts (for example after an update).
    first.stop();
    std::thread::sleep(Duration::from_millis(300));
    let second = host(&pipe);

    // The open session keeps working without a new initialize from the assistant.
    let search = bridge.request(
        3,
        "tools/call",
        json!({"name": "list_libraries", "arguments": {}}),
    );
    assert_eq!(search["result"]["isError"], false, "{search}");
    assert_eq!(
        search["result"]["structuredContent"]["libraries"][0]["name"],
        "Work"
    );
    assert!(bridge.close().success());
    second.stop();
}

#[test]
fn requests_in_flight_get_a_restart_error() {
    let pipe = unique_pipe("inflight");
    let host = host(&pipe);
    let mut bridge = Bridge::spawn(&pipe, true, 300);
    bridge.initialize();
    host.stop();
    // Sent while the pipe is gone and does not come back: the request gets an error.
    let reply = bridge.request(9, "tools/list", json!({}));
    let message = reply["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("not running") || message.contains("restarted"),
        "{reply}"
    );
    assert!(bridge.close().success());
}

#[test]
fn without_the_app_every_request_gets_the_reason() {
    let pipe = unique_pipe("absent");
    let mut bridge = Bridge::spawn(&pipe, true, 300);
    let reply = bridge.request(
        1,
        "initialize",
        json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "e2e-client", "version": "1"}}),
    );
    assert_eq!(reply["error"]["code"], -32000);
    assert!(reply["error"]["message"]
        .as_str()
        .unwrap()
        .contains("MuteScroll Desktop is not running"));
    let again = bridge.request(2, "tools/list", json!({}));
    assert_eq!(again["error"]["code"], -32000);
    assert!(bridge.close().success());
}

#[test]
fn a_pipe_server_that_is_not_the_app_is_refused() {
    let pipe = unique_pipe("squat");
    let host = host(&pipe);
    let mut bridge = Bridge::spawn(&pipe, false, 300);
    let reply = bridge.request(
        1,
        "initialize",
        json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "e2e-client", "version": "1"}}),
    );
    if cfg!(feature = "dev-unsigned") {
        assert!(reply.get("result").is_some());
    } else {
        assert!(reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Another program is answering"));
    }
    assert!(bridge.close().success());
    host.stop();
}

#[test]
fn self_test_passes_against_a_running_host() {
    let pipe = unique_pipe("selftest");
    let host = host(&pipe);
    let output = Command::new(BRIDGE)
        .arg("--self-test")
        .env("MSD_PIPE_NAME", &pipe)
        .env("MSD_BRIDGE_NO_LAUNCH", "1")
        .env("MSD_APP_EXE", std::env::current_exe().unwrap())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("PASS server/discover lists"), "{text}");
    assert!(
        text.contains("PASS initialize answered \"2025-11-25\""),
        "{text}"
    );
    assert!(text.contains("PASS tools/list returned 6 tools"), "{text}");
    host.stop();

    let failed = Command::new(BRIDGE)
        .arg("--self-test")
        .env("MSD_PIPE_NAME", &pipe)
        .env("MSD_BRIDGE_NO_LAUNCH", "1")
        .env("MSD_BRIDGE_STARTUP_MS", "200")
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stdout).starts_with("FAIL "));
}

#[test]
fn version_prints_and_exits() {
    let output = Command::new(BRIDGE).arg("--version").output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("mutescroll-desktop-mcp {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn the_bridge_and_the_host_agree_on_the_pipe_name() {
    std::env::remove_var("MSD_PIPE_NAME");
    let host_name = msd_mcp::default_pipe_name().unwrap();
    let sid = msd_bridge::win::current_user_sid().unwrap();
    assert_eq!(host_name, msd_bridge::config::pipe_name_for_sid(&sid));
    assert!(host_name.starts_with(r"\\.\pipe\mutescroll-library-S-1-"));
}

/// The bridge is a GUI-subsystem exe, so Windows never opens a console window when an
/// assistant starts it (ULTRAPLAN §5.2). Reads the PE optional header of the built file.
#[test]
fn the_bridge_is_built_for_the_gui_subsystem() {
    let bytes = std::fs::read(BRIDGE).unwrap();
    let pe = u32::from_le_bytes(bytes[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&bytes[pe..pe + 4], b"PE\0\0");
    // COFF header is 20 bytes; the optional header's Subsystem field is at offset 68.
    let optional = pe + 4 + 20;
    let magic = u16::from_le_bytes(bytes[optional..optional + 2].try_into().unwrap());
    assert_eq!(magic, 0x20b, "PE32+");
    let subsystem = u16::from_le_bytes(bytes[optional + 68..optional + 70].try_into().unwrap());
    assert_eq!(subsystem, 2, "IMAGE_SUBSYSTEM_WINDOWS_GUI");
}

/// `--unregister-assistants` (what the uninstaller runs) removes only our entries, inside a fake
/// profile: the child gets a cleared environment that points every user folder at the scratch
/// folder, so no real assistant config is reachable.
#[test]
fn unregister_assistants_removes_only_our_entries() {
    use msd_clientcfg::{apply_merge, ApplyOptions, ClientId, UserDirs};

    fn not_running() -> bool {
        false
    }
    let root = msd_clientcfg::testutil::scratch("bridge-unregister");
    let dirs = UserDirs::under(&root);
    let data = root.join("data");
    let codex = dirs.home.join(".codex").join("config.toml");
    std::fs::create_dir_all(codex.parent().unwrap()).unwrap();
    let codex_before = "# mine\n[mcp_servers.other]\ncommand = \"other.exe\"\n";
    std::fs::write(&codex, codex_before).unwrap();
    let cursor = dirs.home.join(".cursor").join("mcp.json");
    std::fs::create_dir_all(cursor.parent().unwrap()).unwrap();
    std::fs::write(
        &cursor,
        "{\n  \"mcpServers\": {\n    \"other\": {\"command\": \"x\"}\n  }\n}\n",
    )
    .unwrap();
    let options = ApplyOptions {
        claude_running: not_running,
        ..ApplyOptions::default()
    };
    let bridge_path = r"C:\fake\mutescroll-desktop-mcp.exe";
    apply_merge(ClientId::Codex, bridge_path, &dirs, &data, &options).unwrap();
    apply_merge(ClientId::Cursor, bridge_path, &dirs, &data, &options).unwrap();
    // Someone edits the Cursor file after we connected: undo must keep their change.
    let edited = std::fs::read_to_string(&cursor)
        .unwrap()
        .replace("\"other\"", "\"other2\"");
    std::fs::write(&cursor, &edited).unwrap();

    let output = Command::new(BRIDGE)
        .arg("--unregister-assistants")
        .env_clear()
        .env(
            "SystemRoot",
            std::env::var_os("SystemRoot").unwrap_or_default(),
        )
        .env("USERPROFILE", &dirs.home)
        .env("APPDATA", &dirs.appdata)
        .env("LOCALAPPDATA", &dirs.localappdata)
        .env("PATH", root.join("no-cli"))
        .env("MSD_DATA_ROOT", &data)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("removed codex"), "{stdout}");
    assert!(stdout.contains("removed cursor"), "{stdout}");
    // Codex was untouched since our write: the original bytes come back.
    assert_eq!(std::fs::read_to_string(&codex).unwrap(), codex_before);
    // Cursor changed since: only our key is removed.
    let cursor_after = std::fs::read_to_string(&cursor).unwrap();
    assert!(cursor_after.contains("\"other2\""), "{cursor_after}");
    assert!(
        !cursor_after.contains("mutescroll-library"),
        "{cursor_after}"
    );
    assert!(msd_clientcfg::Journal::load(&data).entries.is_empty());
    // A second run finds nothing to do.
    let again = Command::new(BRIDGE)
        .arg("--unregister-assistants")
        .env_clear()
        .env(
            "SystemRoot",
            std::env::var_os("SystemRoot").unwrap_or_default(),
        )
        .env("USERPROFILE", &dirs.home)
        .env("APPDATA", &dirs.appdata)
        .env("LOCALAPPDATA", &dirs.localappdata)
        .env("PATH", root.join("no-cli"))
        .env("MSD_DATA_ROOT", &data)
        .output()
        .unwrap();
    assert!(again.status.success());
    assert!(String::from_utf8_lossy(&again.stdout).contains("no MuteScroll Desktop entries found"));
    let _ = std::fs::remove_dir_all(root);
}
