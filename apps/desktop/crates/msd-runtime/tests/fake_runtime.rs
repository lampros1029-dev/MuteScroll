//! Supervisor, embedder and chat client against the fake llama-server test double: spawn in the
//! Job Object, `/health` wait, bearer key, embeddings, SSE streaming, Stop within 2 s with the
//! `/slots` check, Stop before the first token (while the server reads the prompt), restart of a
//! stuck slot, crash handling, GPU → CPU fallback on a lost device and on a GPU load that exits,
//! the memory guard's state, and the key never reaching the log file.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use msd_runtime::chat::LlamaChat;
use msd_runtime::embed::LlamaEmbedder;
use msd_runtime::launch::{Device, ServerRole};
use msd_runtime::memory::Guard;
use msd_runtime::supervisor::{ManagedServer, ServerConfig, ServerStatus};
use msd_types::backend::{ChatMessage, ChatModel, ChatRole, Embedder, GenParams};

fn fake_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_msd-fake-llama-server"))
}

fn scratch(name: &str) -> PathBuf {
    let dir = msd_components::scratch_dir().join(format!("fake-rt-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    dir
}

fn config(dir: &Path, role: ServerRole, model: &str, device: Device) -> ServerConfig {
    let path = dir.join("models").join(model);
    std::fs::write(&path, b"GGUF fake").unwrap();
    ServerConfig {
        role,
        exe: fake_exe(),
        model: path,
        logs_dir: dir.join("logs"),
        ctx: 4096,
        threads: 2,
        preferred: device,
        gpu_name: None,
        pooling: Some("mean".into()),
        model_mb: 1,
        health_timeout: Duration::from_secs(10),
        background: role != ServerRole::Chat,
    }
}

fn ask(text: &str) -> Vec<ChatMessage> {
    vec![
        ChatMessage {
            role: ChatRole::System,
            content: "Answer from the sources.".into(),
        },
        ChatMessage {
            role: ChatRole::User,
            content: text.into(),
        },
    ]
}

#[test]
fn embedder_round_trip_and_key_redaction() {
    let dir = scratch("embed");
    let server = ManagedServer::new(config(&dir, ServerRole::Embed, "embed.gguf", Device::Cpu));
    let embedder = LlamaEmbedder::new(Arc::clone(&server), "fake-embed-1", 8);
    let docs: Vec<String> = ["first passage", "δεύτερο απόσπασμα", "third"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let vectors = embedder.embed_documents(&docs).unwrap();
    assert_eq!(vectors.len(), 3);
    assert!(vectors.iter().all(|v| v.len() == 8));
    let norm: f32 = vectors[0].iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-3);
    let q = embedder.embed_query("what was said").unwrap();
    assert_eq!(q.len(), 8);
    assert_ne!(q, vectors[0], "query prefix changes the input");
    assert_eq!(embedder.model_id(), "fake-embed-1");
    assert_eq!(server.status().0, ServerStatus::Ready);

    let log = std::fs::read_to_string(dir.join("logs").join("llama-embed.log")).unwrap();
    assert!(log.contains("key=<key>"), "{log}");
    assert!(log.contains("--api-key"));
    let key_like = log
        .split_whitespace()
        .any(|w| w.len() == 64 && w.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!key_like, "the api key leaked into the log");
    server.stop();
    assert!(!server.is_running());
}

#[test]
fn the_server_runs_in_its_own_folder_with_the_model_by_absolute_path() {
    // ggml loads backend DLLs from the working directory, so it must never be the models folder.
    let dir = scratch("cwd");
    let server = ManagedServer::new(config(&dir, ServerRole::Embed, "cwd.gguf", Device::Cpu));
    let embedder = LlamaEmbedder::new(Arc::clone(&server), "fake-embed-1", 8);
    embedder.embed_query("x").unwrap();
    server.stop();
    let log = std::fs::read_to_string(dir.join("logs").join("llama-embed.log")).unwrap();
    let line = log
        .lines()
        .find(|l| l.contains("fake: cwd="))
        .unwrap_or_else(|| panic!("{log}"));
    let exe_dir = fake_exe().parent().unwrap().to_path_buf();
    let cwd = line
        .split("cwd=")
        .nth(1)
        .and_then(|rest| rest.split(" model_arg=").next())
        .unwrap();
    assert_eq!(
        std::fs::canonicalize(cwd).unwrap(),
        std::fs::canonicalize(&exe_dir).unwrap(),
        "{line}"
    );
    let model_arg = line.split("model_arg=").nth(1).unwrap();
    assert!(Path::new(model_arg).is_absolute(), "{line}");
    assert!(model_arg.ends_with("cwd.gguf"), "{line}");
    assert!(!Path::new(cwd).starts_with(dir.join("models")));
    // The child inherits a quiet error mode: no "System Error" dialog for a missing DLL.
    #[cfg(windows)]
    {
        let mode: u32 = log
            .lines()
            .find_map(|l| l.split("fake: error_mode=").nth(1))
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or_else(|| panic!("{log}"));
        assert_eq!(
            mode & 0x3,
            0x3,
            "SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX: {mode}"
        );
    }
}

#[test]
fn chat_streams_and_counts_tokens() {
    let dir = scratch("chat");
    let server = ManagedServer::new(config(&dir, ServerRole::Chat, "chat.gguf", Device::Cpu));
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    assert!(!server.is_running(), "chat loads on the first question");
    assert_eq!(
        chat.count_tokens("one two three four five"),
        10,
        "estimate before load (23 chars / 2.5)"
    );
    let mut pieces = Vec::new();
    let outcome = chat
        .stream(
            &ask("What was the budget?"),
            &GenParams::default(),
            &mut |p| {
                pieces.push(p.to_string());
                true
            },
        )
        .unwrap();
    assert!(outcome.text.contains("42,500"), "{}", outcome.text);
    assert_eq!(pieces.concat(), outcome.text);
    assert!(!outcome.cancelled && !outcome.truncated);
    assert_eq!(outcome.completion_tokens, Some(pieces.len() as u32));
    let timings = chat.last_timings();
    assert!(timings.ttft_ms.is_some());
    assert_eq!(timings.predicted_per_second, Some(25.0));
    assert_eq!(
        chat.count_tokens("one two three four five"),
        5,
        "server tokenizer once loaded"
    );

    let greek = chat
        .stream(
            &ask("Τι είπε για τον προϋπολογισμό;"),
            &GenParams::default(),
            &mut |_| true,
        )
        .unwrap();
    assert!(greek.text.contains("42.500"));

    let short = chat
        .stream(
            &ask("Budget?"),
            &GenParams {
                max_tokens: 3,
                ..GenParams::default()
            },
            &mut |_| true,
        )
        .unwrap();
    assert!(short.truncated);
    assert!(chat.is_warm(), "this load already produced tokens");
    server.restart();
    assert!(
        !chat.is_warm(),
        "a fresh load gets the cold first-token limit again"
    );
    let again = chat
        .stream(&ask("Budget?"), &GenParams::default(), &mut |_| true)
        .unwrap();
    assert!(again.text.contains("42,500"));
    assert!(chat.is_warm());
    server.stop();
}

#[test]
fn stop_cancels_within_two_seconds_and_frees_the_slot() {
    let dir = scratch("cancel");
    let server = ManagedServer::new(config(&dir, ServerRole::Chat, "slow.gguf", Device::Cpu));
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    server.ensure_running().unwrap();
    let pid = server.pid();
    let mut n = 0;
    let mut stop_at = None;
    let outcome = chat
        .stream(&ask("Budget?"), &GenParams::default(), &mut |_| {
            n += 1;
            if n == 3 {
                stop_at = Some(Instant::now());
                false
            } else {
                true
            }
        })
        .unwrap();
    let stopped_in = stop_at.unwrap().elapsed();
    assert!(outcome.cancelled);
    assert!(stopped_in < Duration::from_secs(2), "{stopped_in:?}");
    assert!(!chat.last_timings().restarted_after_cancel);
    assert_eq!(server.pid(), pid, "a freed slot keeps the process");
    server.stop();
}

#[test]
fn a_stuck_slot_is_restarted() {
    let dir = scratch("stuck");
    let server = ManagedServer::new(config(
        &dir,
        ServerRole::Chat,
        "slow-stuck.gguf",
        Device::Cpu,
    ));
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    let mut n = 0;
    let started = Instant::now();
    let outcome = chat
        .stream(&ask("Budget?"), &GenParams::default(), &mut |_| {
            n += 1;
            n < 2
        })
        .unwrap();
    assert!(outcome.cancelled);
    assert!(chat.last_timings().restarted_after_cancel);
    // 2 s slot check plus two fake starts; the first starts of a freshly built fake server are
    // slow while other builds run, so the bound leaves room (it still rules out a hang).
    assert!(started.elapsed() < Duration::from_secs(12));
    assert!(!server.is_running(), "the stuck process was killed");
    // The next question starts a fresh process.
    let again = chat.stream(
        &ask("Budget?"),
        &GenParams {
            max_tokens: 2,
            ..GenParams::default()
        },
        &mut |_| true,
    );
    assert!(again.is_ok());
    server.stop();
}

#[test]
fn a_lost_gpu_falls_back_to_the_cpu() {
    let dir = scratch("lost");
    let server = ManagedServer::new(config(
        &dir,
        ServerRole::Chat,
        "lost.gguf",
        Device::Gpu("Vulkan0".into()),
    ));
    let ep = server.ensure_running().unwrap();
    assert_eq!(ep.device, Device::Cpu);
    assert!(server.forced_cpu());
    assert_eq!(server.status().1, Device::Cpu);
    server.stop();
}

#[test]
fn repeated_crashes_end_in_a_clear_error() {
    let dir = scratch("crash");
    let server = ManagedServer::new(config(&dir, ServerRole::Chat, "crash.gguf", Device::Cpu));
    let started = Instant::now();
    let err = server.ensure_running().unwrap_err();
    assert!(!err.is_empty());
    // Backoff 1 s + 2 s, then the third CPU crash switches to search only (with room for slow
    // first starts of a freshly built fake server).
    assert!(started.elapsed() < Duration::from_secs(25));
    assert_eq!(server.status().0, ServerStatus::SearchOnly);
    let again = server.ensure_running().unwrap_err();
    assert!(again.contains("Search"), "{again}");
}

#[test]
fn a_server_that_never_gets_healthy_times_out() {
    let dir = scratch("hang");
    let mut cfg = config(&dir, ServerRole::Embed, "hang.gguf", Device::Cpu);
    cfg.health_timeout = Duration::from_secs(1);
    let server = ManagedServer::new(cfg);
    assert!(server.ensure_running().is_err());
    assert!(!server.is_running());
}

#[test]
fn list_devices_parses_the_runtime_output() {
    let devices = msd_runtime::list_devices(&fake_exe());
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, "Vulkan0");
    assert_eq!(devices[0].free_mib, Some(5000));
}

/// Ask `/slots` of the running fake server whether its slot is still busy.
fn slot_busy(server: &ManagedServer) -> bool {
    let ep = server.ensure_running().unwrap();
    let req = msd_runtime::http::Request::get("/slots")
        .key(&ep.api_key)
        .timeout(Duration::from_secs(2));
    let mut resp = msd_runtime::http::send(ep.port, &req).unwrap();
    let value = resp.json(1 << 16).unwrap();
    value[0]["is_processing"].as_bool().unwrap()
}

/// Stop 300 ms into a 10 s prompt-processing phase: back within 2 s, the server dropped the
/// request (slot free, same process), and the next question answers at once.
fn stop_during_prompt_processing(model: &str) {
    let dir = scratch(model.trim_end_matches(".gguf"));
    let server = ManagedServer::new(config(&dir, ServerRole::Chat, model, Device::Cpu));
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    server.ensure_running().unwrap();
    let pid = server.pid();
    let started = Instant::now();
    let stop_at = started + Duration::from_millis(300);
    let mut pieces = 0;
    let outcome = chat
        .stream_until(
            &ask("Budget?"),
            &GenParams::default(),
            &|| Instant::now() >= stop_at,
            &mut |_| {
                pieces += 1;
                true
            },
        )
        .unwrap();
    let stopped_in = stop_at.elapsed();
    assert!(outcome.cancelled, "{model}");
    assert_eq!(pieces, 0, "no token before Stop");
    assert!(outcome.text.is_empty());
    assert!(
        stopped_in < Duration::from_secs(2),
        "{model}: {stopped_in:?}"
    );
    assert!(chat.last_timings().ttft_ms.is_none());
    assert!(
        !chat.last_timings().restarted_after_cancel,
        "{model}: the slot freed by itself"
    );
    assert_eq!(server.pid(), pid, "a freed slot keeps the process");
    assert!(!slot_busy(&server), "{model}: the slot is free");
    let log = std::fs::read_to_string(dir.join("logs").join("llama-chat.log")).unwrap();
    assert!(
        log.contains("client closed during prompt processing"),
        "{log}"
    );
    server.stop();
}

#[test]
fn stop_before_the_first_token_returns_within_two_seconds_and_frees_the_slot() {
    // Recent llama-server builds send the response head together with the first token.
    stop_during_prompt_processing("prefill.gguf");
    // Older builds send the head first and then read the prompt.
    stop_during_prompt_processing("prefill-headfirst.gguf");
}

#[test]
fn a_prompt_that_keeps_the_slot_after_stop_is_restarted() {
    let dir = scratch("prefill-stuck");
    let server = ManagedServer::new(config(
        &dir,
        ServerRole::Chat,
        "prefill-stuck.gguf",
        Device::Cpu,
    ));
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    server.ensure_running().unwrap();
    let stop_at = Instant::now() + Duration::from_millis(200);
    let outcome = chat
        .stream_until(
            &ask("Budget?"),
            &GenParams::default(),
            &|| Instant::now() >= stop_at,
            &mut |_| true,
        )
        .unwrap();
    let took = stop_at.elapsed();
    assert!(outcome.cancelled);
    assert!(chat.last_timings().restarted_after_cancel);
    assert!(took < Duration::from_secs(4), "{took:?}");
    assert!(!server.is_running(), "the stuck process was killed");
    server.stop();
}

#[test]
fn stop_while_waiting_for_the_running_answer_sends_nothing() {
    let dir = scratch("queued");
    let server = ManagedServer::new(config(&dir, ServerRole::Chat, "slow.gguf", Device::Cpu));
    let chat = Arc::new(LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096));
    server.ensure_running().unwrap();
    let first = Arc::clone(&chat);
    let running = std::thread::spawn(move || {
        let mut n = 0;
        first
            .stream(&ask("Budget?"), &GenParams::default(), &mut |_| {
                n += 1;
                n < 8
            })
            .unwrap()
    });
    std::thread::sleep(Duration::from_millis(400));
    let stop_at = Instant::now() + Duration::from_millis(200);
    let queued = chat
        .stream_until(
            &ask("Budget?"),
            &GenParams::default(),
            &|| Instant::now() >= stop_at,
            &mut |_| true,
        )
        .unwrap();
    assert!(queued.cancelled);
    assert!(queued.text.is_empty());
    assert!(
        stop_at.elapsed() < Duration::from_millis(500),
        "{:?}",
        stop_at.elapsed()
    );
    assert!(running.join().unwrap().cancelled);
    server.stop();
}

