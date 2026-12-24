//! The answer pipeline with the real answer model, run by hand:
//!
//! ```text
//! cargo test -p msd-llm --test real_model -- --ignored --nocapture
//! ```
//!
//! Starts the pinned `llama-server.exe` from `D:\msd-dev-data\components` (or `MSD_COMPONENTS`)
//! with Qwen3.5-2B on `Vulkan0` (`MSD_REAL_DEVICE=none` for the CPU), on 127.0.0.1 with a random
//! port and key, and talks to it with a minimal OpenAI-style SSE client written here, so this
//! test depends only on this crate. It checks an English answer, a Greek answer, Stop within 2 s,
//! that the slot is free after Stop, and a whole-transcript summary, and prints first-token
//! latency and speed. The server is killed when the test ends. Logs go to `D:\msd-tmp\answers`
//! (or `MSD_TEST_ROOT`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use msd_llm::answer::{answer, AnswerRequest, Event, Retrieval};
use msd_llm::summary::{summarize, SummaryRequest};
use msd_llm::{CancelToken, Profile};
use msd_types::api::{AnswerSource, ChatDone};
use msd_types::{ChatMessage, ChatModel, ChatRole, GenOutcome, GenParams};

struct Server {
    child: Child,
    port: u16,
    key: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn components() -> PathBuf {
    std::env::var_os("MSD_COMPONENTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-dev-data\components"))
}

fn scratch() -> PathBuf {
    let root = std::env::var_os("MSD_TEST_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-tmp\answers"));
    let _ = std::fs::create_dir_all(&root);
    root
}

fn find_exe(components: &Path) -> Option<PathBuf> {
    std::fs::read_dir(components.join("runtime"))
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path().join("llama-server.exe"))
        .find(|path| path.exists())
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .unwrap_or(18_080)
}

struct Head {
    status: u16,
    chunked: bool,
}

fn request(
    port: u16,
    method: &str,
    path: &str,
    key: &str,
    body: Option<&str>,
    timeout: Duration,
) -> std::io::Result<(Head, BufReader<TcpStream>)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(timeout))?;
    let body = body.unwrap_or("");
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {key}\r\n\
         Content-Type: application/json\r\nAccept: text/event-stream\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line)?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let mut chunked = false;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            chunked = true;
        }
    }
    Ok((Head { status, chunked }, reader))
}

