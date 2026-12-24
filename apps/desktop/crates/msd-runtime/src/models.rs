//! Startup entry points (shared contract): `start_models(data_root)` returns at once and a
//! background thread starts the embed and chat servers as soon as their verified files are on
//! disk, publishing them in `msd_types::backend::models()`. `shutdown()` stops everything.
//!
//! - The embed server always runs on the CPU, resident, at below-normal priority.
//! - The chat server uses the tier's context; on T3 it runs on the mapped Vulkan device when the
//!   benchmark (stored in `state\bench.json`) chose the GPU, and loads at start; on T1/T2 it
//!   loads on the first question. It unloads after 10 min (T1) or 30 min (T2/T3) idle.
//! - The runtime is the installer's copy in `<app folder>\runtime\llama-<tag>` when its server
//!   files check out, else the downloaded one in the components folder.
//! - Search never waits for any of this: empty slots mean BM25-only search.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use msd_components::manager::quick_ready;
use msd_components::manifest::{Component, Layout, Manifest, Role};
use msd_components::server_files;
use msd_hw::bench::{self, BenchFile, BenchResult};
use msd_hw::tier::{self, Tier, TierChoice};
use msd_hw::HardwareProfile;
use msd_types::api::RuntimeStatus;
use msd_types::backend::{models, ChatMessage, ChatRole, GenParams};
use msd_types::paths;

use crate::chat::LlamaChat;
use crate::embed::LlamaEmbedder;
use crate::launch::{Device, ServerRole};
use crate::supervisor::{ManagedServer, ServerConfig, ServerStatus};

struct Runtime {
    data_root: PathBuf,
    components_dir: PathBuf,
    manifest: Manifest,
    stop: AtomicBool,
    /// Set from just before chat is published until the GPU/CPU benchmark has finished.
    benchmarking: AtomicBool,
    embed: Mutex<Option<Arc<ManagedServer>>>,
    chat: Mutex<Option<Arc<ManagedServer>>>,
    tier: Mutex<Option<TierChoice>>,
    embed_model: Mutex<Option<String>>,
    chat_model: Mutex<Option<String>>,
    message: Mutex<Option<String>>,
}

fn slot() -> &'static Mutex<Option<Arc<Runtime>>> {
    static RUNTIME: OnceLock<Mutex<Option<Arc<Runtime>>>> = OnceLock::new();
    RUNTIME.get_or_init(|| Mutex::new(None))
}

static CHAT_ENABLED: AtomicBool = AtomicBool::new(true);

/// Set by the app shell (`MSD_SAFE_MODE=1`): no GPU, no chat autoload (plan 7.7).
pub const SAFE_MODE_ENV: &str = "MSD_SAFE_MODE";
/// Set by the app shell in `--headless` mode: the chat model never loads (plan 2.1).
pub const HEADLESS_ENV: &str = "MSD_HEADLESS";

fn env_on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1")
}

/// Headless mode (MCP bridge) never loads the chat model (plan 2.1). Call before `start_models`.
pub fn set_chat_enabled(enabled: bool) {
    CHAT_ENABLED.store(enabled, Ordering::SeqCst);
}

/// Start the runtime for `data_root` (components in `<data_root>\components`).
pub fn start_models(data_root: &Path) -> Result<(), String> {
    start_models_in(data_root, &paths::components_dir_in(data_root, None))
}

/// Same, with the components folder the user chose ("Move models to another drive").
pub fn start_models_in(data_root: &Path, components_dir: &Path) -> Result<(), String> {
    start_models_with(data_root, components_dir, Manifest::compiled())
}

