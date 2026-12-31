//! Test double for `llama-server.exe` (used only by this crate's tests; never shipped).
//!
//! Speaks the parts of the llama-server HTTP API the runtime uses: `/health`, `/v1/embeddings`,
//! `/v1/chat/completions` (SSE over chunked encoding), `/slots`, `/tokenize`, with the same
//! `--port`, `--api-key`, `-m` and `-dev` flags. The model file name selects a fault:
//! `crash` exits while loading, `lost` reports a lost Vulkan device when run on a GPU,
//! `gpuexit` exits during the load on a GPU with no device-lost line (what an out-of-memory
//! Vulkan load looks like), `hang` never becomes healthy, `stuck` keeps its slot busy after a
//! disconnect, `slow` streams slowly, `prefill` spends 10 s "reading the prompt" before the
//! first token with the slot busy (like recent llama-server builds, the response head comes with
//! the first token; `headfirst` sends the head at once), and frees the slot when the client
//! disconnects meanwhile. `lateready` answers `/health` with 503 ("loading the model") for 4 s.
//!
//! `--version` prints a version line and exits 0. A file `fake-version` next to the executable
//! changes that: `exit:<code>` exits with that code (for example `-1073741515`, 0xC0000135, a
//! missing DLL), `hang` never exits.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Opts {
    port: u16,
    key: String,
    model: String,
    device: String,
    embeddings: bool,
    rerank: bool,
    /// `-m` exactly as given.
    model_arg: String,
}

fn parse() -> Opts {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| {
        args.windows(2)
            .find(|w| w[0] == flag)
            .map(|w| w[1].clone())
            .unwrap_or_default()
    };
    Opts {
        port: value("--port").parse().unwrap_or(0),
        key: value("--api-key"),
        // Faults are chosen by the model's file name; `-m` is an absolute path.
        model: std::path::Path::new(&value("-m"))
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        model_arg: value("-m"),
        device: value("-dev"),
        embeddings: args.iter().any(|a| a == "--embeddings"),
        rerank: args.iter().any(|a| a == "--rerank"),
    }
}

fn main() {
    let opts = parse();
    if std::env::args().any(|a| a == "--version") {
        let behaviour = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|d| d.join("fake-version")))
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default();
        let behaviour = behaviour.trim();
        if let Some(code) = behaviour.strip_prefix("exit:") {
            std::process::exit(code.trim().parse().unwrap_or(1));
        }
        if behaviour == "hang" {
            std::thread::sleep(Duration::from_secs(60));
        }
        eprintln!("version: 13465 (fake)");
        eprintln!("built with fake for x86_64");
        return;
    }
    if std::env::args().any(|a| a == "--list-devices") {
        println!("Available devices:\n  Vulkan0: Fake GPU 6000 (6144 MiB, 5000 MiB free)");
        return;
    }
    eprintln!(
        "fake: loading {} on {} key={}",
        opts.model, opts.device, opts.key
    );
    #[cfg(windows)]
    {
        // SAFETY: reads a process-wide flag.
        let mode = unsafe { windows_sys::Win32::System::Diagnostics::Debug::GetErrorMode() };
        eprintln!("fake: error_mode={mode}");
    }
    eprintln!(
        "fake: cwd={} model_arg={}",
        std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        opts.model_arg
    );
    if opts.model.contains("crash") {
        eprintln!("fake: llama_model_load: error loading model");
        std::process::exit(3);
    }
    if opts.model.contains("gpuexit") && opts.device != "none" {
        std::thread::sleep(Duration::from_millis(100));
        eprintln!("llama_model_load_from_file_impl: using device Vulkan0");
        eprintln!("load_tensors: loading model tensors, this can take a while...");
        std::process::exit(-1_073_741_819); // 0xC0000005, no message
    }
    if opts.model.contains("lost") && opts.device != "none" {
        std::thread::sleep(Duration::from_millis(100));
        eprintln!("ggml_vulkan: vk::Queue::submit: ErrorDeviceLost");
        std::process::exit(1);
    }
    let listener = match TcpListener::bind(("127.0.0.1", opts.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("fake: couldn't bind HTTP server socket: {e}");
            std::process::exit(1);
        }
    };
    eprintln!(
        "fake: server is listening on http://127.0.0.1:{}",
        opts.port
    );
    let started = Instant::now();
    let busy = Arc::new(AtomicBool::new(false));
    let opts = Arc::new(opts);
    for stream in listener.incoming().flatten() {
        let (opts, busy) = (Arc::clone(&opts), Arc::clone(&busy));
        std::thread::spawn(move || {
            let _ = handle(stream, &opts, &busy, started);
        });
    }
}

