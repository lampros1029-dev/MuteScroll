//! stdio ⇄ named-pipe relay (ULTRAPLAN §5.2). stdout carries only MCP bytes; notes go to stderr.
//!
//! - No pipe: start `MuteScrollDesktop.exe --headless` and wait up to 8 s, buffering stdin.
//! - Pipe breaks (app update or restart): requests in flight get "MuteScroll Desktop restarted;
//!   retry.", the bridge reconnects for up to 30 s and replays the cached `initialize` and
//!   `notifications/initialized` (swallowing the reply), so an open session keeps working.
//! - Engine cannot start: standalone error mode, every request gets a JSON-RPC error with the
//!   reason and the next step. A later request tries again.
//!
//! The bridge parses only `id` and `method`; it holds no other protocol logic.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::config::BridgeConfig;

pub const MAX_LINE: usize = 1 << 20;
pub const RESTARTED_MESSAGE: &str = "MuteScroll Desktop restarted; retry.";
pub const NOT_INSTALLED_MESSAGE: &str = "MuteScroll Desktop is not installed on this PC. Reinstall it from mutescroll.xyz/desktop or remove this connection.";
pub const NOT_STARTED_MESSAGE: &str =
    "MuteScroll Desktop did not start. Open it from the Start menu, then try again.";
pub const NOT_RUNNING_MESSAGE: &str = "MuteScroll Desktop is not running. Open it, then try again.";
pub const UNTRUSTED_SERVER_MESSAGE: &str = "Another program is answering on the MuteScroll Desktop connection, so the bridge stopped. Restart the PC, then open MuteScroll Desktop.";
const OVERSIZED_MESSAGE: &str = "The message is larger than 1 MiB.";
/// Standalone mode tries to reach the app again after this long.
const RETRY_AFTER: Duration = Duration::from_secs(10);

/// Splits a byte stream into lines, dropping lines over [`MAX_LINE`].
#[derive(Default)]
pub struct LineSplitter {
    buffer: Vec<u8>,
    discarding: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(Vec<u8>),
    Oversized,
}

impl LineSplitter {
    pub fn push(&mut self, mut chunk: &[u8]) -> Vec<Line> {
        let mut out = Vec::new();
        while let Some(index) = chunk.iter().position(|b| *b == b'\n') {
            let (head, rest) = chunk.split_at(index);
            chunk = &rest[1..];
            if self.discarding {
                self.discarding = false;
                self.buffer.clear();
                continue;
            }
            if self.buffer.len() + head.len() > MAX_LINE {
                self.buffer.clear();
                out.push(Line::Oversized);
                continue;
            }
            self.buffer.extend_from_slice(head);
            let mut line = std::mem::take(&mut self.buffer);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if !line.iter().all(u8::is_ascii_whitespace) {
                out.push(Line::Text(line));
            }
        }
        if !self.discarding {
            if self.buffer.len() + chunk.len() > MAX_LINE {
                self.buffer.clear();
                self.discarding = true;
                out.push(Line::Oversized);
            } else {
                self.buffer.extend_from_slice(chunk);
            }
        }
        out
    }
}

/// `id` (as JSON text) and `method` of a JSON-RPC message.
pub fn id_and_method(message: &Value) -> (Option<String>, Option<String>) {
    let id = message
        .get("id")
        .filter(|id| !id.is_null())
        .map(|id| id.to_string());
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);
    (id, method)
}

pub fn error_line(id: Option<&str>, code: i64, message: &str) -> Vec<u8> {
    let id: Value = id
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or(Value::Null);
    let mut line = json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        .to_string()
        .into_bytes();
    line.push(b'\n');
    line
}

#[cfg(windows)]
pub use self::pipe::{connect, relay};

#[cfg(windows)]
mod pipe {
    use super::*;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