/// Same, with an explicit manifest (tests use small fake components; the app always passes
/// the compiled-in one through [`start_models_in`]).
pub fn start_models_with(
    data_root: &Path,
    components_dir: &Path,
    manifest: Manifest,
) -> Result<(), String> {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rt) = guard.as_ref() {
        if rt.components_dir == components_dir && !rt.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
    }
    if let Some(old) = guard.take() {
        stop_runtime(&old);
    }
    let rt = Arc::new(Runtime {
        data_root: data_root.to_path_buf(),
        components_dir: components_dir.to_path_buf(),
        manifest,
        stop: AtomicBool::new(false),
        benchmarking: AtomicBool::new(false),
        embed: Mutex::new(None),
        chat: Mutex::new(None),
        tier: Mutex::new(None),
        embed_model: Mutex::new(None),
        chat_model: Mutex::new(None),
        message: Mutex::new(None),
    });
    let worker = Arc::clone(&rt);
    std::thread::Builder::new()
        .name("msd-runtime".into())
        .spawn(move || run(worker))
        .map_err(|e| format!("could not start the runtime thread: {e}"))?;
    *guard = Some(rt);
    Ok(())
}

/// Stop every runtime process and empty the model slots. Safe to call more than once.
pub fn shutdown() {
    let old = slot().lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(rt) = old {
        stop_runtime(&rt);
    }
}

fn stop_runtime(rt: &Runtime) {
    rt.stop.store(true, Ordering::SeqCst);
    models().set_chat(None);
    models().set_embedder(None);
    for server in [rt.chat.lock(), rt.embed.lock()]
        .into_iter()
        .filter_map(|g| g.ok().and_then(|mut s| s.take()))
    {
        server.stop();
    }
}

/// What the runtime is doing (Settings, Repair, diagnostics).
pub fn status() -> RuntimeStatus {
    let guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    let Some(rt) = guard.as_ref() else {
        return RuntimeStatus {
            embed: "stopped".into(),
            chat: "stopped".into(),
            chat_device: "none".into(),
            ..RuntimeStatus::default()
        };
    };
    let describe =
        |server: &Mutex<Option<Arc<ManagedServer>>>| -> (String, Option<Device>, Option<String>) {
            match server.lock().ok().and_then(|s| s.clone()) {
                Some(s) => {
                    let (status, device, message) = s.status();
                    (status.key().to_string(), Some(device), message)
                }
                None => ("waiting".into(), None, None),
            }
        };
    let (embed, _, embed_msg) = describe(&rt.embed);
    let (chat, chat_device, chat_msg) = describe(&rt.chat);
    let message = chat_msg
        .or(embed_msg)
        .or_else(|| rt.message.lock().ok().and_then(|m| m.clone()));
    RuntimeStatus {
        embed,
        chat,
        chat_device: chat_device
            .map(|d| d.label().to_string())
            .unwrap_or_else(|| "none".into()),
        chat_model: rt.chat_model.lock().ok().and_then(|m| m.clone()),
        embed_model: rt.embed_model.lock().ok().and_then(|m| m.clone()),
        message: message.clone(),
        message_kind: message.as_deref().map(|m| message_kind(m).to_string()),
    }
}

/// Message for "the answer engine is still downloading" (no runtime file yet).
pub const STILL_DOWNLOADING: &str = "The answer engine is still downloading.";

/// Kind of a runtime message (see [`RuntimeStatus::message_kind`]); the messages are written in
/// this crate (server.rs, supervisor.rs, here), so the mapping is tested against each of them.
pub fn message_kind(message: &str) -> &'static str {
    let starts = |p: &str| message.starts_with(p);
    if starts("Not enough free memory") {
        "low_memory"
    } else if starts("Answers stopped after repeated crashes") {
        "crashed"
    } else if starts("Windows blocked the answer engine") {
        "blocked"
    } else if starts("The answer engine is missing a Windows component") {
        "missing_dll"
    } else if starts("The answer engine is not installed yet") {
        "not_installed"
    } else if starts("The answer engine stopped while loading") {
        "exited"
    } else if starts("The answer engine did not start in time") {
        "timeout"
    } else if starts("The answer engine could not start") {
        "io"
    } else if message == STILL_DOWNLOADING {
        "downloading"
    } else if message == RUNTIME_DAMAGED {
        "damaged"
    } else {
        "other"
    }
}

