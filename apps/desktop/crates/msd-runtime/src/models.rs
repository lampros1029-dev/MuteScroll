//! Startup entry points (shared contract): `start_models(data_root)` returns at once and a
//! background thread starts the embed and chat servers as soon as their verified files are on
//! disk, publishing them in `msd_types::backend::models()`. `shutdown()` stops everything.
//!
//! - The embed server always runs on the CPU, resident, at below-normal priority.
//! - The chat server uses the tier's context; on T3 it runs on the mapped Vulkan device when the
//!   benchmark (stored in `state\bench.json`) chose the GPU, and loads at start; on T1/T2 it
//!   loads on the first question. It unloads after 10 min (T1) or 30 min (T2/T3) idle.
//! - The runtime is the installer's copy in `<app folder>\runtime\llama-<tag>` when its server
//!   files check out, else the downloaded one in the components folder. The installer's copy is
//!   hashed in full once per app version (after an install or an update) and size-checked at
//!   other starts; a downloaded copy, which may live on another drive, is hashed at every start.
//! - Before any server starts, the start check (plan 7.7, [`crate::startcheck`]) reads the
//!   import tables and runs `llama-server --version`.
//! - The reranker, when the manifest has one, runs on the CPU at below-normal priority. T2/T3 load
//!   it last, after the embed server and the answer model's first measurement, and keep it; T1
//!   loads it on the first search and unloads it when idle; T0 never uses it. Short memory keeps
//!   it off, and search never waits for it to load.
//! - A host thread keeps background servers polite (plan 4.3, [`crate::host`]).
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
use crate::host;
use crate::launch::{Device, ServerRole};
use crate::rerank::LlamaReranker;
use crate::startcheck::{self, StartCheck};
use crate::supervisor::{MakeRoom, ManagedServer, ServerConfig};

struct Runtime {
    data_root: PathBuf,
    components_dir: PathBuf,
    manifest: Manifest,
    stop: AtomicBool,
    /// Set from just before chat is published until the GPU/CPU benchmark has finished.
    benchmarking: AtomicBool,
    embed: Mutex<Option<Arc<ManagedServer>>>,
    chat: Mutex<Option<Arc<ManagedServer>>>,
    rerank: Mutex<Option<Arc<ManagedServer>>>,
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

/// See [`chat_expected`].
static CHAT_EXPECTED: AtomicBool = AtomicBool::new(false);

/// The app has started, or starts the runtime again, and [`start_models_in`] follows.
pub fn announce_start() {
    if models().chat().is_none() {
        CHAT_EXPECTED.store(true, Ordering::SeqCst);
    }
}

/// Whether [`start_models_in`] has run. Before it, a rebuild of a damaged library may take long.
pub fn is_started() -> bool {
    slot().lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Whether an installed answer model may still be published after this start: from
/// [`announce_start`] until the runtime has published it or found that it cannot. A question asked
/// in these seconds waits instead of hearing that there is no model.
pub fn chat_expected() -> bool {
    CHAT_EXPECTED.load(Ordering::SeqCst)
}

fn chat_not_expected() {
    CHAT_EXPECTED.store(false, Ordering::SeqCst);
}

/// This runtime has no answer model to publish. One that was stopped says nothing about the next.
fn no_chat_from(rt: &Runtime) {
    if !stopped(rt) {
        chat_not_expected();
    }
}

/// Set by the app shell (`MSD_SAFE_MODE=1`): no GPU, no chat autoload (plan 7.7).
pub const SAFE_MODE_ENV: &str = "MSD_SAFE_MODE";
/// Set by the app shell in `--headless` mode: the chat model never loads (plan 2.1).
pub const HEADLESS_ENV: &str = "MSD_HEADLESS";

fn env_on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1")
}

/// An extra GPU denylist check (the signed manifest's `gpu_denylist`, set by the app); the
/// compiled-in [`msd_hw::GPU_DENYLIST`] always applies too.
pub type GpuDenyCheck = Arc<dyn Fn(&msd_types::api::GpuInfo) -> bool + Send + Sync>;

static GPU_DENY: Mutex<Option<GpuDenyCheck>> = Mutex::new(None);

/// Set (or clear) the extra GPU denylist check. Call before `start_models`; the tier is chosen
/// once per runtime start.
pub fn set_gpu_deny_check(check: Option<GpuDenyCheck>) {
    if let Ok(mut slot) = GPU_DENY.lock() {
        *slot = check;
    }
}

/// The adapter is on the compiled-in denylist or the extra check denies it.
pub fn gpu_denied(gpu: &msd_types::api::GpuInfo) -> bool {
    if msd_hw::denylist::denied_by(gpu, msd_hw::GPU_DENYLIST).is_some() {
        return true;
    }
    let extra = GPU_DENY.lock().ok().and_then(|c| c.clone());
    extra.is_some_and(|check| check(gpu))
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
        rerank: Mutex::new(None),
        tier: Mutex::new(None),
        embed_model: Mutex::new(None),
        chat_model: Mutex::new(None),
        message: Mutex::new(None),
    });
    let worker = Arc::clone(&rt);
    std::thread::Builder::new()
        .name("msd-runtime".into())
        .spawn(move || run(worker))
        .map_err(|e| {
            chat_not_expected();
            format!("could not start the runtime thread: {e}")
        })?;
    let watcher = Arc::clone(&rt);
    // Best effort: without it background work keeps its start-time priority.
    let _ = std::thread::Builder::new()
        .name("msd-host".into())
        .spawn(move || host_loop(watcher));
    *guard = Some(rt);
    Ok(())
}