fn handle(
    stream: TcpStream,
    opts: &Opts,
    busy: &AtomicBool,
    started: Instant,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
    let mut len = 0usize;
    let mut auth = String::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h == "\r\n" {
            break;
        }
        let lower = h.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
        if lower.starts_with("authorization:") {
            auth = h["authorization:".len()..].trim().to_string();
        }
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let mut out = stream;
    let load = if opts.model.contains("lateready") {
        Duration::from_secs(4)
    } else {
        Duration::from_millis(300)
    };
    let ready = started.elapsed() > load && !opts.model.contains("hang");
    if path == "/health" {
        return if ready {
            reply(&mut out, 200, r#"{"status":"ok"}"#)
        } else {
            reply(&mut out, 503, r#"{"error":{"message":"Loading model"}}"#)
        };
    }
    if auth != format!("Bearer {}", opts.key) {
        return reply(&mut out, 401, r#"{"error":{"message":"Invalid API Key"}}"#);
    }
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    match path.as_str() {
        "/slots" => reply(
            &mut out,
            200,
            &format!(
                r#"[{{"id":0,"is_processing":{}}}]"#,
                busy.load(Ordering::SeqCst)
            ),
        ),
        "/tokenize" => {
            let n = json["content"]
                .as_str()
                .unwrap_or("")
                .split_whitespace()
                .count();
            let tokens: Vec<usize> = (0..n).collect();
            reply(
                &mut out,
                200,
                &serde_json::json!({ "tokens": tokens }).to_string(),
            )
        }
        "/v1/embeddings" if opts.embeddings => {
            let inputs: Vec<String> = match &json["input"] {
                serde_json::Value::Array(a) => a
                    .iter()
                    .map(|v| v.as_str().unwrap_or("").to_string())
                    .collect(),
                serde_json::Value::String(s) => vec![s.clone()],
                _ => Vec::new(),
            };
            if opts.model.contains("slowembed") {
                // One slot, like the real one: requests wait for each other, 400 ms a text.
                static SLOT: std::sync::Mutex<()> = std::sync::Mutex::new(());
                let _slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
                std::thread::sleep(Duration::from_millis(400 * inputs.len() as u64));
            }
            let data: Vec<serde_json::Value> = inputs
                .iter()
                .enumerate()
                .map(|(i, t)| serde_json::json!({"index": i, "object": "embedding", "embedding": fake_vector(t)}))
                .collect();
            reply(
                &mut out,
                200,
                &serde_json::json!({"object": "list", "data": data}).to_string(),
            )
        }
        "/v1/rerank" if opts.rerank => {
            if opts.model.contains("slowrerank") {
                std::thread::sleep(Duration::from_secs(3));
            }
            // One point per word of the question in the passage, best first as the real server.
            let query = json["query"].as_str().unwrap_or("").to_lowercase();
            let mut results: Vec<(usize, f64)> = json["documents"]
                .as_array()
                .map(|docs| {
                    docs.iter()
                        .enumerate()
                        .map(|(i, d)| {
                            let text = d.as_str().unwrap_or("").to_lowercase();
                            let hits = query.split_whitespace().filter(|w| text.contains(w));
                            (i, hits.count() as f64 - 1.0)
                        })
                        .collect()
                })
                .unwrap_or_default();
            results.sort_by(|a, b| b.1.total_cmp(&a.1));
            eprintln!("fake: reranked {}", results.len());
            let results: Vec<serde_json::Value> = results
                .into_iter()
                .map(|(i, s)| serde_json::json!({"index": i, "relevance_score": s}))
                .collect();
            reply(
                &mut out,
                200,
                &serde_json::json!({"object": "list", "results": results}).to_string(),
            )
        }
        "/v1/chat/completions" if !opts.embeddings => stream_chat(&mut out, opts, busy, &json),
        _ => reply(&mut out, 404, r#"{"error":{"message":"not found"}}"#),
    }
}

fn fake_vector(text: &str) -> Vec<f32> {
    let mut v = [0f32; 8];
    for (i, b) in text.bytes().enumerate() {
        v[i % 8] += (b as f32) / 255.0;
    }
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
    v.iter().map(|x| x / norm).collect()
}

fn reply(out: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// True once the client has closed or reset the connection (it sends nothing after the request).
fn client_gone(out: &TcpStream) -> bool {
    if out.set_nonblocking(true).is_err() {
        return true;
    }
    let mut probe = [0u8; 1];
    let gone = match out.peek(&mut probe) {
        Ok(0) => true,
        Ok(_) => false,
        Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
    };
    let _ = out.set_nonblocking(false);
    gone
}

fn chunk(out: &mut TcpStream, data: &str) -> std::io::Result<()> {
    write!(out, "{:x}\r\n{data}\r\n", data.len())?;
    out.flush()
}

fn stream_chat(
    out: &mut TcpStream,
    opts: &Opts,
    busy: &AtomicBool,
    json: &serde_json::Value,
) -> std::io::Result<()> {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
    let head_first = !opts.model.contains("prefill") || opts.model.contains("headfirst");
    if head_first {
        write!(out, "{head}")?;
        out.flush()?;
    }
    busy.store(true, Ordering::SeqCst);
    if opts.model.contains("prefill") {
        // "Prompt processing": no token for 10 s; a disconnect cancels it (like llama-server).
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            if client_gone(out) {
                eprintln!("fake: client closed during prompt processing");
                if !opts.model.contains("stuck") {
                    busy.store(false, Ordering::SeqCst);
                }
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if !head_first {
        write!(out, "{head}")?;
    }
    let max = json["max_tokens"].as_u64().unwrap_or(64) as usize;
    let question = json["messages"]
        .as_array()
        .and_then(|m| m.last())
        .and_then(|m| m["content"].as_str())
        .unwrap_or("");
    let words: Vec<String> = if question
        .chars()
        .any(|c| ('\u{0370}'..='\u{03ff}').contains(&c))
    {
        "Ο ομιλητής 1 είπε ότι ο προϋπολογισμός είναι 42.500 ευρώ [1] ."
    } else {
        "Speaker 1 said the budget is 42,500 euros [1] ."
    }
    .split(' ')
    .map(|w| format!("{w} "))
    .collect();
    let delay = if opts.model.contains("slow") { 300 } else { 40 };
    let mut sent = 0usize;
    let mut finish = "stop";
    for word in words.iter().cycle().take(if opts.model.contains("slow") {
        200
    } else {
        words.len()
    }) {
        if sent >= max {
            finish = "length";
            break;
        }
        let event = serde_json::json!({"choices": [{"index": 0, "delta": {"content": word}, "finish_reason": null}]});
        if chunk(out, &format!("data: {event}\n\n")).is_err() {
            // Client went away: a real server frees the slot; "stuck" models do not.
            if !opts.model.contains("stuck") {
                busy.store(false, Ordering::SeqCst);
            }
            return Ok(());
        }
        sent += 1;
        std::thread::sleep(Duration::from_millis(delay));
    }
    let done = serde_json::json!({
        "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
        "usage": {"prompt_tokens": 12, "completion_tokens": sent},
        "timings": {"prompt_n": 12, "prompt_per_second": 500.0, "predicted_n": sent, "predicted_per_second": 25.0}
    });
    let _ = chunk(out, &format!("data: {done}\n\n"));
    let _ = chunk(out, "data: [DONE]\n\n");
    let _ = write!(out, "0\r\n\r\n");
    busy.store(false, Ordering::SeqCst);
    Ok(())
}