/// Process ids of running runtime children (tests, diagnostics).
pub fn running_pids() -> Vec<u32> {
    let guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    let Some(rt) = guard.as_ref() else {
        return Vec::new();
    };
    [&rt.embed, &rt.chat]
        .iter()
        .filter_map(|s| s.lock().ok().and_then(|g| g.clone()))
        .filter_map(|s| s.pid())
        .collect()
}

/// True while the first-start benchmark (GPU against CPU) is planned or running. Answers work
/// meanwhile, on the planned device.
pub fn benchmark_running() -> bool {
    let guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .as_ref()
        .is_some_and(|rt| rt.benchmarking.load(Ordering::SeqCst))
}

/// The tier chosen at start, once the runtime thread has probed the PC.
pub fn tier_choice() -> Option<TierChoice> {
    let guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .as_ref()
        .and_then(|rt| rt.tier.lock().ok().and_then(|t| t.clone()))
}

/// Stable embedding model id: the engine re-embeds when it changes.
pub fn embed_model_id(c: &Component) -> String {
    format!("{}-{}", c.file.trim_end_matches(".gguf"), &c.sha256[..8])
}

pub fn chat_model_id(c: &Component) -> String {
    c.model_name
        .clone()
        .unwrap_or_else(|| c.file.trim_end_matches(".gguf").to_string())
}

/// A runtime copy outside the app folder (the downloaded one in the components folder, which
/// may live on another drive) has every server file hashed once before it is started. A copy
/// that fails is not started; it is checked again a minute later (Repair may have replaced it).
#[derive(Default)]
struct RuntimeCheck {
    verified: Option<PathBuf>,
    failed: Option<(PathBuf, Instant)>,
}

/// Message shown while the downloaded runtime fails its hash check.
pub const RUNTIME_DAMAGED: &str =
    "Some answer engine files are damaged. Open Components and choose Repair.";

impl RuntimeCheck {
    fn allow(
        &mut self,
        c: &Component,
        exe: &Path,
        app_dir: Option<&Path>,
        keep_going: &dyn Fn() -> bool,
    ) -> Option<PathBuf> {
        let installed = app_dir
            .and_then(|app| server_files::installed_dir(c, app))
            .is_some_and(|dir| exe.starts_with(dir));
        if installed || self.verified.as_deref() == Some(exe) {
            return Some(exe.to_path_buf());
        }
        if let Some((path, at)) = &self.failed {
            if path == exe && at.elapsed() < Duration::from_secs(60) {
                return None;
            }
        }
        let dir = exe.parent()?;
        match server_files::verify_dir(dir, c, keep_going) {
            Ok(()) => {
                self.failed = None;
                self.verified = Some(exe.to_path_buf());
                Some(exe.to_path_buf())
            }
            Err(_) if !keep_going() => None,
            Err(_) => {
                self.failed = Some((exe.to_path_buf(), Instant::now()));
                None
            }
        }
    }
}

fn set_message(rt: &Runtime, message: Option<String>) {
    if let Ok(mut m) = rt.message.lock() {
        *m = message;
    }
}

fn stopped(rt: &Runtime) -> bool {
    rt.stop.load(Ordering::SeqCst)
}

