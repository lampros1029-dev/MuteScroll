//! The answer pipeline with the real answer model, run by hand:
//!
//! ```text
//! cargo test -p msd-llm --test real_model -- --ignored --nocapture
//! ```
//!
//! Starts the pinned `llama-server.exe` from `D:\msd-dev-data\components` (or `MSD_COMPONENTS`)
//! with Qwen3.5-2B on `Vulkan0` (`MSD_REAL_DEVICE=none` for the CPU) through the runtime's own
//! supervisor and client (`msd_runtime::ManagedServer`, `LlamaChat`): the product's launch
//! flags, random port and key, the memory guard and the GPU → CPU fallback. It checks an English
//! answer, a Greek answer, Stop within 2 s after the first token, Stop before the first token
//! while the server reads a long prompt (the slot must free itself), and a whole-transcript
//! summary, and prints first-token latency and speed. The server stops when the test ends. Logs
//! go to `D:\msd-tmp\answers` (or `MSD_TEST_ROOT`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use msd_llm::answer::{answer, AnswerRequest, Event, Retrieval};
use msd_llm::summary::{summarize, SummaryRequest};
use msd_llm::{CancelToken, Profile};
use msd_runtime::chat::LlamaChat;
use msd_runtime::launch::{Device, ServerRole};
use msd_runtime::supervisor::{ManagedServer, ServerConfig};
use msd_types::api::{AnswerSource, ChatDone};
use msd_types::{ChatMessage, ChatModel, ChatRole, GenParams};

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

const MODEL_ID: &str = "qwen3.5-2b-instruct-q4_k_m";