#[test]
fn stop_after_the_first_token_through_stream_until() {
    let dir = scratch("until-mid");
    let server = ManagedServer::new(config(&dir, ServerRole::Chat, "slow.gguf", Device::Cpu));
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    let seen = AtomicUsize::new(0);
    let mut stop_at = None;
    let outcome = chat
        .stream_until(
            &ask("Budget?"),
            &GenParams::default(),
            &|| seen.load(Ordering::SeqCst) >= 3,
            &mut |_| {
                if seen.fetch_add(1, Ordering::SeqCst) == 2 {
                    stop_at = Some(Instant::now());
                }
                true
            },
        )
        .unwrap();
    assert!(outcome.cancelled);
    assert!(stop_at.unwrap().elapsed() < Duration::from_secs(2));
    assert!(!chat.last_timings().restarted_after_cancel);
    assert!(chat.last_timings().ttft_ms.is_some());
    server.stop();
}

fn ram_probe(values: Vec<u64>) -> (msd_runtime::supervisor::RamProbe, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let probe: msd_runtime::supervisor::RamProbe = Arc::new(move || {
        let i = seen.fetch_add(1, Ordering::SeqCst);
        Some(values[i.min(values.len() - 1)])
    });
    (probe, calls)
}

fn starts_in_log(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("logs").join("llama-chat.log"))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.starts_with("---- start"))
        .map(str::to_string)
        .collect()
}

