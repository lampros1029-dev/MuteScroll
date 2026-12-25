//! Stop before the first token on the processor, with the real answer model (run by hand, with
//! the GPU lock held, because it loads Qwen3.5-2B):
//!
//! ```text
//! cargo test -p msd-runtime --test real_cpu_stop -- --ignored --nocapture --test-threads 1
//! ```
//!
//! Forces the CPU, measures the prompt speed on a ~5,900-token prompt, then presses Stop 300 ms
//! into a fresh ~5,900-token prompt and checks that llama-server frees the slot by itself inside
//! the window the runtime computes from that measured speed (no restart, no reload). It does
//! this with llama-server's default 2,048-token logical batch and with the processor batch (CPU_CHAT_BATCH, 256 tokens) the
//! runtime now uses on the processor, and prints the timings. Logs go to
//! `D:\msd-tmp\wave3\RT-runtime-host` (or `MSD_TEST_ROOT`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use msd_runtime::chat::LlamaChat;
use msd_runtime::launch::{Device, ServerRole};
use msd_runtime::supervisor::{ManagedServer, ServerConfig};
use msd_types::backend::{ChatMessage, ChatModel, ChatRole, GenParams};

fn components() -> PathBuf {
    std::env::var_os("MSD_COMPONENTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-dev-data\components"))
}

fn scratch() -> PathBuf {
    let root = std::env::var_os("MSD_TEST_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-tmp\wave3\RT-runtime-host"));
    let _ = std::fs::create_dir_all(&root);
    root
}

/// About `lines` × 45 tokens of meeting transcript, with a run tag first so the prompt cache
/// never helps a later run.
fn transcript(tag: &str, lines: u32) -> String {
    let body: String = (0..lines)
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
    format!("Run {tag}.\n{body}\nQuestion: which budget line did part 117 cover?")
}

fn messages(prompt: String) -> Vec<ChatMessage> {
    vec![
        ChatMessage {
            role: ChatRole::System,
            content: "Answer from the transcript only.".into(),
        },
        ChatMessage {
            role: ChatRole::User,
            content: prompt,
        },
    ]
}

#[derive(Debug, serde::Serialize)]
struct Run {
    batch: u32,
    threads: u32,
    load_ms: u128,
    prompt_tokens: u32,
    prompt_tps: f64,
    one_batch_ms: f64,
    window_ms: u128,
    stop_after_ms: u128,
    stop_returned_ms: u128,
    slot_freed_by_itself: bool,
    restarted: bool,
    generation_before: u64,
    generation_after: u64,
    next_answer_first_token_ms: Option<u64>,
}