/// Feed body lines to `on_line` (chunked or plain); `false` stops reading and drops the stream.
fn for_each_line(
    reader: &mut BufReader<TcpStream>,
    chunked: bool,
    on_line: &mut dyn FnMut(&str) -> bool,
) -> std::io::Result<bool> {
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let data = if chunked {
            let mut size_line = String::new();
            if reader.read_line(&mut size_line)? == 0 {
                break;
            }
            let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or("0"), 16)
                .unwrap_or(0);
            if size == 0 {
                break;
            }
            let mut buf = vec![0u8; size];
            reader.read_exact(&mut buf)?;
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf)?;
            buf
        } else {
            let mut buf = vec![0u8; 4096];
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            buf.truncate(n);
            buf
        };
        pending.extend_from_slice(&data);
        while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            if !on_line(String::from_utf8_lossy(&line).trim_end()) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn start(exe: &Path, model: &Path, device: &str, log: &Path) -> Option<Server> {
    let port = free_port();
    let key = format!("k{:x}", std::process::id() as u64 * 7919 + port as u64);
    let log_file = std::fs::File::create(log).ok()?;
    let err_file = log_file.try_clone().ok()?;
    let mut args: Vec<String> = vec![
        "-m".into(),
        model.display().to_string(),
        "-c".into(),
        "8192".into(),
        "-np".into(),
        "1".into(),
        "--jinja".into(),
        "--reasoning-budget".into(),
        "0".into(),
        "--no-mmproj".into(),
        "--no-webui".into(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "--api-key".into(),
        key.clone(),
        "-dev".into(),
        device.into(),
    ];
    if device != "none" {
        args.extend(["-ngl".into(), "99".into()]);
    }
    let child = Command::new(exe)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(err_file))
        .spawn()
        .ok()?;
    let mut server = Server { child, port, key };
    // Loading takes 5–60 s on this PC, longer while other builds use the memory.
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = server.child.try_wait() {
            return None;
        }
        if let Ok((head, _)) = request(
            port,
            "GET",
            "/health",
            &server.key,
            None,
            Duration::from_secs(2),
        ) {
            if head.status == 200 {
                return Some(server);
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    let _ = server.child.kill();
    None
}

struct RealChat {
    port: u16,
    key: String,
    id: String,
    /// Context the pipeline budgets for (the server itself runs with 8192).
    ctx: u32,
    pieces: Mutex<u32>,
}

impl ChatModel for RealChat {
    fn model_id(&self) -> String {
        self.id.clone()
    }

    fn context_tokens(&self) -> u32 {
        self.ctx
    }

    fn count_tokens(&self, text: &str) -> u32 {
        // Greek runs about 1.7× English per character.
        let greek = msd_llm::lang::greek_ratio(text) > 0.3;
        let per = if greek { 2.5 } else { 4.0 };
        (text.chars().count() as f32 / per).ceil() as u32
    }

    fn stream(
        &self,
        messages: &[ChatMessage],
        params: &GenParams,
        on_delta: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenOutcome, String> {
        let body = serde_json::json!({
            "model": self.id,
            "messages": messages.iter().map(|m| serde_json::json!({
                "role": match m.role { ChatRole::System => "system", ChatRole::User => "user", ChatRole::Assistant => "assistant" },
                "content": m.content,
            })).collect::<Vec<_>>(),
            "stream": true,
            "max_tokens": params.max_tokens,
            "temperature": params.temperature,
            "top_p": 0.9,
            "min_p": 0.05,
            "repeat_penalty": 1.05,
            "chat_template_kwargs": { "enable_thinking": false },
            // Same as the runtime's client: the server ends generation before a stop string.
            "stop": params.stop,
        })
        .to_string();
        let (head, mut reader) = request(
            self.port,
            "POST",
            "/v1/chat/completions",
            &self.key,
            Some(&body),
            Duration::from_secs(120),
        )
        .map_err(|err| err.to_string())?;
        if head.status != 200 {
            return Err(format!("chat server answered {}", head.status));
        }
        let mut outcome = GenOutcome::default();
        let mut cancelled = false;
        let finished = for_each_line(&mut reader, head.chunked, &mut |line| {
            let Some(data) = line.strip_prefix("data: ") else {
                return true;
            };
            if data == "[DONE]" {
                return false;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
                return true;
            };
            if value["choices"][0]["finish_reason"].as_str() == Some("length") {
                outcome.truncated = true;
            }
            if let Some(piece) = value["choices"][0]["delta"]["content"].as_str() {
                if !piece.is_empty() {
                    if let Ok(mut n) = self.pieces.lock() {
                        *n += 1;
                    }
                    if !on_delta(piece) {
                        cancelled = true;
                        return false;
                    }
                    outcome.text.push_str(piece);
                }
            }
            true
        })
        .map_err(|err| err.to_string())?;
        let _ = finished;
        outcome.cancelled = cancelled;
        Ok(outcome)
    }
}

fn source(
    n: u32,
    title: &str,
    at: &str,
    end: &str,
    ms: u64,
    lang: &str,
    text: &str,
) -> AnswerSource {
    AnswerSource {
        n,
        chunk_id: format!("c{n}"),
        transcript_id: format!("t-{lang}"),
        title: title.into(),
        start_ms: Some(ms),
        end_ms: Some(ms + 30_000),
        timestamp: at.into(),
        end_timestamp: end.into(),
        speakers: vec!["Speaker 1".into(), "Speaker 2".into()],
        language: Some(lang.into()),
        text: text.into(),
        quote: text.into(),
        open_url: format!(
            "mutescroll-desktop://open?transcript=t-{lang}&t={}",
            ms / 1000
        ),
        ..AnswerSource::default()
    }
}

fn english() -> Vec<AnswerSource> {
    vec![
        source(1, "Pricing talk", "[03:20]", "[03:50]", 200_000, "en",
            "[03:20] Speaker 1: The price is 20 euros per seat for small teams.\n[03:35] Speaker 2: Teams with more than 10 people get 15% off."),
        source(2, "Pricing talk", "[05:00]", "[05:30]", 300_000, "en",
            "[05:00] Speaker 1: Seats grew by 3,5% after the change.\n[05:12] Speaker 2: The trial lasts 14 days."),
        source(3, "Pricing talk", "[00:00]", "[00:40]", 0, "en",
            "[00:00] Speaker 1: Welcome, today we talk about pricing.\n[00:20] Speaker 2: And about the weather in Athens."),
    ]
}

fn greek() -> Vec<AnswerSource> {
    vec![
        source(1, "Ομιλία για τις τιμές", "[00:40]", "[01:10]", 40_000, "el",
            "[00:40] Speaker 1: Η τιμή είναι 12 ευρώ τον μήνα για κάθε θέση.\n[01:10] Speaker 2: Οι ομάδες με πάνω από 10 άτομα παίρνουν έκπτωση 15%."),
        source(2, "Ομιλία για τις τιμές", "[01:40]", "[02:00]", 100_000, "el",
            "[01:40] Speaker 1: Η δοκιμή διαρκεί 14 ημέρες."),
    ]
}

fn retrieval(sources: Vec<AnswerSource>) -> Retrieval {
    Retrieval {
        sources,
        confidence: Some("high".into()),
        calibrated: false,
        closest: Vec::new(),
    }
}

fn timed(
    label: &str,
    model: &Arc<RealChat>,
    question: &str,
    sources: Vec<AnswerSource>,
) -> (ChatDone, Option<Duration>, Duration, u32) {
    let req = AnswerRequest::new(label, question, Profile::default());
    let started = Instant::now();
    let mut first: Option<Duration> = None;
    let before = *model.pieces.lock().unwrap();
    let as_model: Arc<dyn ChatModel> = model.clone();
    let done = answer(
        &req,
        retrieval(sources),
        Some(as_model),
        &CancelToken::new(),
        &mut |event| {
            if let Event::Delta(_) = event {
                first.get_or_insert_with(|| started.elapsed());
            }
        },
    );
    let total = started.elapsed();
    let pieces = *model.pieces.lock().unwrap() - before;
    eprintln!(
        "\n[{label}] {question}\n  status {} · lang {} · first token {:?} · total {:?} · {} pieces · cited {:?} · badges {:?}\n  {}\n  {}",
        done.status,
        done.language,
        first,
        total,
        pieces,
        done.cited,
        done.badges.iter().map(|b| format!("{}: {}", b.kind, b.detail)).collect::<Vec<_>>(),
        done.label,
        done.text.replace('\n', "\n  ")
    );
    (done, first, total, pieces)
}

#[test]
#[ignore = "needs the downloaded runtime and answer model"]
fn real_model_answers_stops_and_summarizes() {
    let components = components();
    let model_file = components.join("models").join("Qwen3.5-2B-Q4_K_M.gguf");
    let Some(exe) = find_exe(&components).filter(|_| model_file.exists()) else {
        eprintln!(
            "skipped: no runtime or answer model in {}",
            components.display()
        );
        return;
    };
    let wanted = std::env::var("MSD_REAL_DEVICE").unwrap_or_else(|_| "Vulkan0".into());
    let log = scratch().join(format!("llama-real-model-{wanted}.log"));
    let cpu_log = scratch().join("llama-real-model-none.log");
    let started = Instant::now();
    let (server, device) = match start(&exe, &model_file, &wanted, &log) {
        Some(server) => (server, wanted.clone()),
        None if wanted != "none" => {
            eprintln!(
                "{wanted} did not start (see {}); trying the CPU",
                log.display()
            );
            (
                start(&exe, &model_file, "none", &cpu_log)
                    .expect("llama-server did not start on the CPU"),
                "none".to_string(),
            )
        }
        None => panic!("llama-server did not start; see {}", log.display()),
    };
    eprintln!("llama-server on {device} ready in {:?}", started.elapsed());
    let model = Arc::new(RealChat {
        port: server.port,
        key: server.key.clone(),
        id: "qwen3.5-2b-instruct-q4_k_m".into(),
        ctx: 8192,
        pieces: Mutex::new(0),
    });

    // Warm-up (loads weights into the cache; not measured).
    let _ = timed("warm", &model, "What is the price per seat?", english());

    let (en, en_first, en_total, en_pieces) =
        timed("en", &model, "What is the price per seat?", english());
    assert_eq!(en.status, "answered", "{en:?}");
    assert_eq!(en.language, "en");
    assert_eq!(en.label, "AI answer from Qwen3.5-2B on this PC");
    assert!(!en.cited.is_empty(), "the answer cites a source");
    assert!(en.text.contains("20"), "the price is copied as written");
    assert!(en_first.is_some());
    eprintln!(
        "  speed ≈ {:.1} pieces/s after the first token",
        en_pieces as f64 / (en_total - en_first.unwrap()).as_secs_f64().max(0.001)
    );

    let (el, el_first, _, _) = timed("el", &model, "Πόσο κοστίζει κάθε θέση τον μήνα;", greek());
    assert_eq!(el.status, "answered", "{el:?}");
    assert_eq!(el.language, "el");
    assert!(el.label.starts_with("Απάντηση ΤΝ από το Qwen3.5-2B"));
    assert!(el.text.contains("12"));
    assert!(
        !el.badges.iter().any(|b| b.kind == "language_mismatch"),
        "the Greek question gets a Greek answer"
    );
    assert!(el_first.is_some());

    // Stop after the first piece: done within 2 s, then the slot answers again at once.
    let req = AnswerRequest::new(
        "stop",
        "Explain in detail, step by step, everything they said about prices, seats, teams, discounts and the trial.",
        Profile {
            length: "detailed".into(),
            ..Profile::default()
        },
    );
    let cancel = CancelToken::new();
    let mut pressed: Option<Instant> = None;
    let as_model: Arc<dyn ChatModel> = model.clone();
    let stopped = answer(
        &req,
        retrieval(english()),
        Some(as_model),
        &cancel,
        &mut |event| {
            if let Event::Delta(_) = event {
                if pressed.is_none() {
                    pressed = Some(Instant::now());
                    cancel.cancel();
                }
            }
        },
    );
    let stop_took = pressed.map(|p| p.elapsed());
    eprintln!(
        "\n[stop] status {} · Stop → done in {:?} · partial {:?}",
        stopped.status, stop_took, stopped.text
    );
    assert_eq!(stopped.status, "stopped");
    assert!(stop_took.unwrap() < Duration::from_secs(2));
    let (after, after_first, _, _) =
        timed("after-stop", &model, "How long is the trial?", english());
    assert_eq!(after.status, "answered");
    assert!(
        after_first.unwrap() < Duration::from_secs(10),
        "the slot was freed by Stop"
    );
    // The refusal is a stop string: it never trails a cited answer.
    for done in [&en, &el, &after] {
        assert!(
            !done.text.contains("cover this") && !done.text.contains("δεν καλύπτουν"),
            "{}",
            done.text
        );
    }

    // Whole-transcript summary (map-reduce path forced by a long transcript).
    let mut parts = Vec::new();
    for i in 0..40u32 {
        let minute = i * 2;
        let line = match i {
            5 => "Speaker 1: The price is 20 euros per seat for small teams.".to_string(),
            11 => "Speaker 2: Teams with more than 10 people get 15% off.".to_string(),
            17 => "Speaker 1: The trial lasts 14 days and needs no card.".to_string(),
            _ => format!("Speaker 2: Part {i} covers onboarding step {i}, support hours and the export formats in some detail, with examples from customers."),
        };
        let text = format!(
            "[{minute:02}:00] {line}\n[{minute:02}:30] Speaker 1: {}",
            "We went through the questions people asked about this part. ".repeat(6)
        );
        parts.push(source(
            i + 1,
            "Pricing talk",
            &format!("[{minute:02}:00]"),
            &format!("[{minute:02}:59]"),
            minute as u64 * 60_000,
            "en",
            &text,
        ));
    }
    let mut req = SummaryRequest::new("sum", "t-en", "Pricing talk", Profile::default());
    req.question = Some("Summarize this transcript".into());
    let summary_started = Instant::now();
    let progress = Mutex::new(Vec::new());
    // Budget as a 4096-token tier so the long transcript takes the map-reduce path.
    let as_model: Arc<dyn ChatModel> = Arc::new(RealChat {
        port: server.port,
        key: server.key.clone(),
        id: "qwen3.5-2b-instruct-q4_k_m".into(),
        ctx: 4096,
        pieces: Mutex::new(0),
    });
    let summary = summarize(
        &req,
        &parts,
        Some(as_model),
        &CancelToken::new(),
        &mut |event| {
            if let Event::Status {
                done: Some(d),
                total: Some(t),
                ..
            } = event
            {
                progress.lock().unwrap().push((d, t));
            }
        },
    );
    eprintln!(
        "\n[summary] status {} · {:?} · progress {:?} · cited {:?} · badges {:?}\n  {}\n  {}",
        summary.status,
        summary_started.elapsed(),
        progress.lock().unwrap(),
        summary.cited,
        summary
            .badges
            .iter()
            .map(|b| b.kind.as_str())
            .collect::<Vec<_>>(),
        summary.label,
        summary.text.replace('\n', "\n  ")
    );
    assert_eq!(summary.status, "answered");
    assert_eq!(summary.kind, "summary");
    assert_eq!(summary.label, "AI summary from Qwen3.5-2B on this PC");
    assert!(
        progress.lock().unwrap().len() >= 2,
        "map steps report progress"
    );

    drop(server);
}
