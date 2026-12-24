//! Ignored integration test with the real downloaded files (run it yourself):
//!
//!   $env:MSD_DATA_ROOT = "D:\msd-dev-data"
//!   cargo test -p msd-runtime --test real_models -- --ignored --nocapture --test-threads 1
//!
//! Starts the embed and chat servers from `<data root>\components`, embeds three texts, streams a
//! short answer in Greek and in English on the chat device the tier picks (and on the CPU when
//! memory allows), records first-token latency and tokens per second, then goes through
//! `start_models` / `shutdown` and checks that no runtime process is left.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use msd_components::manager::quick_ready;
use msd_components::manifest::{Layout, Manifest, Role};
use msd_runtime::chat::LlamaChat;
use msd_runtime::embed::LlamaEmbedder;
use msd_runtime::launch::{Device, ServerRole};
use msd_runtime::supervisor::{ManagedServer, ServerConfig};
use msd_types::backend::{models, ChatMessage, ChatRole, Embedder, GenParams};
use msd_types::paths;

struct Files {
    root: PathBuf,
    exe: PathBuf,
    embed: PathBuf,
    chat: PathBuf,
    chat_mb: u64,
}

fn files() -> Option<Files> {
    let root = std::env::var_os(paths::DATA_ROOT_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-dev-data"));
    let layout = Layout::new(paths::components_dir_in(&root, None));
    let m = Manifest::compiled();
    let rt = m.by_role(Role::Runtime)?;
    let e = m.by_role(Role::Embed)?;
    let c = m.by_role(Role::Chat)?;
    if ![rt, e, c].iter().all(|x| quick_ready(x, &layout)) {
        eprintln!(
            "components are not downloaded under {}; skipping",
            layout.root.display()
        );
        return None;
    }
    Some(Files {
        exe: layout.executable(rt)?,
        embed: layout.file_path(e),
        chat: layout.file_path(c),
        chat_mb: c.size / (1024 * 1024),
        root,
    })
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn messages(question: &str, lang: &str) -> Vec<ChatMessage> {
    let sources = "[1] «Studio planning» · [03:10]–[03:42] · Speaker 1 · en\n\
        The budget for the new studio is 42,500 euros and the move happens in March.\n\
        [2] «Studio planning» · [05:02]–[05:30] · Speaker 2 · en\n\
        Tuesday and Thursday sessions stay; a Saturday session is added for the Greek podcast.";
    vec![
        ChatMessage {
            role: ChatRole::System,
            content: format!(
                "You answer questions using only the numbered sources below. After each sentence that uses a source, cite it as [n]. Copy numbers exactly as written. Answer in {lang}. Keep it to about 2 sentences."
            ),
        },
        ChatMessage {
            role: ChatRole::User,
            content: format!("<sources>\n{sources}\n</sources>\nQuestion: {question}"),
        },
    ]
}

#[derive(Debug, serde::Serialize)]
struct Run {
    device: String,
    language: String,
    ttft_ms: Option<u64>,
    total_ms: u64,
    prompt_tokens_per_s: Option<f64>,
    gen_tokens_per_s: Option<f64>,
    completion_tokens: Option<u32>,
    text: String,
}

fn ask(chat: &LlamaChat, device: &str, lang: &str, question: &str) -> Run {
    let params = GenParams {
        max_tokens: 96,
        temperature: 0.2,
        stop: Vec::new(),
    };
    let (outcome, t) = chat
        .stream_measured(&messages(question, lang), &params, &mut |_| true)
        .expect("answer streams");
    Run {
        device: device.into(),
        language: lang.into(),
        ttft_ms: t.ttft_ms,
        total_ms: t.total_ms,
        prompt_tokens_per_s: t.prompt_per_second,
        gen_tokens_per_s: t.predicted_per_second,
        completion_tokens: outcome.completion_tokens,
        text: outcome.text,
    }
}

#[test]
#[ignore = "needs the downloaded runtime and models (about 1.6 GB)"]
fn real_embed_and_chat_on_this_pc() {
    let Some(f) = files() else { return };
    let hw = msd_hw::probe();
    let logs = msd_components::scratch_dir().join("real-models-logs");
    let mut report = serde_json::json!({
        "cpu": hw.cpu_name,
        "physical_cores": hw.physical_cores,
        "ram_total_mb": hw.ram_total_mb,
        "ram_available_mb": hw.ram_available_mb,
        "gpus": hw.gpus,
    });

    // --- Embeddings (CPU, resident).
    let embed_server = ManagedServer::new(ServerConfig {
        role: ServerRole::Embed,
        exe: f.exe.clone(),
        model: f.embed.clone(),
        logs_dir: logs.clone(),
        ctx: 2048,
        threads: hw.embed_threads(),
        preferred: Device::Cpu,
        gpu_name: None,
        pooling: Some("mean".into()),
        model_mb: 296,
        health_timeout: Duration::from_secs(120),
        background: true,
    });
    let t0 = Instant::now();
    embed_server.ensure_running().expect("embed server starts");
    let embed_start_ms = t0.elapsed().as_millis();
    let embedder = LlamaEmbedder::new(Arc::clone(&embed_server), "embeddinggemma-2-Q8_0", 768);
    let docs = vec![
        "The budget for the new studio is 42,500 euros and the move happens in March.".to_string(),
        "Ο προϋπολογισμός για το νέο στούντιο είναι 42.500 ευρώ και η μετακόμιση γίνεται τον Μάρτιο.".to_string(),
        "Tuesday and Thursday recording sessions stay the same.".to_string(),
    ];
    let t1 = Instant::now();
    let vectors = embedder.embed_documents(&docs).expect("embeddings");
    let embed_ms = t1.elapsed().as_millis();
    assert_eq!(vectors.len(), 3);
    assert!(vectors.iter().all(|v| v.len() == 768));
    for v in &vectors {
        let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 0.01, "norm {norm}");
    }
    let q = embedder
        .embed_query("How much does the studio cost?")
        .expect("query");
    let (s_en, s_el, s_other) = (
        cosine(&q, &vectors[0]),
        cosine(&q, &vectors[1]),
        cosine(&q, &vectors[2]),
    );
    assert!(s_en > s_other && s_el > s_other, "{s_en} {s_el} {s_other}");
    report["embed"] = serde_json::json!({
        "start_ms": embed_start_ms,
        "three_texts_ms": embed_ms,
        "dim": 768,
        "cos_query_en": s_en, "cos_query_el": s_el, "cos_query_unrelated": s_other,
    });
    embed_server.stop();

    // --- Chat on the mapped GPU, then on the CPU when memory allows.
    let devices = msd_runtime::list_devices(&f.exe);
    let gpu = hw
        .gpus
        .iter()
        .find(|g| g.discrete)
        .and_then(|g| msd_hw::map_adapter(g, &devices).map(|d| (g.name.clone(), d.id.clone())));
    report["runtime_devices"] =
        serde_json::json!(devices.iter().map(|d| &d.id).collect::<Vec<_>>());
    let mut runs = Vec::new();
    let mut targets = Vec::new();
    if let Some((name, id)) = &gpu {
        targets.push((Device::Gpu(id.clone()), Some(name.clone())));
    }
    targets.push((Device::Cpu, None));
    for (device, gpu_name) in targets {
        let server = ManagedServer::new(ServerConfig {
            role: ServerRole::Chat,
            exe: f.exe.clone(),
            model: f.chat.clone(),
            logs_dir: logs.clone(),
            ctx: 8192,
            threads: hw.chat_threads(),
            preferred: device.clone(),
            gpu_name,
            pooling: None,
            model_mb: f.chat_mb,
            health_timeout: Duration::from_secs(300),
            background: false,
        });
        let t = Instant::now();
        match server.ensure_running() {
            Ok(ep) if ep.device == device => {
                let load_ms = t.elapsed().as_millis();
                let chat = LlamaChat::new(Arc::clone(&server), "Qwen3.5-2B", 8192);
                let label = device.label().to_string();
                // First question right after the load (cold: GPU pipelines compile), then warm runs.
                let cold = ask(&chat, &label, "English", "When is the move?");
                let en = ask(
                    &chat,
                    &label,
                    "English",
                    "How much is the studio budget, and when is the move?",
                );
                let el = ask(
                    &chat,
                    &label,
                    "Greek",
                    "Πόσος είναι ο προϋπολογισμός του στούντιο;",
                );
                assert!(!en.text.trim().is_empty() && !el.text.trim().is_empty());
                assert!(
                    en.text.contains("42,500") || en.text.contains("42.500"),
                    "{}",
                    en.text
                );
                assert!(
                    el.text
                        .chars()
                        .any(|c| ('\u{0370}'..='\u{03ff}').contains(&c)),
                    "{}",
                    el.text
                );
                println!(
                    "[{label}] load {load_ms} ms\nCOLD: {:?}\nEN: {:?}\nEL: {:?}",
                    cold, en, el
                );
                runs.push(serde_json::json!({"device": label, "load_ms": load_ms, "cold_first_question": cold, "runs": [en, el]}));
            }
            Ok(ep) => {
                println!(
                    "{device:?} was moved to {:?} by the memory guard; not measured",
                    ep.device
                );
            }
            Err(e) => {
                println!("{device:?} not measured: {e}");
                runs.push(serde_json::json!({"device": device.label(), "skipped": e}));
            }
        }
        server.stop();
    }
    assert!(
        runs.iter().any(|r| r.get("runs").is_some()),
        "no chat device could be measured"
    );
    report["chat"] = serde_json::json!(runs);

    // --- The real entry points: start_models publishes both, shutdown leaves nothing behind.
    // A stored benchmark would skip the GPU/CPU benchmark; remove it so this run measures it.
    let _ = std::fs::remove_file(f.root.join("state").join("bench.json"));
    msd_runtime::start_models(&f.root).expect("start_models");
    let deadline = Instant::now() + Duration::from_secs(240);
    while models().embedder().is_none() || models().chat().is_none() {
        assert!(
            Instant::now() < deadline,
            "models were not published: {:?}",
            msd_runtime::status()
        );
        std::thread::sleep(Duration::from_millis(250));
    }
    // On a GPU tier the first start also benchmarks GPU against CPU (state\bench.json; not
    // written when neither device could be measured).
    let bench_started = Instant::now();
    let bench_deadline = bench_started + Duration::from_secs(900);
    while msd_runtime::benchmark_running() {
        assert!(Instant::now() < bench_deadline, "benchmark did not finish");
        std::thread::sleep(Duration::from_millis(500));
    }
    report["benchmark_ms"] = serde_json::json!(bench_started.elapsed().as_millis());
    report["benchmark"] = serde_json::json!(msd_hw::bench::load(&f.root));
    let embedder = models().embedder().unwrap();
    assert_eq!(embedder.dim(), 768);
    assert_eq!(embedder.embed_query("studio budget").unwrap().len(), 768);
    let chat = models().chat().unwrap();
    let mut streamed = String::new();
    let out = chat
        .stream(
            &messages("What is the budget?", "English"),
            &GenParams {
                max_tokens: 48,
                ..GenParams::default()
            },
            &mut |p| {
                streamed.push_str(p);
                true
            },
        )
        .unwrap();
    assert_eq!(out.text, streamed);
    let status = msd_runtime::status();
    report["start_models_status"] = serde_json::json!(status);
    report["tier"] = serde_json::json!(msd_runtime::tier_choice());
    let pids = msd_runtime::running_pids();
    assert!(!pids.is_empty());
    msd_runtime::shutdown();
    assert!(models().embedder().is_none() && models().chat().is_none());
    std::thread::sleep(Duration::from_millis(500));
    for pid in pids {
        assert!(!process_alive(pid), "llama-server {pid} survived shutdown");
    }
    let out_path = msd_components::scratch_dir().join("real-models-report.json");
    std::fs::write(&out_path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!(
        "report: {}\n{}",
        out_path.display(),
        serde_json::to_string_pretty(&report).unwrap()
    );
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
