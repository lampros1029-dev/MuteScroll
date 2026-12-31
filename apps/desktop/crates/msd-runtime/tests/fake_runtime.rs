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
use msd_runtime::rerank::{LlamaReranker, MIN_PASSAGES};
use msd_runtime::supervisor::{ManagedServer, ServerConfig, ServerStatus};
use msd_types::backend::{ChatMessage, ChatModel, ChatRole, Embedder, GenParams, Reranker};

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
fn a_search_does_not_wait_for_a_slow_pc_to_read_new_transcripts() {
    let dir = scratch("slowembed");
    let config = config(&dir, ServerRole::Embed, "slowembed.gguf", Device::Cpu);
    let server = ManagedServer::new(config);
    let embedder = Arc::new(LlamaEmbedder::new(Arc::clone(&server), "fake-embed-1", 8));
    let generation = server.ensure_running().unwrap().generation;
    let reader = {
        let embedder = Arc::clone(&embedder);
        std::thread::spawn(move || {
            let docs: Vec<String> = (0..24).map(|i| format!("passage {i}")).collect();
            embedder.embed_documents(&docs)
        })
    };
    std::thread::sleep(Duration::from_millis(1500));
    for i in 0..3 {
        let asked = Instant::now();
        let _ = embedder.embed_query(&format!("question {i}"));
        let waited = asked.elapsed();
        assert!(
            waited < Duration::from_secs(4),
            "a search waited {waited:?}"
        );
    }
    // A question worth waiting for gets its turn between two passages.
    assert!(embedder.embed_query_patiently("worth it").is_ok());
    assert_eq!(reader.join().unwrap().unwrap().len(), 24);
    // Giving up on a question is no reason to start the server again.
    assert_eq!(server.ensure_running().unwrap().generation, generation);
    assert!(embedder.embed_query("afterwards").is_ok());
    server.stop();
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

/// A chat server that needs about 1.9 GB and a ranking server that holds about 0.3 GB. The PC has
/// `with` MB free while the ranking model is in memory (or loading), 8 GB once it is gone.
fn chat_and_ranking(
    name: &str,
    model: &str,
    with: u64,
) -> (PathBuf, Arc<ManagedServer>, Arc<ManagedServer>) {
    let dir = scratch(name);
    let mut cfg = config(&dir, ServerRole::Rerank, model, Device::Cpu);
    cfg.model_mb = 157;
    let ranking = ManagedServer::new(cfg);
    ranking.set_ram_probe(Some(Arc::new(|| Some(8000))));
    let mut cfg = config(&dir, ServerRole::Chat, "chat.gguf", Device::Cpu);
    cfg.model_mb = 1200;
    let chat = ManagedServer::new(cfg);
    let seen = Arc::clone(&ranking);
    chat.set_ram_probe(Some(Arc::new(move || {
        let held = seen.is_running() || seen.loading();
        Some(if held { with } else { 8000 })
    })));
    let other = Arc::clone(&ranking);
    chat.set_make_room(Some(Arc::new(move |short_mb| other.give_way(short_mb))));
    (dir, chat, ranking)
}

#[test]
fn answers_take_the_memory_of_the_ranking_model_when_it_is_short() {
    let (_dir, chat, ranking) = chat_and_ranking("make-room", "rr.gguf", 1700);
    ranking.ensure_running().unwrap();
    chat.ensure_running().unwrap();
    assert_eq!(chat.last_guard(), Some(Guard::Ok));
    assert!(!ranking.is_running());
    // A search while the answer model loads does not bring it straight back.
    let err = ranking.ensure_running().unwrap_err();
    assert!(err.contains("Not enough free memory"), "{err}");
    chat.stop();
}

#[test]
fn answers_also_stop_a_ranking_model_that_is_still_loading() {
    // The fake answers /health with 503 ("loading the model") for 4 s.
    let (_dir, chat, ranking) = chat_and_ranking("make-room-loading", "lateready.gguf", 1700);
    assert!(ranking.ensure_running_until(&|| true).unwrap().is_none());
    assert!(ranking.loading() && !ranking.is_running());
    chat.ensure_running().unwrap();
    assert!(!ranking.loading() && !ranking.is_running());
    chat.stop();
}

#[test]
fn the_ranking_model_stays_when_stopping_it_would_not_be_enough() {
    let (dir, chat, ranking) = chat_and_ranking("no-room", "rr.gguf", 900);
    ranking.ensure_running().unwrap();
    let err = chat.ensure_running().unwrap_err();
    assert!(err.contains("Not enough free memory"), "{err}");
    let log = std::fs::read_to_string(dir.join("logs").join("runtime.log")).unwrap();
    assert!(
        log.contains("chat not loaded: needs 1900 MB of free memory, 900 MB free"),
        "{log}"
    );
    assert!(
        ranking.is_running(),
        "1 GB is missing and it holds a third of that"
    );
    ranking.stop();
}

// ---------------------------------------------------------------------------------------------
// Wave 3: Stop during a model load, host protection, CPU prompt batches, GPU incidents, the
// start check.
// ---------------------------------------------------------------------------------------------

#[test]
fn stop_during_a_model_load_returns_at_once_and_the_load_goes_on_for_the_next_question() {
    let dir = scratch("lateready");
    // The fake answers /health with 503 ("loading the model") for 4 s.
    let server = ManagedServer::new(config(
        &dir,
        ServerRole::Chat,
        "lateready.gguf",
        Device::Cpu,
    ));
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    let asked = Instant::now();
    let stop_at = asked + Duration::from_millis(300);
    let outcome = chat
        .stream_until(
            &ask("Budget?"),
            &GenParams::default(),
            &|| Instant::now() >= stop_at,
            &mut |_| true,
        )
        .unwrap();
    let back_after_stop = stop_at.elapsed();
    assert!(outcome.cancelled);
    assert!(outcome.text.is_empty());
    assert!(
        back_after_stop < Duration::from_millis(500),
        "Ask got control back {back_after_stop:?} after Stop"
    );
    // The load is still going (it started before Stop and the model is not ready yet).
    assert!(server.loading(), "the load keeps going");
    assert_eq!(server.status().0, ServerStatus::Starting);
    // The next question waits for that same load instead of starting another one.
    let again = chat
        .stream(&ask("Budget?"), &GenParams::default(), &mut |_| true)
        .unwrap();
    assert!(again.text.contains("42,500"), "{}", again.text);
    assert!(
        asked.elapsed() < Duration::from_secs(9),
        "one load, not two: {:?}",
        asked.elapsed()
    );
    assert_eq!(server.generation(), 1, "exactly one load");
    assert_eq!(starts_in_log(&dir).len(), 1, "{:?}", starts_in_log(&dir));
    assert!(!server.loading());
    server.stop();
}

#[test]
fn shutdown_during_a_model_load_ends_the_load() {
    let dir = scratch("lateready-stop");
    let server = ManagedServer::new(config(
        &dir,
        ServerRole::Chat,
        "lateready-2.gguf",
        Device::Cpu,
    ));
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    let stop_at = Instant::now() + Duration::from_millis(200);
    let outcome = chat
        .stream_until(
            &ask("Budget?"),
            &GenParams::default(),
            &|| Instant::now() >= stop_at,
            &mut |_| true,
        )
        .unwrap();
    assert!(outcome.cancelled);
    assert!(server.loading());
    // Shutdown (or Remove, or Move) while it loads: the load ends at once, nothing is left.
    let stopped = Instant::now();
    server.stop();
    while server.loading() {
        assert!(
            stopped.elapsed() < Duration::from_secs(2),
            "the load did not end"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!server.is_running());
    assert_eq!(server.pid(), None, "no process was kept");
    assert_eq!(server.status().0, ServerStatus::Stopped);
    // Not a crash: the next question loads normally.
    let again = chat
        .stream(&ask("Budget?"), &GenParams::default(), &mut |_| true)
        .unwrap();
    assert!(again.text.contains("42,500"));
    assert_eq!(server.generation(), 1);
    server.stop();
}

#[test]
fn background_servers_get_ecoqos_and_answers_keep_normal_priority() {
    use msd_runtime::host::Priority;
    let dir = scratch("qos");
    let embed = ManagedServer::new(config(
        &dir,
        ServerRole::Embed,
        "qos-embed.gguf",
        Device::Cpu,
    ));
    embed.ensure_running().unwrap();
    let (priority, eco) = embed.process_qos().unwrap();
    if cfg!(windows) {
        assert_eq!(priority, Some(Priority::BelowNormal));
        assert_eq!(eco, Some(true));
        // While the person types: idle; afterwards below-normal again.
        embed.set_background_priority(Priority::Idle);
        assert_eq!(embed.process_qos().unwrap().0, Some(Priority::Idle));
        embed.set_background_priority(Priority::BelowNormal);
        assert_eq!(embed.process_qos().unwrap().0, Some(Priority::BelowNormal));
    }
    embed.stop();

    let chat = ManagedServer::new(config(&dir, ServerRole::Chat, "qos-chat.gguf", Device::Cpu));
    chat.ensure_running().unwrap();
    if cfg!(windows) {
        assert_eq!(
            chat.process_qos().unwrap(),
            (Some(Priority::Normal), Some(false)),
            "in-app answers keep normal priority"
        );
        // Typing never lowers the answer engine.
        chat.set_background_priority(Priority::Idle);
        assert_eq!(chat.process_qos().unwrap().0, Some(Priority::Normal));
    }
    chat.stop();
}

#[test]
fn on_battery_a_starting_server_gets_half_the_threads_and_cpu_chat_reads_small_batches() {
    let dir = scratch("battery");
    let mut cfg = config(&dir, ServerRole::Chat, "battery.gguf", Device::Cpu);
    cfg.threads = 8;
    let server = ManagedServer::new(cfg);
    server.set_power_probe(Some(Arc::new(|| Some(false))));
    let ep = server.ensure_running().unwrap();
    assert_eq!(
        ep.batch,
        msd_runtime::launch::CPU_CHAT_BATCH,
        "the processor reads the prompt in small batches (256 tokens until its speed is known)"
    );
    server.stop();
    server.set_power_probe(Some(Arc::new(|| Some(true))));
    server.ensure_running().unwrap();
    server.stop();
    let starts = starts_in_log(&dir);
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert!(starts[0].contains(r#""-t", "4""#), "{}", starts[0]);
    assert!(starts[1].contains(r#""-t", "8""#), "{}", starts[1]);
    assert!(starts[0].contains(r#""-b", "256""#), "{}", starts[0]);

    // On a GPU the default batch stays (the fake GPU load works on "Vulkan0").
    let gpu = ManagedServer::new(config(
        &dir,
        ServerRole::Chat,
        "battery-gpu.gguf",
        Device::Gpu("Vulkan0".into()),
    ));
    let ep = gpu.ensure_running().unwrap();
    assert_eq!(ep.device, Device::Gpu("Vulkan0".into()));
    assert_eq!(ep.batch, 2048);
    gpu.stop();
}

#[test]
fn a_lost_gpu_is_recorded_as_a_local_incident() {
    let dir = scratch("incident");
    let server = ManagedServer::new(config(
        &dir,
        ServerRole::Chat,
        "lost-incident.gguf",
        Device::Gpu("Vulkan0".into()),
    ));
    server.ensure_running().unwrap();
    let logs = dir.join("logs");
    let deadline = Instant::now() + Duration::from_secs(10);
    let incidents = loop {
        let found = msd_runtime::host::read_incidents(&logs);
        if !found.is_empty() {
            break found;
        }
        assert!(Instant::now() < deadline, "no incident was recorded");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(incidents[0].cause, "device_lost");
    assert!(
        incidents[0].event_log_read,
        "the System log is readable without admin rights"
    );
    server.stop();
}

/// The fake server as `llama-server.exe` in a folder of its own, with a `--version` behaviour.
fn runtime_copy(name: &str, version: Option<&str>) -> PathBuf {
    let dir = scratch(name).join("runtime");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("llama-server.exe");
    std::fs::copy(fake_exe(), &exe).unwrap();
    if let Some(v) = version {
        std::fs::write(dir.join("fake-version"), v).unwrap();
    }
    exe
}

#[test]
fn the_start_check_maps_exit_codes_to_kinds() {
    use msd_components::pe::{in_system_dir, is_vc_runtime};
    use msd_runtime::models::{message_kind, start_check_message};
    use msd_runtime::startcheck::{check, StartCheck};
    let limit = Duration::from_secs(20);
    let kind = |c: &StartCheck| start_check_message(c).map(|m| message_kind(&m).to_string());

    let ok = check(&runtime_copy("sc-ok", None), limit, &in_system_dir);
    assert!(
        matches!(&ok, StartCheck::Ok(v) if v.contains("version")),
        "{ok:?}"
    );
    assert_eq!(kind(&ok), None);

    let dll = check(
        &runtime_copy("sc-dll", Some("exit:-1073741515")),
        limit,
        &in_system_dir,
    );
    assert!(matches!(dll, StartCheck::MissingDll(_)), "{dll:?}");
    assert_eq!(kind(&dll).as_deref(), Some("missing_dll"));

    let denied = check(
        &runtime_copy("sc-denied", Some("exit:-1073741790")),
        limit,
        &in_system_dir,
    );
    assert!(matches!(denied, StartCheck::Blocked(_)), "{denied:?}");
    assert_eq!(kind(&denied).as_deref(), Some("blocked"));

    let odd = check(
        &runtime_copy("sc-odd", Some("exit:3")),
        limit,
        &in_system_dir,
    );
    assert_eq!(odd, StartCheck::Failed(3));
    assert_eq!(kind(&odd).as_deref(), Some("start_failed"));

    // A busy PC that does not answer in time is not a failure.
    let slow = check(
        &runtime_copy("sc-slow", Some("hang")),
        Duration::from_millis(800),
        &in_system_dir,
    );
    assert!(slow.is_ok(), "{slow:?}");

    // This test binary links the VC++ runtime dynamically when the fake does: on a PC without
    // it the loader exits 0xC0000135, and the import check names the redistributable.
    let exe = runtime_copy("sc-vc", Some("exit:-1073741515"));
    let imports = msd_components::pe::read_imports(&exe).unwrap();
    if imports.imports.iter().any(|n| is_vc_runtime(n)) {
        let clean_pc = |n: &str| !is_vc_runtime(n) && in_system_dir(n);
        let vc = check(&exe, limit, &clean_pc);
        assert!(matches!(vc, StartCheck::MissingVcRuntime(_)), "{vc:?}");
        assert_eq!(kind(&vc).as_deref(), Some("missing_vc_runtime"));
    } else {
        eprintln!("the fake links the VC++ runtime statically: {imports:?}");
    }
    assert!(!check(&exe.with_file_name("missing.exe"), limit, &in_system_dir).is_ok());
}

fn passages(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|t| t.to_string()).collect()
}

/// Rerank calls the fake server has answered.
fn reranks(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("logs").join("llama-rerank.log"))
        .unwrap_or_default()
        .matches("fake: reranked")
        .count()
}

/// The same, once `count` calls are in the log: the line can land just after the answer.
fn reranks_reach(dir: &Path, count: usize) -> usize {
    let deadline = Instant::now() + Duration::from_secs(5);
    while reranks(dir) < count && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    reranks(dir)
}

#[test]
fn a_search_never_waits_for_the_reranker_to_load() {
    let dir = scratch("rerank");
    let server = ManagedServer::new(config(&dir, ServerRole::Rerank, "rr.gguf", Device::Cpu));
    let reranker = LlamaReranker::new(Arc::clone(&server), "fake-rerank-1");
    let texts = passages(&["the weather in May", "the price per seat is 20", "a price"]);

    // Not running: an error at once, and the load goes on by itself.
    let asked = Instant::now();
    assert!(reranker.rerank("price per seat", &texts).is_err());
    assert!(
        asked.elapsed() < Duration::from_millis(250),
        "{:?}",
        asked.elapsed()
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while !server.is_running() || server.status().0 != ServerStatus::Ready {
        assert!(Instant::now() < deadline, "{:?}", server.status());
        std::thread::sleep(Duration::from_millis(50));
    }

    // A search holding the library gets what is remembered, and nothing is asked for it.
    assert_eq!(
        reranker.ready_scores("price per seat", &texts).unwrap(),
        vec![None; 3]
    );
    assert_eq!(reranks(&dir), 0);

    // Scores come back in the order of the passages, whatever order the server answers in.
    let scores = reranker.rerank("price per seat", &texts).unwrap();
    assert_eq!(scores, vec![-1.0, 2.0, 0.0]);
    assert_eq!(reranks_reach(&dir, 1), 1);

    // The same question again is remembered, one new passage is the only one read.
    assert_eq!(reranker.rerank("price per seat", &texts).unwrap(), scores);
    assert_eq!(reranks_reach(&dir, 1), 1);
    let more = passages(&["the price per seat is 20", "price per month"]);
    assert_eq!(
        reranker.rerank("price per seat", &more).unwrap(),
        vec![2.0, 1.0]
    );
    let known = passages(&["a price", "never read"]);
    assert_eq!(
        reranker.ready_scores(" price per seat ", &known).unwrap(),
        vec![Some(0.0), None]
    );
    let log = std::fs::read_to_string(dir.join("logs").join("llama-rerank.log")).unwrap();
    assert!(log.contains("fake: reranked 1"), "{log}");
    assert!(reranker.max_passages() >= MIN_PASSAGES);
    server.stop();
}

#[test]
fn a_reranker_that_misses_the_deadline_rests() {
    let dir = scratch("rerank-slow");
    let server = ManagedServer::new(config(
        &dir,
        ServerRole::Rerank,
        "slowrerank.gguf",
        Device::Cpu,
    ));
    let reranker =
        LlamaReranker::with_deadline(Arc::clone(&server), "fake", Duration::from_millis(400));
    server.ensure_running().unwrap();
    let texts = passages(&["one", "two"]);
    let asked = Instant::now();
    assert!(reranker.rerank("one", &texts).is_err());
    assert!(
        asked.elapsed() < Duration::from_secs(3),
        "{:?}",
        asked.elapsed()
    );
    // The next search does not wait at all, and later ones read fewer passages.
    let asked = Instant::now();
    assert!(reranker
        .rerank("two", &texts)
        .unwrap_err()
        .contains("resting"));
    assert!(asked.elapsed() < Duration::from_millis(100));
    assert!(reranker.max_passages() < 20, "{}", reranker.max_passages());
    server.stop();
}

#[test]
fn the_reranker_stays_off_when_memory_is_short() {
    let dir = scratch("rerank-ram");
    let mut cfg = config(&dir, ServerRole::Rerank, "rr.gguf", Device::Cpu);
    cfg.model_mb = 157;
    let server = ManagedServer::new(cfg);
    server.set_ram_probe(Some(Arc::new(|| Some(500))));
    assert!(server.ensure_running().is_err());
    assert!(matches!(server.last_guard(), Some(Guard::RamLow { .. })));
    assert!(!server.is_running());
}

#[test]
fn a_question_ends_the_start_up_benchmark_and_waits_until_it_has_given_way() {
    let dir = scratch("bench-gives-way");
    // The benchmark's own load takes 4 s ("lateready").
    let bench_model = dir.join("models").join("lateready-bench.gguf");
    std::fs::write(&bench_model, b"GGUF fake").unwrap();
    let server = ManagedServer::new(config(&dir, ServerRole::Chat, "answers.gguf", Device::Cpu));
    let chat = Arc::new(LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096));
    chat.set_measuring(true);
    assert!(!chat.is_asked());

    let asking = Arc::clone(&chat);
    let question = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        asking.stream(&ask("Budget?"), &GenParams::default(), &mut |_| true)
    });
    let hw = msd_hw::probe();
    let choice = msd_hw::tier::TierChoice {
        tier: msd_hw::tier::Tier::T1,
        reason: String::new(),
        gpu: None,
    };
    let started = Instant::now();
    let file = msd_runtime::models::run_benchmark(
        &fake_exe(),
        &bench_model,
        &hw,
        &choice,
        &Device::Cpu,
        None,
        "Fake-2B",
        "fake",
        &dir.join("bench-logs"),
        None,
        None,
        &|| chat.is_asked(),
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the benchmark ended for the question: {:?}",
        started.elapsed()
    );
    assert_eq!(
        msd_runtime::models::bench_choice(&file),
        None,
        "nothing to store"
    );
    assert_eq!(
        server.generation(),
        0,
        "the question loads nothing meanwhile"
    );
    chat.set_measuring(false);
    let outcome = question.join().unwrap().unwrap();
    assert!(outcome.text.contains("42,500"), "{}", outcome.text);
    assert!(!chat.is_asked(), "answered");
    server.stop();
}

#[test]
fn a_question_during_the_benchmark_gets_the_model_that_is_already_loading() {
    let dir = scratch("bench-shares-the-model");
    // The model that answers takes 4 s to load ("lateready"), and the question comes meanwhile.
    let name = "lateready-answers.gguf";
    let server = ManagedServer::new(config(&dir, ServerRole::Chat, name, Device::Cpu));
    let chat = Arc::new(LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096));
    chat.set_measuring(true);
    let asking = Arc::clone(&chat);
    let question = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        asking.stream(&ask("Budget?"), &GenParams::default(), &mut |_| true)
    });
    let choice = msd_hw::tier::TierChoice {
        tier: msd_hw::tier::Tier::T1,
        reason: String::new(),
        gpu: None,
    };
    let file = msd_runtime::models::run_benchmark(
        &fake_exe(),
        &dir.join("models").join(name),
        &msd_hw::probe(),
        &choice,
        &Device::Cpu,
        None,
        "Fake-2B",
        "fake",
        &dir.join("bench-logs"),
        None,
        Some(chat.as_ref()),
        &|| chat.is_asked(),
    );
    assert_eq!(msd_runtime::models::bench_choice(&file), None);
    assert!(chat.is_warm(), "the load was finished for the question");
    chat.set_measuring(false);
    let outcome = question.join().unwrap().unwrap();
    assert!(outcome.text.contains("42,500"), "{}", outcome.text);
    assert_eq!(server.generation(), 1, "loaded once");
    server.stop();
}

#[test]
fn a_question_that_waits_for_the_benchmark_can_be_stopped() {
    let dir = scratch("bench-stop");
    let server = ManagedServer::new(config(&dir, ServerRole::Chat, "answers.gguf", Device::Cpu));
    let chat = LlamaChat::new(Arc::clone(&server), "Fake-2B", 4096);
    chat.set_measuring(true);
    let stop_at = Instant::now() + Duration::from_millis(300);
    let outcome = chat
        .stream_until(
            &ask("Budget?"),
            &GenParams::default(),
            &|| Instant::now() >= stop_at,
            &mut |_| true,
        )
        .unwrap();
    assert!(outcome.cancelled);
    assert!(stop_at.elapsed() < Duration::from_millis(600));
    assert_eq!(server.generation(), 0, "nothing was loaded");
}