/// Plan 4.3 on a live PC: every second, background servers drop to idle priority while the
/// person types and go back to below-normal after; every 10 s the power source is checked and
/// background embedding pauses on battery (unless Settings allows it).
fn host_loop(rt: Arc<Runtime>) {
    let mut last_priority = None;
    let mut tick = 0u32;
    while !stopped(&rt) {
        let priority = host::background_priority(host::since_last_input());
        // Apply on a change, and every 30 s for a server that restarted meanwhile. The reranker
        // keeps its start-time priority: it only runs while somebody waits for a search.
        let embed = rt.embed.lock().ok().and_then(|e| e.clone());
        if let Some(server) = embed {
            if last_priority != Some(priority) || tick.is_multiple_of(30) {
                server.set_background_priority(priority);
                last_priority = Some(priority);
            }
        }
        if tick.is_multiple_of(10) {
            host::battery_tick(host::on_ac_power());
        }
        tick = tick.wrapping_add(1);
        sleep_unless_stopped(&rt, Duration::from_secs(1));
    }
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
    chat_not_expected();
    models().set_chat(None);
    models().set_embedder(None);
    models().set_reranker(None);
    for server in [rt.chat.lock(), rt.rerank.lock(), rt.embed.lock()]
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

/// The start check found the Microsoft Visual C++ runtime missing (a clean PC with a runtime
/// that has no VC++ DLLs next to it). Repair does not fix this: it re-downloads llama.cpp's own
/// zip, which has no VC++ DLLs.
pub const MISSING_VC_RUNTIME: &str = "The answer engine needs the Microsoft Visual C++ runtime, which is not on this PC. Reinstall MuteScroll Desktop (its installer includes it), or install the Microsoft Visual C++ Redistributable (x64) from Microsoft's download page, then restart the app. Search keeps working.";

/// The start check's `--version` run exited with an unexpected code.
pub const START_CHECK_FAILED: &str = "The answer engine did not pass its start check. Download the answer engine again under Components, or reinstall MuteScroll Desktop. Search keeps working.";

/// The signed manifest blocks the answer engine or one of its models (plan 7.5).
pub const COMPONENT_BLOCKED: &str = "A component of the answer engine has a known problem, so MuteScroll Desktop does not use it. The next app update brings a fixed one. Search by exact words keeps working.";

/// Take the server out of `slot` and stop it. True when one was there.
fn take_and_stop(slot: &Mutex<Option<Arc<ManagedServer>>>) -> bool {
    let server = slot.lock().ok().and_then(|mut s| s.take());
    match server {
        Some(server) => {
            server.stop();
            true
        }
        None => false,
    }
}

/// The runtime message for a failed start check (`None`: it passed).
pub fn start_check_message(check: &StartCheck) -> Option<String> {
    use crate::server::StartError;
    match check {
        StartCheck::Ok(_) => None,
        StartCheck::MissingVcRuntime(_) => Some(MISSING_VC_RUNTIME.into()),
        StartCheck::MissingDll(d) => Some(StartError::MissingDll(d.clone()).user_message()),
        StartCheck::Blocked(d) => Some(StartError::Blocked(d.clone()).user_message()),
        StartCheck::NotInstalled => Some(StartError::NotInstalled.user_message()),
        StartCheck::Failed(_) => Some(START_CHECK_FAILED.into()),
    }
}

/// Kind of a runtime message (see [`RuntimeStatus::message_kind`]); the messages are written in
/// this crate (server.rs, supervisor.rs, here), so the mapping is tested against each of them.
pub fn message_kind(message: &str) -> &'static str {
    let starts = |p: &str| message.starts_with(p);
    if starts("Not enough free memory") {
        "low_memory"
    } else if starts("Answers stopped after repeated crashes") {
        "crashed"
    } else if starts("Search by meaning stopped after repeated crashes") {
        "search_crashed"
    } else if starts("Windows blocked the answer engine") {
        "blocked"
    } else if starts("The answer engine is missing a Windows component") {
        "missing_dll"
    } else if message == MISSING_VC_RUNTIME {
        "missing_vc_runtime"
    } else if message == START_CHECK_FAILED {
        "start_failed"
    } else if message == COMPONENT_BLOCKED {
        "component_blocked"
    } else if message == crate::server::STOPPED {
        "stopped"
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
    [&rt.embed, &rt.chat, &rt.rerank]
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

pub fn rerank_model_id(c: &Component) -> String {
    embed_model_id(c)
}

pub fn chat_model_id(c: &Component) -> String {
    c.model_name
        .clone()
        .unwrap_or_else(|| c.file.trim_end_matches(".gguf").to_string())
}

/// Which runtime copy may start.
///
/// - The installer's copy in the app folder: every server file is hashed once per app version
///   (plan 7.7: full SHA-256 after an install or update, recorded in `state\runtime-verified.json`);
///   at other starts the size check of [`server_files::runtime_executable_in`] is enough. A copy
///   that fails is recorded as damaged, so the downloaded copy is used instead.
/// - A copy outside the app folder (the downloaded one in the components folder, which may live
///   on another drive) has every server file hashed once per session before it is started.
///
/// A copy that fails is not started; it is checked again a minute later (Repair may have
/// replaced it).
#[derive(Default)]
struct RuntimeCheck {
    verified: Option<PathBuf>,
    failed: Option<(PathBuf, Instant)>,
}

/// This build's version: a change means an app update, which re-hashes the installer's copy.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const VERIFIED_MARKER: &str = "runtime-verified.json";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct VerifiedMarker {
    app_version: String,
    dir: String,
}

fn marker_for(dir: &Path) -> VerifiedMarker {
    VerifiedMarker {
        app_version: APP_VERSION.to_string(),
        dir: dir.display().to_string(),
    }
}

/// The installer's copy in `dir` passed a full hash check under this app version.
fn verified_marker_matches(state_dir: &Path, dir: &Path) -> bool {
    std::fs::read_to_string(state_dir.join(VERIFIED_MARKER))
        .ok()
        .and_then(|t| serde_json::from_str::<VerifiedMarker>(&t).ok())
        .is_some_and(|m| m == marker_for(dir))
}

fn write_verified_marker(state_dir: &Path, dir: &Path) {
    if std::fs::create_dir_all(state_dir).is_ok() {
        if let Ok(text) = serde_json::to_string_pretty(&marker_for(dir)) {
            let _ = std::fs::write(state_dir.join(VERIFIED_MARKER), text);
        }
    }
}

/// The start check's result for one runtime executable, cached for the session; a failure is
/// checked again a minute later (the person may have installed the VC++ redistributable).
#[derive(Default)]
struct StartGate {
    passed: Option<PathBuf>,
    failed: Option<(PathBuf, Instant, String)>,
}

impl StartGate {
    /// `Ok` when `exe` may start; `Err(message)` while its start check fails.
    fn allow(
        &mut self,
        exe: &Path,
        logs: &Path,
        check: &dyn Fn(&Path) -> StartCheck,
    ) -> Result<(), String> {
        if self.passed.as_deref() == Some(exe) {
            return Ok(());
        }
        if let Some((path, at, message)) = &self.failed {
            if path == exe && at.elapsed() < Duration::from_secs(60) {
                return Err(message.clone());
            }
        }
        let started = Instant::now();
        let verdict = check(exe);
        log_line(
            logs,
            &format!(
                "start check of {} took {} ms: {verdict:?}",
                exe.display(),
                started.elapsed().as_millis()
            ),
        );
        match start_check_message(&verdict) {
            None => {
                self.passed = Some(exe.to_path_buf());
                self.failed = None;
                Ok(())
            }
            Some(message) => {
                self.failed = Some((exe.to_path_buf(), Instant::now(), message.clone()));
                Err(message)
            }
        }
    }
}

/// One line in `logs\runtime.log` (start checks; capped at 1 MB, then a fresh file).
pub(crate) fn log_line(logs: &Path, line: &str) {
    use std::io::Write;
    if std::fs::create_dir_all(logs).is_err() {
        return;
    }
    let path = logs.join("runtime.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1024 * 1024) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "{secs} {line}");
    }
}

/// Message shown while the downloaded runtime fails its hash check.
pub const RUNTIME_DAMAGED: &str =
    "Some answer engine files are damaged. Open Components and choose Repair.";

/// Where the runtime check keeps its marker, and where it records a damaged installer copy.
struct CheckPlaces<'a> {
    /// `<data root>\state` (`None`: hash the installer's copy at every start).
    state_dir: Option<&'a Path>,
    /// The components folder (`None`: a damaged installer copy is not recorded).
    layout: Option<&'a Layout>,
}