#[test]
fn a_gpu_load_that_exits_moves_to_the_cpu_once() {
    let dir = scratch("gpuexit");
    let mut cfg = config(
        &dir,
        ServerRole::Chat,
        "gpuexit.gguf",
        Device::Gpu("Vulkan0".into()),
    );
    cfg.model_mb = 1200;
    let server = ManagedServer::new(cfg);
    let (probe, _) = ram_probe(vec![8000]);
    server.set_ram_probe(Some(probe));
    let started = Instant::now();
    let ep = server.ensure_running().unwrap();
    // A hang would be the 10 s health limit per try, several times over; a busy PC (other
    // builds linking) makes each fake start slower, so the bound leaves room.
    assert!(started.elapsed() < Duration::from_secs(25), "no hang");
    assert_eq!(ep.device, Device::Cpu);
    assert!(server.forced_cpu());
    assert!(
        server.forced_cpu_remembered(),
        "RAM was fine, so the GPU itself failed"
    );
    let (status, device, message) = server.status();
    assert_eq!(status, ServerStatus::Ready);
    assert_eq!(device, Device::Cpu);
    assert_eq!(message, None, "nothing stale for the user");
    let starts = starts_in_log(&dir);
    assert_eq!(starts.len(), 2, "one GPU try, then the CPU: {starts:?}");
    assert!(starts[0].contains("on Vulkan0"), "{starts:?}");
    assert!(starts[1].contains("on none"), "{starts:?}");
    // The CPU switch sticks for this server: a benchmark result cannot move it back.
    server.set_preferred(Device::Gpu("Vulkan0".into()), None);
    assert_eq!(server.status().1, Device::Cpu);
    server.stop();
}

