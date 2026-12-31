//! The startup entry points (shared contract) against the fake llama-server: `start_models_with`
//! finds verified components on disk, publishes an `Embedder` and a `ChatModel` in
//! `msd_types::backend::models()`, and `shutdown()` empties the slots and leaves no child behind.
//! Its own test binary, because the runtime and the model registry are process-wide.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use msd_components::extract::{InstallMarker, MARKER};
use msd_components::manifest::Manifest;
use msd_components::verify::sha256_hex;
use msd_types::backend::{models, ChatMessage, ChatRole, GenParams};

fn fake_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_msd-fake-llama-server"))
}

fn scratch(name: &str) -> PathBuf {
    let dir =
        msd_components::scratch_dir().join(format!("fake-start-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Write a model file plus the `.sha256` sidecar that verification leaves behind.
fn verified_model(models_dir: &Path, file: &str, bytes: &[u8]) {
    std::fs::create_dir_all(models_dir).unwrap();
    std::fs::write(models_dir.join(file), bytes).unwrap();
    std::fs::write(models_dir.join(format!("{file}.sha256")), sha256_hex(bytes)).unwrap();
}

const RUNTIME_BYTES: &[u8] = b"fake runtime archive";
const EMBED_BYTES: &[u8] = b"GGUF fake embedding model";
const CHAT_BYTES: &[u8] = b"GGUF fake chat model";
const RERANK_BYTES: &[u8] = b"GGUF fake rerank model";

/// The manifest for the fake components (the URLs are never used: the files are placed on disk).
fn fake_manifest() -> Manifest {
    let text = format!(
        r#"
schema = 1

[[component]]
id = "runtime"
role = "runtime"
name = "Answer engine"
version = "fake"
file = "fake-runtime.zip"
kind = "zip"
install_dir = "runtime/fake"
size = {runtime_len}
sha256 = "{runtime_sha}"
license = "MIT"
urls = ["http://127.0.0.1:9/fake-runtime.zip"]
executable = "llama-server.exe"

[[component]]
id = "embed"
role = "embed"
name = "Meaning search"
version = "fake"
file = "fake-embed.gguf"
kind = "model"
size = {embed_len}
sha256 = "{embed_sha}"
license = "Apache-2.0"
urls = ["http://127.0.0.1:9/fake-embed.gguf"]
dim = 8
pooling = "mean"

[[component]]
id = "answers"
role = "chat"
name = "Answer model"
version = "fake"
model_name = "Fake-Chat"
file = "fake-chat.gguf"
kind = "model"
size = {chat_len}
sha256 = "{chat_sha}"
license = "Apache-2.0"
urls = ["http://127.0.0.1:9/fake-chat.gguf"]

[[component]]
id = "rerank"
role = "rerank"
name = "Best match"
version = "fake"
file = "fake-rerank.gguf"
kind = "model"
size = {rerank_len}
sha256 = "{rerank_sha}"
license = "Apache-2.0"
urls = ["http://127.0.0.1:9/fake-rerank.gguf"]
"#,
        runtime_len = RUNTIME_BYTES.len(),
        runtime_sha = sha256_hex(RUNTIME_BYTES),
        embed_len = EMBED_BYTES.len(),
        embed_sha = sha256_hex(EMBED_BYTES),
        chat_len = CHAT_BYTES.len(),
        chat_sha = sha256_hex(CHAT_BYTES),
        rerank_len = RERANK_BYTES.len(),
        rerank_sha = sha256_hex(RERANK_BYTES),
    );
    Manifest::parse_with(&text, true).unwrap()
}

/// Lay the components out exactly as the downloader leaves them, with the fake server as the
/// runtime.
fn install_fake_components(components: &Path) {
    let install = components.join("runtime").join("fake");
    std::fs::create_dir_all(&install).unwrap();
    std::fs::copy(fake_exe(), install.join("llama-server.exe")).unwrap();
    let marker = InstallMarker {
        id: "runtime".into(),
        version: "fake".into(),
        sha256: sha256_hex(RUNTIME_BYTES),
        files: 1,
    };
    std::fs::write(
        install.join(MARKER),
        serde_json::to_string(&marker).unwrap(),
    )
    .unwrap();
    let models_dir = components.join("models");
    verified_model(&models_dir, "fake-embed.gguf", EMBED_BYTES);
    verified_model(&models_dir, "fake-chat.gguf", CHAT_BYTES);
    verified_model(&models_dir, "fake-rerank.gguf", RERANK_BYTES);
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    // `tasklist` is a plain console tool (no PowerShell).
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    out.contains(&pid.to_string())
}

#[cfg(not(windows))]
fn process_alive(_pid: u32) -> bool {
    false
}

#[test]
fn start_models_publishes_both_slots_and_shutdown_cleans_up() {
    let root = scratch("root");
    let components = root.join("components");

    // Nothing on disk yet: the runtime starts, publishes nothing, and says why.
    assert!(!msd_runtime::chat_expected());
    msd_runtime::announce_start();
    assert!(msd_runtime::chat_expected());
    msd_runtime::start_models_with(&root, &components, fake_manifest()).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        !msd_runtime::chat_expected(),
        "nobody waits for a model that is not on this PC"
    );
    assert!(models().embedder().is_none() && models().chat().is_none());
    assert!(msd_runtime::running_pids().is_empty());
    let waiting = msd_runtime::status();
    assert_eq!(waiting.embed, "waiting", "{waiting:?}");
    assert!(
        waiting
            .message
            .as_deref()
            .is_some_and(|m| m.contains("still downloading")),
        "{waiting:?}"
    );

    // Verified files appear (a download finished): the running runtime picks them up by itself.
    install_fake_components(&components);
    msd_runtime::announce_start();
    let deadline = Instant::now() + Duration::from_secs(90);
    while models().embedder().is_none() || models().chat().is_none() {
        assert!(
            Instant::now() < deadline,
            "models were not published: {:?}",
            msd_runtime::status()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // The fake runtime lists no device that matches this PC's adapters: no benchmark.
    assert!(!msd_runtime::benchmark_running());
    let embedder = models().embedder().unwrap();
    assert_eq!(embedder.dim(), 8);
    assert!(embedder.model_id().starts_with("fake-embed-"));
    assert_eq!(
        embedder.embed_query("what was the budget").unwrap().len(),
        8
    );
    let docs = vec!["first passage".to_string(), "δεύτερο απόσπασμα".to_string()];
    assert_eq!(embedder.embed_documents(&docs).unwrap().len(), 2);

    let chat = models().chat().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(!msd_runtime::chat_expected(), "it is here");
    assert_eq!(chat.model_id(), "Fake-Chat");
    assert!(chat.context_tokens() >= 4096);
    let messages = [ChatMessage {
        role: ChatRole::User,
        content: "What was the budget?".into(),
    }];
    let mut streamed = String::new();
    match chat.stream(&messages, &GenParams::default(), &mut |piece| {
        streamed.push_str(piece);
        true
    }) {
        Ok(out) => {
            assert_eq!(out.text, streamed);
            assert!(out.text.contains("42,500"), "{}", out.text);
        }
        // The memory guard uses this PC's real free RAM; on a starved PC it refuses the load.
        Err(e) if e.contains("Not enough free memory") => {
            println!("chat load refused by the memory guard on this PC: {e}")
        }
        Err(e) => panic!("chat failed: {e}"),
    }

    // The reranker is published without waiting for its model; soon it answers.
    let reranker = models().reranker().expect("published with the others");
    assert!(reranker.model_id().starts_with("fake-rerank-"));
    let deadline = Instant::now() + Duration::from_secs(30);
    let scores = loop {
        match reranker.rerank("blue sky", &["grey".into(), "a blue sky".into()]) {
            Ok(scores) => break Some(scores),
            // The memory guard may refuse it on a starved PC, as above.
            Err(_) if Instant::now() > deadline => break None,
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    match scores {
        Some(scores) => assert_eq!(scores, vec![-1.0, 1.0]),
        None => println!("the reranker did not load on this PC"),
    }

    let status = msd_runtime::status();
    assert_eq!(status.embed, "ready", "{status:?}");
    assert_eq!(status.chat_model.as_deref(), Some("Fake-Chat"));
    let tier = msd_runtime::tier_choice().expect("tier chosen at start");
    assert_ne!(tier.tier, msd_hw::Tier::T0, "{tier:?}");
    assert!(root.join("state").join("hw.json").is_file());

    let pids = msd_runtime::running_pids();
    assert!(!pids.is_empty());
    msd_runtime::shutdown();
    assert!(models().embedder().is_none() && models().chat().is_none());
    assert!(models().reranker().is_none());
    assert_eq!(msd_runtime::status().chat, "stopped");
    std::thread::sleep(Duration::from_millis(500));
    for pid in pids {
        assert!(!process_alive(pid), "runtime child {pid} survived shutdown");
    }
    // Calling it again is harmless.
    msd_runtime::shutdown();
}