impl RuntimeCheck {
    fn allow(
        &mut self,
        c: &Component,
        exe: &Path,
        app_dir: Option<&Path>,
        places: &CheckPlaces<'_>,
        keep_going: &dyn Fn() -> bool,
    ) -> Option<PathBuf> {
        if self.verified.as_deref() == Some(exe) {
            return Some(exe.to_path_buf());
        }
        if let Some((path, at)) = &self.failed {
            if path == exe && at.elapsed() < Duration::from_secs(60) {
                return None;
            }
        }
        let installed = app_dir
            .and_then(|app| server_files::installed_dir(c, app))
            .filter(|dir| exe.starts_with(dir));
        if let (Some(dir), Some(state)) = (&installed, places.state_dir) {
            if verified_marker_matches(state, dir) {
                self.failed = None;
                self.verified = Some(exe.to_path_buf());
                return Some(exe.to_path_buf());
            }
        }
        let dir = exe.parent()?;
        match server_files::verify_dir(dir, c, keep_going) {
            Ok(()) => {
                if let (Some(dir), Some(state)) = (&installed, places.state_dir) {
                    write_verified_marker(state, dir);
                }
                self.failed = None;
                self.verified = Some(exe.to_path_buf());
                Some(exe.to_path_buf())
            }
            Err(_) if !keep_going() => None,
            Err(bad) => {
                if let (Some(dir), Some(layout)) = (&installed, places.layout) {
                    // The downloaded copy is used instead, and Repair can fetch one.
                    server_files::record_damage(layout, dir, &bad);
                }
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
    let choose = |answers_asked: bool| {
        let history = tier::load_history(&rt.data_root);
        let (choice, next) = tier::choose_tier_by(&hw, &history, answers_asked, &gpu_denied);
        // "Not asked for" says nothing about this PC, and saving it would make an old processor
        // with a good graphics card lose its place on the card (the hysteresis reads this file).
        if hw.avx2 || answers_asked {
            let _ = tier::save_history(&rt.data_root, &next);
        }
        if let Ok(mut t) = rt.tier.lock() {
            *t = Some(choice.clone());
        }
        choice
    };
    let manifest = rt.manifest.clone();
    let layout = Layout::new(&rt.components_dir);
    // Plan 4.3: a processor without AVX2 runs answers only for a person who asked for them, and
    // on such a PC the answer model is there only when they did.
    let mut answers_asked = manifest
        .by_role(Role::Chat)
        .is_some_and(|c| !msd_components::remote::is_blocked(&c.id) && quick_ready(c, &layout));
    let mut choice = choose(answers_asked);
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
    let mut start_gate = StartGate::default();
    let state_dir = tier::state_dir(&rt.data_root);

    while !stopped(&rt) {
        let places = CheckPlaces {
            state_dir: Some(&state_dir),
            layout: Some(&layout),
        };
        // A component the signed manifest blocks is not started, and a running one stops
        // (plan 7.5). Nothing is blocked while the manifest key is the operator's pending step.
        let blocked = |role: Role| {
            manifest
                .by_role(role)
                .is_some_and(|c| msd_components::remote::is_blocked(&c.id))
        };
        let runtime_blocked = blocked(Role::Runtime);
        let (embed_blocked, chat_blocked) = (
            runtime_blocked || blocked(Role::Embed),
            runtime_blocked || blocked(Role::Chat),
        );
        if embed_blocked && take_and_stop(&rt.embed) {
            models().set_embedder(None);
        }
        if chat_blocked && take_and_stop(&rt.chat) {
            models().set_chat(None);
        }
        // A blocked reranker is no message: search works the same way without it.
        let rerank_blocked = runtime_blocked || blocked(Role::Rerank);
        if rerank_blocked && take_and_stop(&rt.rerank) {
            models().set_reranker(None);
        }
        let exe = manifest
            .by_role(Role::Runtime)
            .filter(|_| !runtime_blocked)
            .and_then(|c| {
                let exe = server_files::runtime_executable_in(c, &layout, app_dir.as_deref())?;
                runtime_check.allow(c, &exe, app_dir.as_deref(), &places, &|| !stopped(&rt))
            });
        if runtime_check.failed.is_some() {
            set_message(&rt, Some(RUNTIME_DAMAGED.into()));
        }
        // Plan 7.7: the import tables and `--version` before anything starts.
        let exe = match exe {
            Some(exe) if !stopped(&rt) => {
                match start_gate.allow(&exe, &logs, &startcheck::check_runtime) {
                    Ok(()) => Some(exe),
                    Err(message) => {
                        no_chat_from(&rt);
                        set_message(&rt, Some(message));
                        sleep_unless_stopped(&rt, Duration::from_secs(5));
                        continue;
                    }
                }
            }
            other => other,
        };
        let embed_c = manifest
            .by_role(Role::Embed)
            .filter(|c| !embed_blocked && quick_ready(c, &layout));
        let chat_c = manifest
            .by_role(Role::Chat)
            .filter(|c| !chat_blocked && quick_ready(c, &layout));
        // The answer model came or went: on a processor without AVX2 that changes the tier.
        if !hw.avx2 && chat_c.is_some() != answers_asked {
            answers_asked = chat_c.is_some();
            choice = choose(answers_asked);
        }
        if exe.is_none() && runtime_check.failed.is_none() {
            set_message(&rt, Some(STILL_DOWNLOADING.into()));
        }
        if embed_blocked || chat_blocked {
            set_message(&rt, Some(COMPONENT_BLOCKED.into()));
        }

        let safe_mode = env_on(SAFE_MODE_ENV);
        let chat_allowed =
            CHAT_ENABLED.load(Ordering::SeqCst) && !env_on(HEADLESS_ENV) && choice.tier != Tier::T0;
        if exe.is_none() || chat_c.is_none() || !chat_allowed {
            no_chat_from(&rt);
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
                // Answers come before the order of the results: when memory is short, the
                // reranker gives its part back, and loads again at a later search if both fit.
                let holder = Arc::downgrade(&rt);
                let make_room: MakeRoom = Arc::new(move |short_mb| {
                    let rerank = holder
                        .upgrade()
                        .and_then(|rt| rt.rerank.lock().ok().and_then(|r| r.clone()));
                    rerank.is_some_and(|r| r.give_way(short_mb))
                });
                server.set_make_room(Some(Arc::clone(&make_room)));
                let chat = Arc::new(LlamaChat::new(
                    Arc::clone(&server),
                    chat_model_id(c),
                    choice.tier.chat_ctx(),
                ));
                seed_prompt_speeds(&chat, &rt.data_root, &chat_model_id(c));
                if plan.benchmark.is_some() {
                    rt.benchmarking.store(true, Ordering::SeqCst);
                    chat.set_measuring(true);
                }
                models().set_chat(Some(chat.clone()));
                chat_not_expected();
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
                        Some(make_room),
                        Some(chat.as_ref()),
                        // A question comes first: the benchmark ends, nothing is stored, and the
                        // next start measures again.
                        &|| chat.is_asked() || stopped(&rt),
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
                chat.set_measuring(false);
                if choice.tier.eager_chat() && !safe_mode && !stopped(&rt) && !chat.is_warm() {
                    if let Err(message) = chat.warm_up() {
                        set_message(&rt, Some(message));
                        chat_retry_at = Instant::now() + Duration::from_secs(60);
                    }
                }
            }
        }

        // The reranker, when there is one: published at once, loaded in the background. It comes
        // last: at a first start the answer model is read from disk above to measure this PC, so
        // the reranker's file is not read at the same time.
        let have_rerank = rt.rerank.lock().map(|r| r.is_some()).unwrap_or(true);
        let rerank_c = manifest
            .by_role(Role::Rerank)
            .filter(|c| !rerank_blocked && choice.tier != Tier::T0 && quick_ready(c, &layout));
        if let (Some(exe), Some(c), false, false) = (&exe, rerank_c, have_rerank, stopped(&rt)) {
            let server = ManagedServer::new(ServerConfig {
                role: ServerRole::Rerank,
                exe: exe.clone(),
                model: layout.file_path(c),
                logs_dir: logs.clone(),
                ctx: 2048,
                threads: hw.rerank_threads(),
                preferred: Device::Cpu,
                gpu_name: None,
                pooling: None,
                model_mb: c.size / (1024 * 1024),
                health_timeout: Duration::from_secs(120),
                background: true,
            });
            models().set_reranker(Some(Arc::new(LlamaReranker::new(
                Arc::clone(&server),
                rerank_model_id(c),
            ))));
            if let Ok(mut slot) = rt.rerank.lock() {
                *slot = Some(Arc::clone(&server));
            }
            if choice.tier.eager_rerank() {
                // On its own thread; a failure shows up as "fast mode" and is tried again later.
                let _ = server.ensure_running_until(&|| true);
            }
        }

        if let Some(server) = rt.rerank.lock().ok().and_then(|r| r.clone()) {
            let idle = Duration::from_secs(choice.tier.chat_idle_unload_mins() * 60);
            if !choice.tier.eager_rerank() && server.is_running() && server.idle_for() > idle {
                server.stop();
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
        }
        sleep_unless_stopped(&rt, Duration::from_secs(5));
    }
}

/// The stored benchmark's prompt speeds (per device) start the slot-free window after a Stop
/// before this session measures its own.
fn seed_prompt_speeds(chat: &LlamaChat, data_root: &Path, model_id: &str) {
    let Some(file) = bench::load(data_root) else {
        return;
    };
    for r in file.results.iter().filter(|r| r.model_id == model_id) {
        let device = if r.device == "gpu" {
            Device::Gpu(r.runtime_device.clone())
        } else {
            Device::Cpu
        };
        chat.seed_prompt_speed(&device, f64::from(r.pp_tps));
        if !device.is_gpu() {
            // One prompt batch about 1.5 s on this processor, so a Stop returns in time (R3-N6).
            chat.server()
                .set_cpu_chat_batch(Some(crate::launch::cpu_chat_batch_for(f64::from(r.pp_tps))));
        }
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
///
/// `published` is the chat that answers questions, planned on `gpu`: the GPU half runs on its
/// server, which stays loaded. A question that comes meanwhile gets that model as soon as it can
/// answer. Loading a copy of its own for the measurement cost the first question a second load
/// and a second compilation of the GPU's programs: 80 s in all on the reference PC.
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
    make_room: Option<MakeRoom>,
    published: Option<&LlamaChat>,
    give_way: &dyn Fn() -> bool,
) -> BenchFile {
    let own_server = |device: &Device, name: Option<String>| {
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
        server.set_make_room(make_room.clone());
        server
    };
    let measure = |device: &Device,
                   name: Option<String>,
                   published: Option<&LlamaChat>|
     -> Option<(BenchResult, String)> {
        let server = match published {
            Some(chat) => Arc::clone(chat.server()),
            None => own_server(device, name),
        };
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
        let warm = match published {
            // A waiting question needs this load and these pipelines too, so neither is given up.
            Some(answers) => answers.warm_up().map(|()| !give_way()),
            None => chat.warm_up_until(give_way),
        };
        let result = match warm {
            Ok(true) => {
                Some(chat.stream_measured_until(&messages, &params, give_way, &mut |_| true))
            }
            _ => None,
        };
        let actual = server.status().1;
        if published.is_none() {
            // Also after a load that was given up: it ends now and frees its memory.
            server.stop();
        }
        let (outcome, timings) = result?.ok()?;
        if outcome.cancelled {
            return None;
        }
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
    let gpu_run = measure(gpu, gpu_name, published);
    let cpu_run = if give_way() {
        None
    } else {
        measure(&Device::Cpu, None, None)
    };
    if give_way() {
        // Half a comparison decides nothing.
        return BenchFile {
            results: Vec::new(),
            chosen: String::new(),
        };
    }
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
            (
                crate::supervisor::SEARCH_CRASHED.to_string(),
                "search_crashed",
            ),
            (STILL_DOWNLOADING.to_string(), "downloading"),
            (RUNTIME_DAMAGED.to_string(), "damaged"),
            (MISSING_VC_RUNTIME.to_string(), "missing_vc_runtime"),
            (START_CHECK_FAILED.to_string(), "start_failed"),
            (COMPONENT_BLOCKED.to_string(), "component_blocked"),
            (StartError::Stopped.user_message(), "stopped"),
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
        let none = CheckPlaces {
            state_dir: None,
            layout: None,
        };
        let mut check = RuntimeCheck::default();
        assert_eq!(
            check.allow(&c, &dir.join(&exe_name), None, &none, &|| true),
            None
        );
        assert!(check.failed.is_some());
        // Within a minute it is not hashed again.
        assert_eq!(
            check.allow(&c, &dir.join(&exe_name), None, &none, &|| true),
            None
        );
        // The installer's copy in the app folder is trusted on the marker of this app version;
        // without it (an install or an update) it is hashed, and a bad one is recorded.
        let app = dir.join("app");
        let installed = server_files::installed_dir(&c, &app).unwrap();
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join(&exe_name), b"not the pinned server").unwrap();
        let state = dir.join("state");
        let layout = Layout::new(dir.join("components"));
        let places = CheckPlaces {
            state_dir: Some(&state),
            layout: Some(&layout),
        };
        let mut fresh = RuntimeCheck::default();
        assert_eq!(
            fresh.allow(&c, &installed.join(&exe_name), Some(&app), &places, &|| {
                true
            }),
            None
        );
        // The damage note makes the app use the downloaded copy (and Verify offers a download).
        assert!(layout
            .root
            .join("runtime")
            .join(".installed-copy-damaged.json")
            .is_file());
        // The marker of this version: trusted without hashing (sizes were checked before).
        write_verified_marker(&state, &installed);
        let mut trusted = RuntimeCheck::default();
        assert!(trusted
            .allow(&c, &installed.join(&exe_name), Some(&app), &places, &|| {
                true
            })
            .is_some());
        // An update changes the version in the marker: hashed again.
        let old = VerifiedMarker {
            app_version: "0.0.0-old".into(),
            dir: installed.display().to_string(),
        };
        std::fs::write(
            state.join(VERIFIED_MARKER),
            serde_json::to_string(&old).unwrap(),
        )
        .unwrap();
        assert!(!verified_marker_matches(&state, &installed));
        let mut updated = RuntimeCheck::default();
        assert_eq!(
            updated.allow(&c, &installed.join(&exe_name), Some(&app), &places, &|| {
                true
            }),
            None
        );
        // The real pinned build passes (when this PC has it), and as an installer copy it
        // leaves this version's marker.
        let real = Path::new(r"D:\msd-dev-data\components\runtime\llama-b13465");
        if real.join(&exe_name).is_file() {
            let mut ok = RuntimeCheck::default();
            assert!(ok
                .allow(&c, &real.join(&exe_name), None, &none, &|| true)
                .is_some());
            assert!(ok.failed.is_none());
            let as_app = real.parent().unwrap().parent().unwrap();
            let real_state = dir.join("real-state");
            let mut first = RuntimeCheck::default();
            assert!(first
                .allow(
                    &c,
                    &real.join(&exe_name),
                    Some(as_app),
                    &CheckPlaces {
                        state_dir: Some(&real_state),
                        layout: None
                    },
                    &|| true
                )
                .is_some());
            assert!(verified_marker_matches(&real_state, real));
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
    fn the_extra_gpu_denylist_joins_the_compiled_one() {
        let gpu = msd_types::api::GpuInfo {
            name: "Test GPU".into(),
            vendor_id: 0x1234,
            discrete: true,
            ..Default::default()
        };
        assert!(!gpu_denied(&gpu));
        set_gpu_deny_check(Some(Arc::new(|g| g.vendor_id == 0x1234)));
        assert!(gpu_denied(&gpu));
        set_gpu_deny_check(None);
        assert!(!gpu_denied(&gpu));
    }

    #[test]
    fn status_without_a_runtime() {
        shutdown();
        let s = status();
        assert_eq!(s.chat, "stopped");
        assert!(running_pids().is_empty());
    }
}