fn run(exe: &std::path::Path, model: &std::path::Path, batch: u32) -> Run {
    let threads = msd_hw::probe().chat_threads();
    let server = ManagedServer::new(ServerConfig {
        role: ServerRole::Chat,
        exe: exe.to_path_buf(),
        model: model.to_path_buf(),
        logs_dir: scratch().join("logs"),
        ctx: 8192,
        threads,
        preferred: Device::Cpu,
        gpu_name: None,
        pooling: None,
        model_mb: std::fs::metadata(model)
            .map(|m| m.len() / (1024 * 1024))
            .unwrap_or(0),
        health_timeout: Duration::from_secs(300),
        background: false,
    });
    server.set_batch_override(Some(batch));
    let chat = Arc::new(LlamaChat::new(Arc::clone(&server), "qwen3.5-2b", 8192));
    let loaded = Instant::now();
    let ep = server.ensure_running().expect("the model loads on the CPU");
    let load_ms = loaded.elapsed().as_millis();
    assert_eq!(ep.device, Device::Cpu);
    assert_eq!(ep.batch, batch);
    chat.warm_up().expect("warm-up");

    // Size the prompt to about 5,900 tokens with the server's own tokenizer.
    let mut lines = 130;
    let mut prompt = transcript("measure", lines);
    for _ in 0..4 {
        let n = chat.count_tokens(&prompt);
        if (5800..6000).contains(&n) {
            break;
        }
        lines = (f64::from(lines) * 5900.0 / f64::from(n.max(1))).round() as u32;
        prompt = transcript("measure", lines);
    }
    let prompt_tokens = chat.count_tokens(&prompt);
    eprintln!("[batch {batch}] prompt {prompt_tokens} tokens ({lines} lines), {threads} threads");

    // The prompt speed on this CPU: one full read of the prompt, one token out.
    let params = GenParams {
        max_tokens: 1,
        temperature: 0.0,
        stop: Vec::new(),
    };
    let (_, t) = chat
        .stream_measured(&messages(prompt.clone()), &params, &mut |_| true)
        .expect("the long prompt is read");
    let prompt_tps = t
        .prompt_per_second
        .expect("llama-server reports the prompt speed");
    let one_batch_ms = f64::from(batch) / prompt_tps * 1000.0;
    eprintln!(
        "[batch {batch}] prompt speed {prompt_tps:.1} tokens/s, one batch {one_batch_ms:.0} ms, total {} ms",
        t.total_ms
    );
    assert_eq!(
        chat.prompt_speed(&Device::Cpu),
        prompt_tps,
        "the runtime keeps the measured CPU speed"
    );

    // Stop 300 ms into a fresh prompt (a new tag: nothing comes from the prompt cache).
    let fresh = messages(transcript("stop", lines));
    let ep = server.ensure_running().unwrap();
    let window = chat.stop_window(&ep, &fresh);
    let generation_before = server.generation();
    let stop_after = Duration::from_millis(300);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let pressed = Arc::new(std::sync::Mutex::new(None::<Instant>));
    let pressed_at = Arc::clone(&pressed);
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(stop_after);
        *pressed_at.lock().unwrap() = Some(Instant::now());
        flag.store(true, Ordering::SeqCst);
    });
    let mut pieces = 0;
    let (outcome, timings) = chat
        .stream_measured_until(
            &fresh,
            &GenParams {
                max_tokens: 64,
                temperature: 0.0,
                stop: Vec::new(),
            },
            &|| stop.load(Ordering::SeqCst),
            &mut |_| {
                pieces += 1;
                true
            },
        )
        .expect("a Stop is not an error");
    stopper.join().unwrap();
    let pressed = pressed.lock().unwrap().expect("Stop was pressed");
    // stream_measured_until returns once the slot is confirmed free (or the server restarted).
    let stop_returned = pressed.elapsed();
    assert!(outcome.cancelled, "{outcome:?}");
    assert_eq!(pieces, 0, "Stop came before the first token");
    let generation_after_stop = server.generation();

    // The next question runs on the same load.
    let (_, next) = chat
        .stream_measured(
            &messages("Say OK.".into()),
            &GenParams {
                max_tokens: 4,
                temperature: 0.0,
                stop: Vec::new(),
            },
            &mut |_| true,
        )
        .expect("the next question");
    let run = Run {
        batch,
        threads,
        load_ms,
        prompt_tokens,
        prompt_tps,
        one_batch_ms,
        window_ms: window.as_millis(),
        stop_after_ms: stop_after.as_millis(),
        stop_returned_ms: stop_returned.as_millis(),
        slot_freed_by_itself: !timings.restarted_after_cancel,
        restarted: timings.restarted_after_cancel,
        generation_before,
        generation_after: generation_after_stop.max(server.generation()),
        next_answer_first_token_ms: next.ttft_ms,
    };
    eprintln!("[batch {batch}] {}", serde_json::to_string(&run).unwrap());
    server.stop();
    run
}

#[test]
#[ignore = "needs the downloaded runtime and answer model, and the GPU lock"]
fn stop_before_the_first_token_on_the_cpu_frees_the_slot_without_a_restart() {
    let dir = components().join("runtime").join("llama-b13465");
    let exe = dir.join("llama-server.exe");
    let model = components().join("models").join("Qwen3.5-2B-Q4_K_M.gguf");
    if !exe.is_file() || !model.is_file() {
        eprintln!("skipped: the runtime or the answer model is not on this PC");
        return;
    }
    let runs: Vec<Run> = [msd_runtime::launch::CPU_CHAT_BATCH, 2048]
        .iter()
        .map(|&batch| run(&exe, &model, batch))
        .collect();
    let report = scratch().join("real-cpu-stop.json");
    std::fs::write(&report, serde_json::to_string_pretty(&runs).unwrap()).unwrap();
    eprintln!("report: {}", report.display());
    for r in &runs {
        assert!(
            r.one_batch_ms < 30_000.0,
            "one {}-token batch takes {:.0} ms on this CPU (over the 30 s cap)",
            r.batch,
            r.one_batch_ms
        );
    }
    // The runtime's processor batch: Stop frees the slot by itself inside the computed window.
    let cpu = &runs[0];
    assert_eq!(cpu.batch, msd_runtime::launch::CPU_CHAT_BATCH);
    assert!(cpu.slot_freed_by_itself && !cpu.restarted, "{cpu:?}");
    assert_eq!(cpu.generation_before, cpu.generation_after, "no reload");
    assert!(
        (cpu.stop_returned_ms as f64) < cpu.window_ms as f64 + 500.0,
        "{cpu:?}"
    );
    // R3-N6: the plan's cancel target is 2 s; the batch sized from the measured speed reads one
    // batch in 1.5 s or less.
    assert!(
        cpu.stop_returned_ms <= 2_000,
        "Stop returned after {} ms",
        cpu.stop_returned_ms
    );
    let sized = msd_runtime::launch::cpu_chat_batch_for(cpu.prompt_tps);
    eprintln!("batch sized for {:.0} tokens/s: {sized}", cpu.prompt_tps);
    assert!(
        sized == 128 || f64::from(sized) / cpu.prompt_tps <= 1.5,
        "{sized}"
    );
}
