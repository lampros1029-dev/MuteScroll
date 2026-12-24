//! Test double for `llama-server.exe` (used only by this crate's tests; never shipped).
//!
//! Speaks the parts of the llama-server HTTP API the runtime uses: `/health`, `/v1/embeddings`,
//! `/v1/chat/completions` (SSE over chunked encoding), `/slots`, `/tokenize`, with the same
//! `--port`, `--api-key`, `-m` and `-dev` flags. The model file name selects a fault:
//! `crash` exits while loading, `lost` reports a lost Vulkan device when run on a GPU, `hang`
//! never becomes healthy, `stuck` keeps its slot busy after a disconnect, `slow` streams slowly.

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
        model: value("-m"),
        device: value("-dev"),
        embeddings: args.iter().any(|a| a == "--embeddings"),
    }
}

fn main() {
    let opts = parse();
    if std::env::args().any(|a| a == "--list-devices") {
        println!("Available devices:\n  Vulkan0: Fake GPU 6000 (6144 MiB, 5000 MiB free)");
        return;
    }
    eprintln!(
        "fake: loading {} on {} key={}",
        opts.model, opts.device, opts.key
    );
    if opts.model.contains("crash") {
        eprintln!("fake: llama_model_load: error loading model");
        std::process::exit(3);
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
    let ready = started.elapsed() > Duration::from_millis(300) && !opts.model.contains("hang");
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
    write!(
        out,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    )?;
    busy.store(true, Ordering::SeqCst);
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