fn sleep_unless_stopped(rt: &Runtime, total: Duration) {
    let deadline = Instant::now() + total;
    while Instant::now() < deadline && !stopped(rt) {
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn run(rt: Arc<Runtime>) {
    let hw = msd_hw::probe();
    let history = tier::load_history(&rt.data_root);
    let (choice, next) = tier::choose_tier(&hw, &history, false);
    let _ = tier::save_history(&rt.data_root, &next);
    if let Ok(mut t) = rt.tier.lock() {
        *t = Some(choice.clone());
    }
    let manifest = rt.manifest.clone();
    let layout = Layout::new(&rt.components_dir);
    let logs = paths::logs_dir(&rt.data_root);
    let mut embed_retry_at = Instant::now();
    let mut chat_retry_at = Instant::now();
    let mut forced_cpu_saved = false;
    // The installer's runtime copy next to the app comes first (unless Verify found it
    // damaged), then the downloaded one in the components folder.
    let app_dir = server_files::app_dir();
    if let Some(c) = manifest.by_role(Role::Runtime) {
        server_files::revalidate_damage(c, &layout, app_dir.as_deref());
    }

    let mut runtime_check = RuntimeCheck::default();

    while !stopped(&rt) {
        let exe = manifest.by_role(Role::Runtime).and_then(|c| {
            let exe = server_files::runtime_executable_in(c, &layout, app_dir.as_deref())?;
            runtime_check.allow(c, &exe, app_dir.as_deref(), &|| !stopped(&rt))
        });
        if runtime_check.failed.is_some() {
            set_message(&rt, Some(RUNTIME_DAMAGED.into()));
        }
        let embed_c = manifest
            .by_role(Role::Embed)
            .filter(|c| quick_ready(c, &layout));
        let chat_c = manifest
            .by_role(Role::Chat)
            .filter(|c| quick_ready(c, &layout));
        if exe.is_none() && runtime_check.failed.is_none() {
            set_message(&rt, Some(STILL_DOWNLOADING.into()));
        }

        // Embeddings: resident on the CPU.
        let have_embed = rt.embed.lock().map(|e| e.is_some()).unwrap_or(true);
        if let (Some(exe), Some(c), false) = (&exe, embed_c, have_embed) {
            if Instant::now() >= embed_retry_at {
                let server = ManagedServer::new(ServerConfig {
                    role: ServerRole::Embed,
                    exe: exe.clone(),
                    model: layout.file_path(c),
                    logs_dir: logs.clone(),
                    ctx: 2048,
                    threads: hw.embed_threads(),
                    preferred: Device::Cpu,
                    gpu_name: None,
                    pooling: c.pooling.clone(),
                    model_mb: c.size / (1024 * 1024),
                    health_timeout: Duration::from_secs(120),
                    background: true,
                });
                match server.ensure_running() {
                    Ok(_) => {
                        let id = embed_model_id(c);
                        models().set_embedder(Some(Arc::new(LlamaEmbedder::new(
                            Arc::clone(&server),
                            id.clone(),
                            c.dim.unwrap_or(0),
                        ))));
                        if let Ok(mut m) = rt.embed_model.lock() {
                            *m = Some(id);
                        }
                        if let Ok(mut e) = rt.embed.lock() {
                            *e = Some(server);
                        }
                        set_message(&rt, None);
                    }
                    Err(message) => {
                        set_message(&rt, Some(message));
                        embed_retry_at = Instant::now() + Duration::from_secs(60);
                    }
                }
            }
        }

        // Chat: published once its files are verified; loads lazily except on T3.
        let have_chat = rt.chat.lock().map(|c| c.is_some()).unwrap_or(true);
        let safe_mode = env_on(SAFE_MODE_ENV);
        let chat_allowed =
            CHAT_ENABLED.load(Ordering::SeqCst) && !env_on(HEADLESS_ENV) && choice.tier != Tier::T0;
        if let (Some(exe), Some(c), false, true) = (&exe, chat_c, have_chat, chat_allowed) {
            if Instant::now() >= chat_retry_at && !stopped(&rt) {
                let model = layout.file_path(c);
                // Publish at once on the best-known device; a missing benchmark runs next and
                // only changes the device for the next start.
                let plan = if safe_mode {
                    DevicePlan::cpu()
                } else {
                    plan_chat_device(&rt.data_root, exe, &hw, &choice, c)
                };
                let server = ManagedServer::new(ServerConfig {
                    role: ServerRole::Chat,
                    exe: exe.clone(),
                    model: model.clone(),
                    logs_dir: logs.clone(),
                    ctx: choice.tier.chat_ctx(),
                    threads: hw.chat_threads(),
                    preferred: plan.device.clone(),
                    gpu_name: plan.gpu_name.clone(),
                    pooling: None,
                    model_mb: c.size / (1024 * 1024),
                    health_timeout: Duration::from_secs(300),
                    background: false,
                });
                let chat = Arc::new(LlamaChat::new(
                    Arc::clone(&server),
                    chat_model_id(c),
                    choice.tier.chat_ctx(),
                ));
                if plan.benchmark.is_some() {
                    rt.benchmarking.store(true, Ordering::SeqCst);
                }
                models().set_chat(Some(chat.clone()));
                if let Ok(mut m) = rt.chat_model.lock() {
                    *m = Some(chat_model_id(c));
                }
                if let Ok(mut slot) = rt.chat.lock() {
                    *slot = Some(Arc::clone(&server));
                }
                if let Some(gpu) = plan.benchmark.filter(|_| !stopped(&rt)) {
                    let file = run_benchmark(
                        exe,
                        &model,
                        &hw,
                        &choice,
                        &gpu,
                        plan.gpu_name.clone(),
                        &chat_model_id(c),
                        &runtime_build(exe),
                        &logs,
                    );
                    // When neither device could be measured (the memory guard, a busy PC), the
                    // planned device stays and the benchmark runs again at the next start.
                    if let Some(use_gpu) = bench_choice(&file) {
                        let _ = bench::save(&rt.data_root, &file);
                        if use_gpu {
                            server.set_preferred(gpu, plan.gpu_name.clone());
                        } else {
                            server.set_preferred(Device::Cpu, None);
                        }
                    }
                }
                rt.benchmarking.store(false, Ordering::SeqCst);
                if choice.tier.eager_chat() && !safe_mode && !stopped(&rt) {
                    if let Err(message) = chat.warm_up() {
                        set_message(&rt, Some(message));
                        chat_retry_at = Instant::now() + Duration::from_secs(60);
                    }
                }
            }
        }

        // Idle unload and remembering a forced CPU switch.
        if let Some(server) = rt.chat.lock().ok().and_then(|c| c.clone()) {
            let idle = Duration::from_secs(choice.tier.chat_idle_unload_mins() * 60);
            if server.is_running() && server.idle_for() > idle {
                server.stop();
            }
            if server.forced_cpu_remembered() && !forced_cpu_saved {
                let mut history = tier::load_history(&rt.data_root);
                history.force_cpu = true;
                let _ = tier::save_history(&rt.data_root, &history);
                forced_cpu_saved = true;
            }
            if matches!(server.status().0, ServerStatus::SearchOnly) {
                set_message(&rt, server.status().2);
            }
        }
        sleep_unless_stopped(&rt, Duration::from_secs(5));
    }
}

/// Where chat starts, and whether a benchmark still has to confirm the GPU.
struct DevicePlan {
    device: Device,
    gpu_name: Option<String>,
    /// The mapped GPU to benchmark against the CPU (no stored result for this model and build).
    benchmark: Option<Device>,
}

impl DevicePlan {
    fn cpu() -> Self {
        Self {
            device: Device::Cpu,
            gpu_name: None,
            benchmark: None,
        }
    }
}

/// The runtime build folder name (for example `llama-b13465`); a new build reruns the benchmark.
fn runtime_build(exe: &Path) -> String {
    exe.parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// CPU unless T3 mapped a Vulkan device. A stored benchmark for this model and runtime build
/// decides; without one the GPU is used (measured faster on this class of card) and a benchmark
/// is scheduled.
fn plan_chat_device(
    data_root: &Path,
    exe: &Path,
    hw: &HardwareProfile,
    choice: &TierChoice,
    c: &Component,
) -> DevicePlan {
    let Some(gpu_index) = choice.gpu.filter(|_| choice.tier == Tier::T3) else {
        return DevicePlan::cpu();
    };
    let gpu = &hw.gpus[gpu_index];
    let devices = list_devices(exe);
    let Some(mapped) = msd_hw::map_adapter(gpu, &devices) else {
        return DevicePlan::cpu();
    };
    let device = Device::Gpu(mapped.id.clone());
    let model_id = chat_model_id(c);
    let build = runtime_build(exe);
    let stored = bench::load(data_root).filter(|b| {
        !b.results.is_empty()
            && b.results
                .iter()
                .all(|r| r.model_id == model_id && r.driver == build)
    });
    match stored {
        Some(file) if file.chosen == "cpu" => DevicePlan::cpu(),
        Some(_) => DevicePlan {
            device,
            gpu_name: Some(gpu.name.clone()),
            benchmark: None,
        },
        None => DevicePlan {
            device: device.clone(),
            gpu_name: Some(gpu.name.clone()),
            benchmark: Some(device),
        },
    }
}

/// `llama-server --list-devices`. The plan's 5 s limit proved too short on a busy PC (13.5 s
/// measured on the dev PC while other builds ran; about 1 s when idle), so the limit is 30 s.
/// A timeout means "no GPU device" and chat runs on the CPU.
pub fn list_devices(exe: &Path) -> Vec<msd_hw::RuntimeDevice> {
    list_devices_within(exe, Duration::from_secs(30))
}

pub fn list_devices_within(exe: &Path, limit: Duration) -> Vec<msd_hw::RuntimeDevice> {
    let mut cmd = Command::new(exe);
    cmd.arg("--list-devices")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::job::creation_flags(false));
    }
    let Ok(mut child) = crate::job::quiet_spawn(|| cmd.spawn()) else {
        return Vec::new();
    };
    let _ = crate::job::adopt(&child);
    // Drain both pipes on their own threads so a chatty driver cannot fill a pipe and stall.
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_string(&mut text);
            }
            text
        })
    };
    let out = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let err = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    }
    let mut text = out.join().unwrap_or_default();
    text.push('\n');
    text.push_str(&err.join().unwrap_or_default());
    msd_hw::parse_list_devices(&text)
}