#[test]
fn a_gpu_load_that_exits_with_little_ram_gives_a_clear_low_memory_state() {
    let dir = scratch("gpuexit-lowram");
    let mut cfg = config(
        &dir,
        ServerRole::Chat,
        "gpuexit.gguf",
        Device::Gpu("Vulkan0".into()),
    );
    cfg.model_mb = 1200;
    cfg.ctx = 8192;
    let server = ManagedServer::new(cfg);
    // 1.4 GB free: enough for the GPU try (no adapter known, so the CPU rule is used, which
    // the first reading passes), then too little for a CPU load (about 2 GB needed).
    let (probe, _) = ram_probe(vec![8000, 1400]);
    server.set_ram_probe(Some(probe));
    let started = Instant::now();
    let err = server.ensure_running().unwrap_err();
    // A hang would be the 10 s health limit per try, several times over; a busy PC (other
    // builds linking) makes each fake start slower, so the bound leaves room.
    assert!(started.elapsed() < Duration::from_secs(25), "no hang");
    assert!(err.contains("Not enough free memory"), "{err}");
    let (status, device, message) = server.status();
    assert_eq!(status, ServerStatus::Failed);
    assert_eq!(status.key(), "failed");
    assert_eq!(device, Device::Cpu);
    assert_eq!(message.as_deref(), Some(err.as_str()));
    assert!(matches!(
        server.last_guard(),
        Some(Guard::RamLow {
            available_mb: 1400,
            ..
        })
    ));
    assert!(server.forced_cpu());
    assert!(
        !server.forced_cpu_remembered(),
        "a load that ran out of memory does not mark the GPU bad for the next start"
    );
    assert!(!server.is_running());
    assert_eq!(starts_in_log(&dir).len(), 1, "the CPU load was not tried");

    // Memory came back: the next question loads on the CPU (no second GPU try).
    let (probe, _) = ram_probe(vec![8000]);
    server.set_ram_probe(Some(probe));
    let ep = server.ensure_running().unwrap();
    assert_eq!(ep.device, Device::Cpu);
    let (status, _, message) = server.status();
    assert_eq!(status, ServerStatus::Ready);
    assert_eq!(message, None);
    assert_eq!(server.last_guard(), Some(Guard::Ok));
    let starts = starts_in_log(&dir);
    assert_eq!(starts.len(), 2);
    assert!(starts[1].contains("on none"));
    server.stop();
}

#[test]
fn the_memory_guard_refuses_before_starting_anything() {
    let dir = scratch("guard");
    let mut cfg = config(&dir, ServerRole::Chat, "chat.gguf", Device::Cpu);
    cfg.model_mb = 1200;
    let server = ManagedServer::new(cfg);
    let (probe, calls) = ram_probe(vec![900]);
    server.set_ram_probe(Some(probe));
    let started = Instant::now();
    let err = server.ensure_running().unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(err.contains("search keeps working"), "{err}");
    assert_eq!(server.status().0, ServerStatus::Failed);
    assert!(calls.load(Ordering::SeqCst) >= 1);
    assert!(starts_in_log(&dir).is_empty(), "nothing was started");
    assert!(!server.is_running());
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    let answer = chat.stream(&ask("Budget?"), &GenParams::default(), &mut |_| true);
    assert_eq!(answer.unwrap_err(), err, "Ask gets the same clear message");
}