fn server(exe: &Path, model: &Path, device: Device) -> Arc<ManagedServer> {
    // The GPU memory guard needs the DXGI adapter; the first discrete one is the card here.
    let gpu_name = device
        .is_gpu()
        .then(|| {
            msd_hw::probe::gpus()
                .into_iter()
                .find(|g| g.discrete)
                .map(|g| g.name)
        })
        .flatten();
    ManagedServer::new(ServerConfig {
        role: ServerRole::Chat,
        exe: exe.to_path_buf(),
        model: model.to_path_buf(),
        logs_dir: scratch().join("logs"),
        ctx: 8192,
        threads: std::thread::available_parallelism()
            .map(|n| (n.get() as u32 / 2).max(2))
            .unwrap_or(4),
        preferred: device,
        gpu_name,
        pooling: None,
        model_mb: std::fs::metadata(model)
            .map(|m| m.len() / (1024 * 1024))
            .unwrap_or(0),
        // Loading takes 5–60 s on this PC, longer while other builds use the memory.
        health_timeout: Duration::from_secs(300),
        background: false,
    })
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
    model: &Arc<LlamaChat>,
    question: &str,
    sources: Vec<AnswerSource>,
) -> (ChatDone, Option<Duration>, Duration) {
    let req = AnswerRequest::new(label, question, Profile::default());
    let started = Instant::now();
    let mut first: Option<Duration> = None;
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
    let t = model.last_timings();
    eprintln!(
        "\n[{label}] {question}\n  status {} · lang {} · first token {:?} (server {:?} ms) · total {:?} · prompt {:?} tokens at {:.0}/s · {:?} tokens at {:.1}/s · cited {:?} · badges {:?}\n  {}\n  {}",
        done.status,
        done.language,
        first,
        t.ttft_ms,
        total,
        t.prompt_tokens,
        t.prompt_per_second.unwrap_or(0.0),
        t.predicted_tokens,
        t.predicted_per_second.unwrap_or(0.0),
        done.cited,
        done.badges.iter().map(|b| format!("{}: {}", b.kind, b.detail)).collect::<Vec<_>>(),
        done.label,
        done.text.replace('\n', "\n  ")
    );
    (done, first, total)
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
    let device = if wanted == "none" {
        Device::Cpu
    } else {
        Device::Gpu(wanted.clone())
    };
    let started = Instant::now();
    let server = server(&exe, &model_file, device);
    // A GPU load that exits moves to the CPU once (supervisor); the memory guard may refuse.
    let ep = server.ensure_running().unwrap_or_else(|err| {
        panic!(
            "llama-server did not start: {err} (logs in {})",
            scratch().join("logs").display()
        )
    });
    eprintln!(
        "llama-server on {} ready in {:?} (asked for {wanted}; forced to the CPU: {}; guard {:?})",
        ep.device.arg(),
        started.elapsed(),
        server.forced_cpu(),
        server.last_guard()
    );
    let model = Arc::new(LlamaChat::new(Arc::clone(&server), MODEL_ID, 8192));

    // Warm-up (the first generation after a load compiles GPU pipelines; not measured).
    let warm = Instant::now();
    model.warm_up().expect("warm-up");
    eprintln!("warm-up in {:?}", warm.elapsed());

    let (en, en_first, en_total) = timed("en", &model, "What is the price per seat?", english());
    assert_eq!(en.status, "answered", "{en:?}");
    assert_eq!(en.language, "en");
    assert_eq!(en.label, "AI answer from Qwen3.5-2B on this PC");
    assert!(!en.cited.is_empty(), "the answer cites a source");
    assert!(en.text.contains("20"), "the price is copied as written");
    assert!(en_first.is_some());
    assert!(en_total > en_first.unwrap());
    let tokens = model.count_tokens("The price is 20 euros per seat for small teams.");
    eprintln!("  server tokenizer: {tokens} tokens for a 47-character English sentence");
    assert!(
        (5..=20).contains(&tokens),
        "counted by the server's /tokenize"
    );

    let (el, el_first, _) = timed("el", &model, "Πόσο κοστίζει κάθε θέση τον μήνα;", greek());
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
    // The answer returns before the runtime's worker has checked the slot; give it that time.
    std::thread::sleep(Duration::from_millis(2500));
    assert!(
        !model.last_timings().restarted_after_cancel,
        "the slot freed by itself after Stop"
    );
    let (after, after_first, _) = timed("after-stop", &model, "How long is the trial?", english());
    assert_eq!(after.status, "answered");
    assert!(
        after_first.unwrap() < Duration::from_secs(10),
        "the slot was freed by Stop"
    );

    // Stop before the first token: a long prompt the server is still reading when Stop comes.
    // About 6,000 tokens: several seconds of prompt reading on the GPU, inside the 8,192 context.
    let long: String = (0..130u32)
        .map(|i| {
            format!(
                "[{:02}:{:02}] Speaker {}: Part {i} of the planning meeting went through budget line {}, the studio schedule for week {} and archive item {}.\n",
                i / 4,
                (i % 4) * 15,
                i % 3 + 1,
                i * 7 + 3,
                i % 52 + 1,
                i * 13 + 100
            )
        })
        .collect();
    let prompt = format!("{long}\nQuestion: which budget line did part 117 cover?");
    let prompt_tokens = model.count_tokens(&prompt);
    assert!(
        (3000..7600).contains(&prompt_tokens),
        "{prompt_tokens} tokens"
    );
    let messages = [
        ChatMessage {
            role: ChatRole::System,
            content: "Answer from the transcript only.".into(),
        },
        ChatMessage {
            role: ChatRole::User,
            content: prompt,
        },
    ];
    // Stop 300 ms in, through the same streaming loop Ask uses (msd-llm `stream_cancellable`):
    // Ask must get control back within 2 s; the runtime meanwhile drops the request and checks
    // that llama-server frees the slot (it restarts the process if it does not).
    let stop_after = Duration::from_millis(300);
    let cancel = CancelToken::new();
    let stopper = cancel.clone();
    let pressed = Arc::new(Mutex::new(None::<Instant>));
    let pressed_at = Arc::clone(&pressed);
    std::thread::spawn(move || {
        std::thread::sleep(stop_after);
        *pressed_at.lock().unwrap() = Some(Instant::now());
        stopper.cancel();
    });
    let before = model.last_timings();
    let as_model: Arc<dyn ChatModel> = model.clone();
    let mut pieces = 0;
    let early = msd_llm::stream::stream_cancellable(
        as_model,
        messages.to_vec(),
        GenParams {
            max_tokens: 64,
            temperature: 0.0,
            stop: Vec::new(),
        },
        &cancel,
        &msd_llm::Limits::gpu(),
        &mut |event| {
            if let msd_llm::stream::StreamEvent::Delta(_) = event {
                pieces += 1;
            }
        },
    )
    .expect("the early Stop is not an error");
    let pressed = pressed.lock().unwrap().expect("Stop was pressed");
    let returned = pressed.elapsed();
    // The runtime's worker records its timings once the slot is confirmed free (or restarted).
    let wait_from = Instant::now();
    while model.last_timings().total_ms == before.total_ms
        && model.last_timings().ttft_ms == before.ttft_ms
        && wait_from.elapsed() < Duration::from_secs(40)
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    let slot_checked = pressed.elapsed();
    let t = model.last_timings();
    eprintln!(
        "\n[stop before the first token] prompt {prompt_tokens} tokens · Stop at {stop_after:?} · Ask got control back {returned:?} after Stop ({:?}) · text before Stop {pieces} pieces · runtime first token {:?} · slot confirmed {slot_checked:?} after Stop · freed by itself {}",
        early.reason,
        t.ttft_ms,
        !t.restarted_after_cancel
    );
    assert_eq!(early.reason, msd_llm::stream::StopReason::User);
    assert!(
        returned < Duration::from_secs(2),
        "Stop before the first token returned in {returned:?}"
    );
    if pieces == 0 && t.ttft_ms.is_none() {
        assert!(
            early.outcome.as_ref().is_none_or(|o| o.cancelled),
            "the runtime reports the cancel"
        );
        assert!(
            !t.restarted_after_cancel,
            "llama-server dropped the prompt and freed the slot by itself"
        );
    } else {
        eprintln!(
            "  (the prompt was read before Stop; this run measured a Stop after the first token)"
        );
    }
    let (again, again_first, _) = timed(
        "after-early-stop",
        &model,
        "How long is the trial?",
        english(),
    );
    assert_eq!(again.status, "answered");
    assert!(again_first.unwrap() < Duration::from_secs(10));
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
    // Budget as a 4096-token tier so the long transcript takes the map-reduce path (same
    // server; the pipeline only reads the context size from the model).
    let as_model: Arc<dyn ChatModel> =
        Arc::new(LlamaChat::new(Arc::clone(&server), MODEL_ID, 4096));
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

    server.stop();
    assert!(!server.is_running());
}