    /// Connects to the app's pipe, starting the app when it is absent, then checks that the
    /// pipe server is MuteScroll Desktop.
    pub async fn connect(
        config: &BridgeConfig,
        wait: Duration,
        launch_after: Duration,
    ) -> Result<NamedPipeClient, String> {
        let started = Instant::now();
        let mut launched = false;
        let mut gate = crate::handover::LaunchGate::new(&crate::config::data_root());
        loop {
            match ClientOptions::new().open(&config.pipe_name) {
                Ok(client) => {
                    verify_server(config, &client)?;
                    return Ok(client);
                }
                Err(error) if error.raw_os_error() == Some(231) => {
                    // Every instance is busy; the app creates the next one right away.
                }
                Err(error) if error.raw_os_error() == Some(2) => {
                    // While the installer runs (an update), the app is not started: it would
                    // hold files the installer replaces. The next pass starts it once setup ends.
                    // The app's handover marker covers the gap before the installer's mutex.
                    let may_launch =
                        gate.may_launch(crate::win::setup_running(), std::time::SystemTime::now());
                    if !launched && config.launch && started.elapsed() >= launch_after && may_launch
                    {
                        let Some(exe) = config.app_exe() else {
                            return Err(NOT_INSTALLED_MESSAGE.to_string());
                        };
                        if let Err(reason) = crate::launch::start_headless(&exe) {
                            eprintln!("mutescroll-desktop-mcp: could not start the app: {reason}");
                            return Err(NOT_STARTED_MESSAGE.to_string());
                        }
                        launched = true;
                    }
                }
                Err(error) => {
                    eprintln!("mutescroll-desktop-mcp: pipe error: {error}");
                    if error.raw_os_error() == Some(5) {
                        return Err(UNTRUSTED_SERVER_MESSAGE.to_string());
                    }
                }
            }
            if started.elapsed() >= wait {
                return Err(if launched {
                    NOT_STARTED_MESSAGE.to_string()
                } else if config.launch {
                    if config.app_exe().is_none() {
                        NOT_INSTALLED_MESSAGE.to_string()
                    } else {
                        NOT_STARTED_MESSAGE.to_string()
                    }
                } else {
                    NOT_RUNNING_MESSAGE.to_string()
                });
            }
            tokio::time::sleep(Duration::from_millis(if launched { 100 } else { 50 })).await;
        }
    }

    fn verify_server(config: &BridgeConfig, client: &NamedPipeClient) -> Result<(), String> {
        match crate::win::pipe_server_image(client) {
            Ok(image) if config.is_trusted_server(&image) => Ok(()),
            Ok(image) if !config.strict_server_check => {
                eprintln!(
                    "mutescroll-desktop-mcp: warning: pipe server is {} (development build)",
                    image.display()
                );
                Ok(())
            }
            Ok(image) => {
                eprintln!(
                    "mutescroll-desktop-mcp: refused pipe server {}",
                    image.display()
                );
                Err(UNTRUSTED_SERVER_MESSAGE.to_string())
            }
            Err(error) if !config.strict_server_check => {
                eprintln!("mutescroll-desktop-mcp: warning: pipe server unknown ({error})");
                Ok(())
            }
            Err(error) => {
                eprintln!("mutescroll-desktop-mcp: pipe server unknown ({error})");
                Err(UNTRUSTED_SERVER_MESSAGE.to_string())
            }
        }
    }

    enum Event {
        Stdin(Vec<u8>),
        StdinOversized,
        StdinClosed,
        Pipe(u64, Vec<u8>),
        PipeClosed(u64),
        Connected(u64, NamedPipeClient),
        ConnectFailed(u64, String),
    }

    enum Mode {
        Connecting,
        Connected(tokio::io::WriteHalf<NamedPipeClient>),
        Standalone(String, Instant),
    }

    struct State {
        generation: u64,
        mode: Mode,
        /// Requests sent to the app and not answered yet.
        pending: HashSet<String>,
        /// Lines waiting for a connection.
        queue: VecDeque<Vec<u8>>,
        initialize: Option<Value>,
        initialized: bool,
        /// Ids of replayed `initialize` requests whose replies are swallowed.
        swallow: HashSet<String>,
        replays: u64,
        was_connected: bool,
    }

    fn spawn_connect(
        events: &mpsc::UnboundedSender<Event>,
        config: &BridgeConfig,
        generation: u64,
        wait: Duration,
        launch_after: Duration,
    ) {
        let events = events.clone();
        let config = config.clone();
        tokio::spawn(async move {
            let event = match connect(&config, wait, launch_after).await {
                Ok(client) => Event::Connected(generation, client),
                Err(reason) => Event::ConnectFailed(generation, reason),
            };
            let _ = events.send(event);
        });
    }

