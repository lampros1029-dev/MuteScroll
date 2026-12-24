//! Supervisor, embedder and chat client against the fake llama-server test double: spawn in the
//! Job Object, `/health` wait, bearer key, embeddings, SSE streaming, Stop within 2 s with the
//! `/slots` check, restart of a stuck slot, crash handling, GPU → CPU fallback on a lost device,
//! and the key never reaching the log file.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use msd_runtime::chat::LlamaChat;
use msd_runtime::embed::LlamaEmbedder;
use msd_runtime::launch::{Device, ServerRole};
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
    assert!(started.elapsed() < Duration::from_secs(6));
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
    // Backoff 1 s + 2 s, then the third CPU crash switches to search only.
    assert!(started.elapsed() < Duration::from_secs(15));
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
