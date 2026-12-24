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
    host_with_policy(pipe).0
}

fn host_with_policy(pipe: &str) -> (PipeHost, Arc<SharedPolicy>) {
    let policy = Arc::new(SharedPolicy::default());
    policy.set_assistants_allowed(true);
    policy.preapprove(&["e2e-client"]);
    let server = DesktopServer::new(Arc::new(FakeBackend::sample()), policy.clone(), "0.1.0-e2e");
    (
        PipeHost::start(pipe, server).expect("pipe host starts"),
        policy,
    )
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
        self.initialize_as("2025-06-18")
    }

    fn initialize_as(&mut self, version: &str) -> Value {
        let response = self.request(
            1,
            "initialize",
            json!({"protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "e2e-client", "version": "1"}}),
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

fn tool_names(tools: &Value) -> Vec<String> {
    tools
        .as_array()
        .expect("a tools array")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Ten assistants at once (plan 5.2 and the desktop-mcp gate): ten bridge processes connect to
/// one app, half on 2025-06-18 and half on 2025-11-25, then all list and search at the same time.
#[test]
fn ten_assistants_at_once_through_the_bridge() {
    let pipe = unique_pipe("ten");
    let (host, policy) = host_with_policy(&pipe);
    let barrier = Arc::new(std::sync::Barrier::new(10));
    let workers: Vec<_> = (0..10)
        .map(|i| {
            let pipe = pipe.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let version = if i % 2 == 0 {
                    "2025-06-18"
                } else {
                    "2025-11-25"
                };
                let mut bridge = Bridge::spawn(&pipe, true, 5_000);
                // Every thread reaches the barrier, even when its handshake failed.
                let init = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    bridge.initialize_as(version)
                }));
                barrier.wait();
                let init = init.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                assert_eq!(init["result"]["protocolVersion"], version, "{init}");
                let list = bridge.request(2, "tools/list", json!({}));
                assert_eq!(list["result"]["tools"], tools_list(), "client {i}");
                let search = bridge.request(
                    3,
                    "tools/call",
                    json!({"name": "search", "arguments": {"query": "pricing"}}),
                );
                assert_eq!(search["result"]["isError"], false, "client {i}: {search}");
                assert_eq!(
                    search["result"]["structuredContent"]["results"][0]["id"],
                    "c-pricing-1"
                );
                assert!(bridge.close().success(), "client {i} exits cleanly");
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("client thread");
    }
    let searches: Vec<_> = policy
        .log()
        .into_iter()
        .filter(|row| row.tool == "search")
        .collect();
    assert_eq!(searches.len(), 10, "{searches:?}");
    assert!(searches.iter().all(|row| row.decision == "allow"));
    host.stop();
}

/// Both protocol eras rmcp 3.16 speaks, through the bridge: `initialize` on 2025-11-25 (the
/// newest version with a handshake) and `server/discover` plus stateless requests on 2026-07-28.
#[test]
fn both_protocol_eras_work_through_the_bridge() {
    let pipe = unique_pipe("eras");
    let host = host(&pipe);
    let search = json!({"name": "search", "arguments": {"query": "pricing"}});

    let mut legacy = Bridge::spawn(&pipe, true, 5_000);
    let init = legacy.initialize_as("2025-11-25");
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25", "{init}");
    assert_eq!(init["result"]["serverInfo"]["name"], "mutescroll-library");
    let call = legacy.request(2, "tools/call", search.clone());
    assert_eq!(call["result"]["isError"], false, "{call}");

    let mut modern = Bridge::spawn(&pipe, true, 5_000);
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": "e2e-client", "version": "2"}
    });
    let discover = modern.request(1, "server/discover", json!({"_meta": meta}));
    let versions = discover["result"]["supportedVersions"]
        .as_array()
        .unwrap_or_else(|| panic!("{discover}"));
    assert!(versions.contains(&json!("2025-11-25")), "{discover}");
    assert!(versions.contains(&json!("2026-07-28")), "{discover}");
    assert_eq!(
        discover["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "mutescroll-library"
    );
    let list = modern.request(2, "tools/list", json!({"_meta": meta}));
    assert_eq!(
        tool_names(&list["result"]["tools"]),
        tool_names(&tools_list()),
        "{list}"
    );
    let mut stateless = search.clone();
    stateless["_meta"] = meta.clone();
    let call = modern.request(3, "tools/call", stateless);
    assert_eq!(call["result"]["isError"], false, "{call}");
    assert_eq!(
        call["result"]["structuredContent"]["results"][0]["id"],
        "c-pricing-1"
    );

    assert!(legacy.close().success());
    assert!(modern.close().success());
    host.stop();
}

/// What a Node assistant runs (Claude Desktop, Cursor and VS Code are Electron apps). The script
/// is started without a console, as a GUI app has none, so a console program it starts gets a
/// console window of its own. The control (node itself, started hidden) must have one; the
/// bridge, started with `windowsHide: false`, must not.
const NODE_SPAWN_SCRIPT: &str = r#"'use strict';
const { spawn } = require('node:child_process');
const [bridge, pipe, appExe] = process.argv.slice(2);
const env = { ...process.env, MSD_PIPE_NAME: pipe, MSD_BRIDGE_NO_LAUNCH: '1', MSD_BRIDGE_STARTUP_MS: '5000', MSD_APP_EXE: appExe };
// One inherited handle keeps libuv from adding CREATE_NO_WINDOW, so the control gets a real
// (hidden) console window.
const control = spawn(process.execPath, ['-e', 'setTimeout(() => {}, 30000)'], { windowsHide: true, stdio: ['ignore', 'ignore', 'inherit'] });
const child = spawn(bridge, ['stdio', '--managed-by=mutescroll-desktop'], { windowsHide: false, stdio: ['pipe', 'pipe', 'ignore'], env });
let buffer = '';
child.stdout.setEncoding('utf8');
child.stdout.on('data', (chunk) => {
  buffer += chunk;
  let end;
  while ((end = buffer.indexOf('\n')) >= 0) {
    const line = buffer.slice(0, end);
    buffer = buffer.slice(end + 1);
    const message = JSON.parse(line);
    if (message.id === 1) {
      process.stdout.write(JSON.stringify({ bridgePid: child.pid, controlPid: control.pid, init: message }) + '\n');
    }
  }
});
child.on('exit', (code) => {
  process.stdout.write(JSON.stringify({ bridgeExit: code }) + '\n');
  control.kill();
  process.exit(0);
});
child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-11-25', capabilities: {}, clientInfo: { name: 'e2e-client', version: '1' } } }) + '\n');
process.stdin.on('data', () => child.stdin.end());
"#;

fn node_on_path() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("node.exe"))
        .find(|candidate| candidate.is_file())
}