const BENCH_PROMPT: &str = "You summarize meeting notes. Notes: The team reviewed the quarterly plan. \
Speaker 1 said the budget for the new studio is 42,500 euros and the move happens in March. \
Speaker 2 asked whether the recording schedule changes; the answer was that Tuesday and Thursday \
sessions stay, and a third session on Saturday is added for the Greek podcast. Speaker 3 noted that \
the transcript archive now holds 1,280 episodes and search must stay fast. The group agreed to test \
the new microphones next week and to publish the timestamps with every episode. \
Question: In one sentence, what did Speaker 1 say about the budget?";

/// Benchmark (plan 4.3): the same greedy prompt on the GPU and on the CPU. The GPU is kept only
/// if its output is sane and its first characters agree with the CPU run, and it is faster.
#[allow(clippy::too_many_arguments)]
pub fn run_benchmark(
    exe: &Path,
    model: &Path,
    hw: &HardwareProfile,
    choice: &TierChoice,
    gpu: &Device,
    gpu_name: Option<String>,
    model_id: &str,
    runtime: &str,
    logs: &Path,
) -> BenchFile {
    let measure = |device: &Device, name: Option<String>| -> Option<(BenchResult, String)> {
        let server = ManagedServer::new(ServerConfig {
            role: ServerRole::Chat,
            exe: exe.to_path_buf(),
            model: model.to_path_buf(),
            logs_dir: logs.to_path_buf(),
            ctx: choice.tier.chat_ctx(),
            threads: hw.chat_threads(),
            preferred: device.clone(),
            gpu_name: name,
            pooling: None,
            model_mb: std::fs::metadata(model)
                .map(|m| m.len() / (1024 * 1024))
                .unwrap_or(0),
            health_timeout: Duration::from_secs(300),
            background: false,
        });
        let chat = LlamaChat::new(Arc::clone(&server), model_id, choice.tier.chat_ctx());
        if let Ok(mut o) = chat.overrides.lock() {
            *o = Some(serde_json::json!({"temperature": 0.0, "top_k": 1, "seed": 7}));
        }
        let messages = [ChatMessage {
            role: ChatRole::User,
            content: BENCH_PROMPT.into(),
        }];
        let params = GenParams {
            max_tokens: 32,
            temperature: 0.0,
            stop: Vec::new(),
        };
        // The first generation after a load compiles GPU pipelines; measure the second.
        chat.warm_up().ok()?;
        let result = chat.stream_measured(&messages, &params, &mut |_| true);
        let actual = server.status().1;
        server.stop();
        let (outcome, timings) = result.ok()?;
        if &actual != device {
            // The memory guard or a crash moved it; it is not a measurement of `device`.
            return None;
        }
        Some((
            BenchResult {
                device: device.label().into(),
                runtime_device: device.arg().into(),
                model_id: model_id.into(),
                pp_tps: timings.prompt_per_second.unwrap_or(0.0) as f32,
                tg_tps: timings.predicted_per_second.unwrap_or(0.0) as f32,
                ttft_ms: timings.ttft_ms.unwrap_or(0),
                driver: runtime.into(),
            },
            outcome.text,
        ))
    };
    let gpu_run = measure(gpu, gpu_name);
    let cpu_run = measure(&Device::Cpu, None);
    let gpu_sane = gpu_run.as_ref().is_some_and(|(_, text)| sane_output(text));
    let agrees = match (&gpu_run, &cpu_run) {
        (Some((_, g)), Some((_, c))) => prefix_agrees(g, c),
        // The CPU could not run (memory guard): accept a sane GPU result on its own.
        (Some(_), None) => gpu_sane,
        _ => false,
    };
    let chosen = bench::choose_device(
        cpu_run.as_ref().map(|(r, _)| r),
        gpu_run.as_ref().map(|(r, _)| r),
        agrees && gpu_sane,
    );
    let results = gpu_run.into_iter().chain(cpu_run).map(|(r, _)| r).collect();
    BenchFile {
        results,
        chosen: chosen.into(),
    }
}