    fn spawn_pipe_reader(
        events: &mpsc::UnboundedSender<Event>,
        generation: u64,
        mut read: tokio::io::ReadHalf<NamedPipeClient>,
    ) {
        let events = events.clone();
        tokio::spawn(async move {
            let mut splitter = LineSplitter::default();
            let mut buffer = vec![0u8; 65_536];
            loop {
                match read.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        for line in splitter.push(&buffer[..n]) {
                            if let Line::Text(line) = line {
                                if events.send(Event::Pipe(generation, line)).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            let _ = events.send(Event::PipeClosed(generation));
        });
    }

    async fn write_out<W: AsyncWrite + Unpin>(out: &mut W, bytes: &[u8]) -> bool {
        out.write_all(bytes).await.is_ok() && out.flush().await.is_ok()
    }

    /// Sends one client line to the app. Returns false when the pipe write failed.
    async fn forward(state: &mut State, line: &[u8]) -> bool {
        let Mode::Connected(writer) = &mut state.mode else {
            return false;
        };
        let mut framed = line.to_vec();
        framed.push(b'\n');
        if writer.write_all(&framed).await.is_err() || writer.flush().await.is_err() {
            return false;
        }
        if let Ok(message) = serde_json::from_slice::<Value>(line) {
            if let (Some(id), Some(_)) = id_and_method(&message) {
                state.pending.insert(id);
            }
        }
        true
    }

    /// Runs the relay until stdin closes. Returns the process exit code.
    pub async fn relay(config: BridgeConfig) -> i32 {
        let (events, mut inbox) = mpsc::unbounded_channel::<Event>();
        {
            let events = events.clone();
            tokio::spawn(async move {
                let mut stdin = tokio::io::stdin();
                let mut splitter = LineSplitter::default();
                let mut buffer = vec![0u8; 65_536];
                loop {
                    match stdin.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            for line in splitter.push(&buffer[..n]) {
                                let event = match line {
                                    Line::Text(line) => Event::Stdin(line),
                                    Line::Oversized => Event::StdinOversized,
                                };
                                if events.send(event).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
                let _ = events.send(Event::StdinClosed);
            });
        }
        let mut stdout = tokio::io::stdout();
        let mut state = State {
            generation: 1,
            mode: Mode::Connecting,
            pending: HashSet::new(),
            queue: VecDeque::new(),
            initialize: None,
            initialized: false,
            swallow: HashSet::new(),
            replays: 0,
            was_connected: false,
        };
        spawn_connect(
            &events,
            &config,
            state.generation,
            config.startup_wait,
            Duration::ZERO,
        );

        while let Some(event) = inbox.recv().await {
            match event {
                Event::Stdin(line) => {
                    let parsed = serde_json::from_slice::<Value>(&line).ok();
                    let (id, method) = parsed.as_ref().map(id_and_method).unwrap_or_default();
                    match method.as_deref() {
                        Some("initialize") if id.is_some() => state.initialize = parsed.clone(),
                        Some("notifications/initialized") => state.initialized = true,
                        _ => {}
                    }
                    let standalone = match &state.mode {
                        Mode::Standalone(reason, since) => {
                            Some((reason.clone(), since.elapsed() >= RETRY_AFTER))
                        }
                        _ => None,
                    };
                    match standalone {
                        None if matches!(state.mode, Mode::Connected(_)) => {
                            if !forward(&mut state, &line).await {
                                state.queue.push_front(line);
                                disconnect(&mut state, &events, &config, &mut stdout).await;
                            }
                        }
                        None => state.queue.push_back(line),
                        Some((_, true)) => {
                            state.queue.push_back(line);
                            state.generation += 1;
                            state.mode = Mode::Connecting;
                            spawn_connect(
                                &events,
                                &config,
                                state.generation,
                                config.startup_wait,
                                Duration::ZERO,
                            );
                        }
                        Some((reason, false)) => {
                            if let (Some(id), Some(_)) = (id, method) {
                                let reply = error_line(Some(&id), -32000, &reason);
                                if !write_out(&mut stdout, &reply).await {
                                    return 0;
                                }
                            }
                        }
                    }
                }
                Event::StdinOversized => {
                    let reply = error_line(None, -32600, OVERSIZED_MESSAGE);
                    if !write_out(&mut stdout, &reply).await {
                        return 0;
                    }
                }
                Event::StdinClosed => return 0,
                Event::Pipe(generation, line) if generation == state.generation => {
                    if let Ok(message) = serde_json::from_slice::<Value>(&line) {
                        if let (Some(id), None) = id_and_method(&message) {
                            if state.swallow.remove(&id) {
                                continue;
                            }
                            state.pending.remove(&id);
                        }
                    }
                    let mut framed = line;
                    framed.push(b'\n');
                    if !write_out(&mut stdout, &framed).await {
                        return 0;
                    }
                }
                Event::PipeClosed(generation) if generation == state.generation => {
                    if matches!(state.mode, Mode::Connected(_)) {
                        disconnect(&mut state, &events, &config, &mut stdout).await;
                    }
                }
                Event::Connected(generation, client) if generation == state.generation => {
                    let (read, write) = tokio::io::split(client);
                    spawn_pipe_reader(&events, generation, read);
                    state.mode = Mode::Connected(write);
                    if state.was_connected {
                        if let Some(mut init) = state.initialize.clone() {
                            state.replays += 1;
                            let replay_id = format!("msd-bridge-replay-{}", state.replays);
                            init["id"] = Value::String(replay_id.clone());
                            state.swallow.insert(Value::String(replay_id).to_string());
                            let _ = forward(&mut state, init.to_string().as_bytes()).await;
                            if state.initialized {
                                let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
                                let _ = forward(&mut state, note.to_string().as_bytes()).await;
                            }
                        }
                    }
                    state.was_connected = true;
                    while let Some(line) = state.queue.pop_front() {
                        if !forward(&mut state, &line).await {
                            state.queue.push_front(line);
                            disconnect(&mut state, &events, &config, &mut stdout).await;
                            break;
                        }
                    }
                }
                Event::ConnectFailed(generation, reason) if generation == state.generation => {
                    eprintln!("mutescroll-desktop-mcp: {reason}");
                    for line in std::mem::take(&mut state.queue) {
                        if let Ok(message) = serde_json::from_slice::<Value>(&line) {
                            if let (Some(id), Some(_)) = id_and_method(&message) {
                                let reply = error_line(Some(&id), -32000, &reason);
                                if !write_out(&mut stdout, &reply).await {
                                    return 0;
                                }
                            }
                        }
                    }
                    state.mode = Mode::Standalone(reason, Instant::now());
                }
                _ => {}
            }
        }
        0
    }

    async fn disconnect<W: AsyncWrite + Unpin>(
        state: &mut State,
        events: &mpsc::UnboundedSender<Event>,
        config: &BridgeConfig,
        stdout: &mut W,
    ) {
        state.mode = Mode::Connecting;
        state.swallow.clear();
        for id in std::mem::take(&mut state.pending) {
            let _ = write_out(stdout, &error_line(Some(&id), -32000, RESTARTED_MESSAGE)).await;
        }
        state.generation += 1;
        spawn_connect(
            events,
            config,
            state.generation,
            config.reconnect_wait,
            Duration::from_secs(2),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lines_across_chunks_and_drops_oversized_ones() {
        let mut splitter = LineSplitter::default();
        assert!(splitter.push(b"{\"a\":").is_empty());
        assert_eq!(
            splitter.push(b"1}\r\n\n{\"b\":2}\n"),
            vec![
                Line::Text(b"{\"a\":1}".to_vec()),
                Line::Text(b"{\"b\":2}".to_vec())
            ]
        );
        let huge = vec![b'x'; MAX_LINE + 10];
        assert_eq!(splitter.push(&huge), vec![Line::Oversized]);
        assert!(splitter.push(b"still the same line").is_empty());
        assert_eq!(splitter.push(b"\n{}\n"), vec![Line::Text(b"{}".to_vec())]);
    }

    #[test]
    fn errors_keep_the_request_id() {
        let line = error_line(Some("7"), -32000, RESTARTED_MESSAGE);
        let value: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(value["id"], 7);
        assert_eq!(value["error"]["message"], RESTARTED_MESSAGE);
        let text_id = error_line(Some("\"abc\""), -32000, "x");
        let value: Value = serde_json::from_slice(&text_id).unwrap();
        assert_eq!(value["id"], "abc");
        let (id, method) = id_and_method(&json!({"id": 3, "method": "tools/list"}));
        assert_eq!(id.as_deref(), Some("3"));
        assert_eq!(method.as_deref(), Some("tools/list"));
        let (id, method) = id_and_method(&json!({"method": "notifications/initialized"}));
        assert!(id.is_none());
        assert_eq!(method.as_deref(), Some("notifications/initialized"));
    }
}