/// Top-level console windows (classic conhost, ConPTY and Windows Terminal hosts) with the
/// process id Windows reports for each.
fn console_windows() -> Vec<(u32, String)> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId,
    };

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `lparam` is the `Vec` passed to EnumWindows below, alive for the whole call.
        let found = unsafe { &mut *(lparam as *mut Vec<(u32, String)>) };
        let mut class = [0u16; 256];
        // SAFETY: the buffer length is passed; EnumWindows hands us a valid window handle.
        let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        let name = String::from_utf16_lossy(&class[..len.max(0) as usize]);
        if matches!(
            name.as_str(),
            "ConsoleWindowClass" | "PseudoConsoleWindow" | "CASCADIA_HOSTING_WINDOW_CLASS"
        ) {
            let mut pid = 0u32;
            // SAFETY: valid handle and out pointer.
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            found.push((pid, name));
        }
        1
    }

    let mut found: Vec<(u32, String)> = Vec::new();
    // SAFETY: the callback only touches `found`, which outlives the call.
    unsafe { EnumWindows(Some(visit), &mut found as *mut Vec<(u32, String)> as LPARAM) };
    found
}

/// Kills the Node process if the test fails half way (its children then exit on their own:
/// the bridge when its stdin closes, the control after 30 s).
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[test]
fn node_spawns_the_bridge_without_a_console_window() {
    use std::os::windows::process::CommandExt;
    let Some(node) = node_on_path() else {
        eprintln!("skipped: node is not on PATH");
        return;
    };
    let pipe = unique_pipe("node");
    let host = host(&pipe);
    let dir = msd_clientcfg::testutil::scratch("bridge-node");
    let script = dir.join("spawn-bridge.cjs");
    std::fs::write(&script, NODE_SPAWN_SCRIPT).unwrap();
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let mut node = KillOnDrop(
        Command::new(&node)
            .arg(&script)
            .arg(BRIDGE)
            .arg(&pipe)
            .arg(std::env::current_exe().unwrap())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(DETACHED_PROCESS)
            .spawn()
            .expect("node starts"),
    );
    let mut stdin = node.0.stdin.take().unwrap();
    let stdout = node.0.stdout.take().unwrap();
    let stderr = node.0.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut BufReader::new(stderr), &mut text);
        text
    });
    let (tx, lines) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let first: Value = match lines.recv_timeout(Duration::from_secs(30)) {
        Ok(line) => serde_json::from_str(&line).unwrap_or_else(|_| panic!("{line}")),
        Err(_) => {
            drop(node);
            panic!("node did not report the bridge: {}", errors.join().unwrap());
        }
    };
    assert_eq!(
        first["init"]["result"]["protocolVersion"], "2025-11-25",
        "{first}"
    );
    let bridge_pid = first["bridgePid"].as_u64().unwrap() as u32;
    let control_pid = first["controlPid"].as_u64().unwrap() as u32;

    let mut windows = Vec::new();
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        windows = console_windows();
        if windows.iter().any(|(pid, _)| *pid == control_pid) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Look once more for the bridge after the control showed up.
    let bridge_windows: Vec<_> = console_windows()
        .into_iter()
        .filter(|(pid, _)| *pid == bridge_pid)
        .collect();

    writeln!(stdin, "done").unwrap();
    stdin.flush().unwrap();
    let exit: Value = lines
        .recv_timeout(Duration::from_secs(15))
        .map(|line| serde_json::from_str(&line).unwrap())
        .expect("the bridge exits when its stdin closes");
    assert_eq!(exit["bridgeExit"], 0, "{exit}");
    for _ in 0..100 {
        if matches!(node.0.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    host.stop();
    let _ = std::fs::remove_dir_all(dir);

    assert!(
        windows.iter().any(|(pid, _)| *pid == control_pid),
        "the control's hidden console window was not found, so this check cannot see console windows (pid {control_pid}; console windows {windows:?})"
    );
    assert!(
        bridge_windows.is_empty(),
        "the bridge (pid {bridge_pid}) has a console window: {bridge_windows:?}"
    );
}