/// What a finished benchmark decides: `Some(true)` for the GPU, `Some(false)` for the CPU, and
/// `None` when no device produced a measurement (the result is then neither stored nor used).
pub fn bench_choice(file: &BenchFile) -> Option<bool> {
    if file.results.is_empty() {
        return None;
    }
    Some(file.chosen == "gpu")
}

/// Non-empty, valid text, not a repetition loop.
pub fn sane_output(text: &str) -> bool {
    let t = text.trim();
    if t.chars().count() < 4 {
        return false;
    }
    let words: Vec<&str> = t.split_whitespace().collect();
    if words.len() >= 6 {
        let distinct: std::collections::BTreeSet<&str> = words.iter().copied().collect();
        if distinct.len() * 3 < words.len() {
            return false;
        }
    }
    !t.contains('\u{fffd}')
}

/// The first 8 words of greedy output agree (plan: first 8 greedy tokens).
pub fn prefix_agrees(a: &str, b: &str) -> bool {
    let norm = |s: &str| -> Vec<String> {
        s.split_whitespace()
            .take(8)
            .map(|w| w.to_lowercase())
            .collect()
    };
    let (x, y) = (norm(a), norm(b));
    let n = x.len().min(y.len()).min(8);
    n >= 3 && x[..n] == y[..n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_runtime_message_has_its_kind() {
        use crate::server::StartError;
        let cases = [
            (StartError::Blocked("x".into()).user_message(), "blocked"),
            (
                StartError::MissingDll("x".into()).user_message(),
                "missing_dll",
            ),
            (StartError::NotInstalled.user_message(), "not_installed"),
            (
                StartError::Exited {
                    code: Some(1),
                    detail: String::new(),
                    gpu_lost: false,
                    port_in_use: false,
                }
                .user_message(),
                "exited",
            ),
            (StartError::Timeout("x".into()).user_message(), "timeout"),
            (StartError::Io("x".into()).user_message(), "io"),
            (crate::supervisor::low_memory_text(), "low_memory"),
            (crate::supervisor::CRASHED.to_string(), "crashed"),
            (STILL_DOWNLOADING.to_string(), "downloading"),
            (RUNTIME_DAMAGED.to_string(), "damaged"),
            ("Something new".to_string(), "other"),
        ];
        for (message, kind) in cases {
            assert_eq!(message_kind(&message), kind, "{message}");
        }
    }

    #[test]
    fn a_downloaded_runtime_is_hashed_before_it_is_started() {
        let c = Manifest::compiled()
            .by_role(Role::Runtime)
            .expect("runtime component")
            .clone();
        let exe_name = c.executable.clone().unwrap();
        let dir = msd_components::scratch_dir().join(format!("rt-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A swapped server: right names, wrong bytes.
        std::fs::write(dir.join(&exe_name), b"not the pinned server").unwrap();
        let mut check = RuntimeCheck::default();
        assert_eq!(check.allow(&c, &dir.join(&exe_name), None, &|| true), None);
        assert!(check.failed.is_some());
        // Within a minute it is not hashed again.
        assert_eq!(check.allow(&c, &dir.join(&exe_name), None, &|| true), None);
        // The installer's copy in the app folder is trusted without hashing here.
        let app = dir.join("app");
        let installed = server_files::installed_dir(&c, &app).unwrap();
        let mut trusted = RuntimeCheck::default();
        assert!(trusted
            .allow(&c, &installed.join(&exe_name), Some(&app), &|| true)
            .is_some());
        // The real pinned build passes (when this PC has it).
        let real = Path::new(r"D:\msd-dev-data\components\runtime\llama-b13465");
        if real.join(&exe_name).is_file() {
            let mut ok = RuntimeCheck::default();
            assert!(ok
                .allow(&c, &real.join(&exe_name), None, &|| true)
                .is_some());
            assert!(ok.failed.is_none());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn benchmark_output_checks() {
        assert!(sane_output("Speaker 1 said the budget is 42,500 euros."));
        assert!(!sane_output(""));
        assert!(!sane_output("the the the the the the the the the"));
        assert!(prefix_agrees(
            "Speaker 1 said the budget for the studio is 42,500 euros.",
            "Speaker 1 said the budget for the studio was 42,500"
        ));
        assert!(!prefix_agrees("Speaker 1 said", "Speaker 2 asked about"));
    }

    #[test]
    fn an_empty_benchmark_changes_nothing() {
        let result = |device: &str| BenchResult {
            device: device.into(),
            tg_tps: 50.0,
            ..BenchResult::default()
        };
        // Measured 24 Dec 2026: the GPU warm-up timed out on a busy PC and the memory guard
        // refused the CPU run; the old code then moved chat to the CPU, where it could not load.
        let none = BenchFile {
            results: Vec::new(),
            chosen: "cpu".into(),
        };
        assert_eq!(bench_choice(&none), None);
        let gpu = BenchFile {
            results: vec![result("gpu")],
            chosen: "gpu".into(),
        };
        assert_eq!(bench_choice(&gpu), Some(true));
        let cpu = BenchFile {
            results: vec![result("gpu"), result("cpu")],
            chosen: "cpu".into(),
        };
        assert_eq!(bench_choice(&cpu), Some(false));
    }

    #[test]
    fn model_ids_are_stable() {
        let m = Manifest::compiled();
        let embed = m.by_role(Role::Embed).unwrap();
        assert_eq!(embed_model_id(embed), "embeddinggemma-2-Q8_0-2188ac1d");
        assert_eq!(chat_model_id(m.by_role(Role::Chat).unwrap()), "Qwen3.5-2B");
    }

    #[test]
    fn status_without_a_runtime() {
        shutdown();
        let s = status();
        assert_eq!(s.chat, "stopped");
        assert!(running_pids().is_empty());
    }
}
