//! Restart policy (plan 4.3) and the managed server that applies it.
//!
//! Crash or hang → restart with backoff 1, 2, 4 s. Two GPU crashes within 10 min → CPU,
//! remembered. A lost device → CPU immediately. A GPU load that exits or never gets healthy is
//! treated like a lost device: CPU at once, for the rest of the session (remembered only when
//! RAM was not short, because a load that ran out of memory says nothing about the GPU). Three
//! CPU crashes → search only. Search never depends on the chat server.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::host;
use crate::http;
use crate::launch::{chat_batch, free_port, random_key, Device, LaunchPlan, ServerRole};
use crate::memory::{self, Guard};
use crate::server::{ServerProcess, SpawnSpec, StartError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatBackend {
    Gpu,
    Cpu,
    SearchOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorAction {
    Restart {
        after_secs: u64,
        backend: ChatBackend,
    },
    SearchOnly,
}

#[derive(Debug, Clone)]
pub struct Supervisor {
    pub gpu_crashes_in_10_min: u32,
    pub cpu_crashes_in_10_min: u32,
    pub attempt: u32,
    pub backend: ChatBackend,
    gpu_crash_times: Vec<Instant>,
    cpu_crash_times: Vec<Instant>,
    gave_up_at: Option<Instant>,
}

/// Crashes closer together than this count as one series.
const CRASH_WINDOW: Duration = Duration::from_secs(600);
/// How long a server that kept crashing is left alone. Then it may be tried again: the app stays
/// open for weeks, and what made it crash (a driver, too little memory) can be gone.
pub const CRASH_REST: Duration = Duration::from_secs(600);

impl Default for Supervisor {
    fn default() -> Self {
        Self {
            gpu_crashes_in_10_min: 0,
            cpu_crashes_in_10_min: 0,
            attempt: 0,
            backend: ChatBackend::Gpu,
            gpu_crash_times: Vec::new(),
            cpu_crash_times: Vec::new(),
            gave_up_at: None,
        }
    }
}

impl Supervisor {
    pub fn starting_on(backend: ChatBackend) -> Self {
        Self {
            backend,
            ..Self::default()
        }
    }

    pub fn on_crash(&mut self) -> SupervisorAction {
        self.on_crash_at(Instant::now())
    }

    pub fn on_crash_at(&mut self, now: Instant) -> SupervisorAction {
        match self.backend {
            ChatBackend::Gpu => {
                self.gpu_crash_times
                    .retain(|t| now.duration_since(*t) < CRASH_WINDOW);
                self.gpu_crash_times.push(now);
                self.gpu_crashes_in_10_min = self.gpu_crash_times.len() as u32;
                if force_cpu_after_gpu_crashes(self.gpu_crashes_in_10_min) {
                    self.switch_to_cpu()
                } else {
                    let wait = restart_backoff_secs(self.attempt);
                    self.attempt = self.attempt.saturating_add(1);
                    SupervisorAction::Restart {
                        after_secs: wait,
                        backend: ChatBackend::Gpu,
                    }
                }
            }
            ChatBackend::Cpu => {
                self.cpu_crash_times
                    .retain(|t| now.duration_since(*t) < CRASH_WINDOW);
                self.cpu_crash_times.push(now);
                self.cpu_crashes_in_10_min = self.cpu_crash_times.len() as u32;
                if search_only_after_cpu_crashes(self.cpu_crashes_in_10_min) {
                    self.backend = ChatBackend::SearchOnly;
                    self.gave_up_at = Some(now);
                    SupervisorAction::SearchOnly
                } else {
                    let wait = restart_backoff_secs(self.attempt);
                    self.attempt = self.attempt.saturating_add(1);
                    SupervisorAction::Restart {
                        after_secs: wait,
                        backend: ChatBackend::Cpu,
                    }
                }
            }
            ChatBackend::SearchOnly => SupervisorAction::SearchOnly,
        }
    }

    /// A lost GPU device (VK_ERROR_DEVICE_LOST, driver reset): CPU right away.
    pub fn on_device_lost(&mut self) -> SupervisorAction {
        if self.backend == ChatBackend::SearchOnly {
            return SupervisorAction::SearchOnly;
        }
        self.switch_to_cpu()
    }

    fn switch_to_cpu(&mut self) -> SupervisorAction {
        self.backend = ChatBackend::Cpu;
        self.attempt = 0;
        SupervisorAction::Restart {
            after_secs: restart_backoff_secs(0),
            backend: ChatBackend::Cpu,
        }
    }

    /// Whether the server may start: always, except for [`CRASH_REST`] after it was given up on.
    /// After that rest it starts on the processor with a clean count.
    pub fn may_start_at(&mut self, now: Instant) -> bool {
        if self.backend != ChatBackend::SearchOnly {
            return true;
        }
        if let Some(at) = self.gave_up_at {
            if now.duration_since(at) < CRASH_REST {
                return false;
            }
        }
        *self = Self::starting_on(ChatBackend::Cpu);
        true
    }

    /// A healthy start resets the backoff (not the crash counters).
    pub fn on_healthy(&mut self) {
        self.attempt = 0;
    }

    pub fn search_available(&self) -> bool {
        true
    }
}

pub fn restart_backoff_secs(attempt: u32) -> u64 {
    match attempt {
        0 => 1,
        1 => 2,
        _ => 4,
    }
}

pub fn force_cpu_after_gpu_crashes(crashes_in_10_min: u32) -> bool {
    crashes_in_10_min >= 2
}

pub fn search_only_after_cpu_crashes(crashes: u32) -> bool {
    crashes >= 3
}

// ---------------------------------------------------------------------------------------------
// Managed server.
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub role: ServerRole,
    pub exe: PathBuf,
    pub model: PathBuf,
    pub logs_dir: PathBuf,
    pub ctx: u32,
    pub threads: u32,
    /// GPU device id (for example `Vulkan0`) or CPU.
    pub preferred: Device,
    /// DXGI adapter name for the GPU memory guard.
    pub gpu_name: Option<String>,
    pub pooling: Option<String>,
    pub model_mb: u64,
    pub health_timeout: Duration,
    pub background: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerStatus {
    Stopped,
    Starting,
    Ready,
    Failed,
    SearchOnly,
}

impl ServerStatus {
    pub fn key(self) -> &'static str {
        match self {
            ServerStatus::Stopped => "stopped",
            ServerStatus::Starting => "starting",
            ServerStatus::Ready => "ready",
            ServerStatus::Failed => "failed",
            ServerStatus::SearchOnly => "search-only",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Endpoint {
    pub port: u16,
    pub api_key: String,
    pub generation: u64,
    pub device: Device,
    /// Logical batch the server reads prompts in (a Stop is noticed between batches).
    pub batch: u32,
}

impl Endpoint {
    fn of(proc: &ServerProcess, generation: u64) -> Self {
        Self {
            port: proc.port,
            api_key: proc.api_key.clone(),
            generation,
            device: proc.device.clone(),
            batch: proc.batch,
        }
    }
}

/// One model load that callers may stop waiting for ([`ManagedServer::ensure_running_until`]).
#[derive(Default)]
struct LoadTicket {
    result: Mutex<Option<Result<Endpoint, String>>>,
    done: Condvar,
}

struct State {
    proc: Option<ServerProcess>,
    policy: Supervisor,
    device: Device,
    generation: u64,
    last_used: Instant,
    status: ServerStatus,
    message: Option<String>,
    /// Set when two GPU crashes or a lost device moved this server to the CPU.
    forced_cpu: bool,
    pending_backoff: u64,
    /// DXGI adapter name for the GPU memory guard (follows `device`).
    gpu_name: Option<String>,
    /// The CPU switch should outlive this session (saved in the tier history).
    remember_cpu: bool,
    /// What the memory guard said before the last load.
    last_guard: Option<Guard>,
}

/// Free RAM in MB, `None` when unknown. Tests replace the real probe.
pub type RamProbe = Arc<dyn Fn() -> Option<u64> + Send + Sync>;

/// Frees memory for a load that is this many MB short; `false` when that is not possible.
pub type MakeRoom = Arc<dyn Fn(u64) -> bool + Send + Sync>;

/// A server that gave its memory to another one does not load again for this long, so that the
/// other one has finished loading and the free memory says the truth.
const GAVE_WAY: Duration = Duration::from_secs(60);

pub struct ManagedServer {
    pub cfg: ServerConfig,
    state: Mutex<State>,
    start_lock: Mutex<()>,
    ram_probe: Mutex<Option<RamProbe>>,
    /// Asked once before a load is refused for lack of memory.
    make_room: Mutex<Option<MakeRoom>>,
    /// When this server last gave its memory to another one ([`ManagedServer::give_way`]).
    gave_way: Mutex<Option<Instant>>,
    /// AC or battery (tests replace the real probe).
    power_probe: Mutex<Option<host::PowerProbe>>,
    /// The load a stopped question left running, so the next question waits for it.
    loading: Mutex<Option<Arc<LoadTicket>>>,
    /// Bumped by [`ManagedServer::stop`]: a load that started before ends at once.
    stop_epoch: AtomicU64,
    /// Logical batch for the next start instead of the device default (measurements).
    batch_override: Mutex<Option<u32>>,
    /// The processor's chat batch from its measured prompt speed (`cpu_chat_batch_for`).
    cpu_chat_batch: Mutex<Option<u32>>,
}

impl ManagedServer {
    pub fn new(cfg: ServerConfig) -> Arc<Self> {
        let backend = if cfg.preferred.is_gpu() {
            ChatBackend::Gpu
        } else {
            ChatBackend::Cpu
        };
        let device = cfg.preferred.clone();
        let gpu_name = cfg.gpu_name.clone();
        Arc::new(Self {
            cfg,
            state: Mutex::new(State {
                proc: None,
                policy: Supervisor::starting_on(backend),
                device,
                generation: 0,
                last_used: Instant::now(),
                status: ServerStatus::Stopped,
                message: None,
                forced_cpu: false,
                pending_backoff: 0,
                gpu_name,
                remember_cpu: false,
                last_guard: None,
            }),
            start_lock: Mutex::new(()),
            ram_probe: Mutex::new(None),
            make_room: Mutex::new(None),
            gave_way: Mutex::new(None),
            power_probe: Mutex::new(None),
            loading: Mutex::new(None),
            stop_epoch: AtomicU64::new(0),
            batch_override: Mutex::new(None),
            cpu_chat_batch: Mutex::new(None),
        })
    }

    /// The processor's chat batch for the next start, sized from its prompt speed (R3-N6).
    pub fn set_cpu_chat_batch(&self, batch: Option<u32>) {
        if let Ok(mut slot) = self.cpu_chat_batch.lock() {
            *slot = batch;
        }
    }

    /// The `-b` a start on `device` uses: an override, else the measured processor batch, else
    /// the device default.
    pub fn batch_for(&self, device: &Device) -> Option<u32> {
        let forced = self.batch_override.lock().ok().and_then(|b| *b);
        let measured = self.cpu_chat_batch.lock().ok().and_then(|b| *b);
        forced.or_else(|| {
            chat_batch(self.cfg.role, device).map(|default| measured.unwrap_or(default))
        })
    }

    /// Use this logical batch (`-b`) from the next start on instead of the device default
    /// (measurements compare batch sizes); `None` restores the default.
    pub fn set_batch_override(&self, batch: Option<u32>) {
        if let Ok(mut slot) = self.batch_override.lock() {
            *slot = batch;
        }
    }

    /// The running server's endpoint without starting anything.
    fn live_endpoint(&self) -> Option<Endpoint> {
        let mut guard = self.lock();
        let st = &mut *guard;
        let generation = st.generation;
        let proc = st.proc.as_mut()?;
        if !proc.is_alive() {
            return None;
        }
        let ep = Endpoint::of(proc, generation);
        st.last_used = Instant::now();
        Some(ep)
    }

    /// Like [`ManagedServer::ensure_running`], but `cancelled` (polled every
    /// [`http::CANCEL_POLL`]) gives control back while the model loads: `Ok(None)`.
    ///
    /// The load itself keeps going on its own thread, and the next question uses it (or waits
    /// for it) instead of starting over: loading is the slow part (5 to 60 s, minutes on a slow
    /// laptop), the memory is already committed, and Stop means "stop this answer", not "unload
    /// the model". An unused model still unloads after the idle time, and [`ManagedServer::stop`]
    /// (shutdown, remove, move) ends the load at once.
    pub fn ensure_running_until(
        self: &Arc<Self>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Endpoint>, String> {
        if let Some(ep) = self.live_endpoint() {
            return Ok(Some(ep));
        }
        let ticket = {
            let mut slot = self.loading.lock().unwrap_or_else(|e| e.into_inner());
            match slot.as_ref() {
                Some(t) => Arc::clone(t),
                None => {
                    let ticket = Arc::new(LoadTicket::default());
                    let me = Arc::clone(self);
                    let mine = Arc::clone(&ticket);
                    let spawned = std::thread::Builder::new()
                        .name("msd-runtime-load".into())
                        .spawn(move || {
                            let result = me.ensure_running();
                            if let Ok(mut r) = mine.result.lock() {
                                *r = Some(result);
                            }
                            mine.done.notify_all();
                            let mut slot = me.loading.lock().unwrap_or_else(|e| e.into_inner());
                            if slot.as_ref().is_some_and(|t| Arc::ptr_eq(t, &mine)) {
                                *slot = None;
                            }
                        });
                    if spawned.is_err() {
                        drop(slot);
                        return self.ensure_running().map(Some);
                    }
                    *slot = Some(Arc::clone(&ticket));
                    ticket
                }
            }
        };
        let mut result = ticket.result.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(r) = result.as_ref() {
                return r.clone().map(Some);
            }
            if cancelled() {
                return Ok(None);
            }
            result = match ticket.done.wait_timeout(result, http::CANCEL_POLL) {
                Ok((r, _)) => r,
                Err(e) => e.into_inner().0,
            };
        }
    }

    /// A load is running on its own thread (a question stopped while it loaded).
    pub fn loading(&self) -> bool {
        self.loading
            .lock()
            .map(|slot| slot.is_some())
            .unwrap_or(false)
    }

    /// Replace the power-source probe (tests), or restore the real one with `None`.
    pub fn set_power_probe(&self, probe: Option<host::PowerProbe>) {
        if let Ok(mut slot) = self.power_probe.lock() {
            *slot = probe;
        }
    }

    fn ac_power(&self) -> Option<bool> {
        let probe = self.power_probe.lock().ok().and_then(|p| p.clone());
        match probe {
            Some(probe) => probe(),
            None => host::on_ac_power(),
        }
    }

    fn stopped_since(&self, epoch: u64) -> bool {
        self.stop_epoch.load(Ordering::SeqCst) != epoch
    }

    /// Sleep `secs`, waking early when [`ManagedServer::stop`] is called. False when stopped.
    fn backoff(&self, secs: u64, epoch: u64) -> bool {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            if self.stopped_since(epoch) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        !self.stopped_since(epoch)
    }

    /// The load was stopped on purpose: no crash is counted.
    fn stopped_load(&self) -> String {
        let mut st = self.lock();
        st.status = ServerStatus::Stopped;
        st.message = None;
        crate::server::STOPPED.to_string()
    }

    /// Record a GPU incident (vendor, device, driver and the display driver resets of the last
    /// few minutes) on a thread of its own, so the restart does not wait for the event log.
    fn note_gpu_incident(&self, cause: &'static str) {
        let gpu = self.lock().gpu_name.clone();
        self.spawn_incident(gpu, cause);
    }

    fn note_gpu_incident_locked(&self, st: &State, cause: &'static str) {
        self.spawn_incident(st.gpu_name.clone(), cause);
    }

    fn spawn_incident(&self, gpu: Option<String>, cause: &'static str) {
        let logs = self.cfg.logs_dir.clone();
        let _ = std::thread::Builder::new()
            .name("msd-gpu-incident".into())
            .spawn(move || {
                host::record_gpu_incident(&logs, cause, gpu.as_deref());
            });
    }

    /// Background servers drop to idle priority while the person types (plan 4.3). Does
    /// nothing for in-app answers, which keep normal priority.
    pub fn set_background_priority(&self, priority: host::Priority) {
        if !self.cfg.background {
            return;
        }
        let mut st = self.lock();
        if let Some(proc) = st.proc.as_mut() {
            if proc.is_alive() {
                let _ = proc.set_priority(priority);
            }
        }
    }

    /// Priority class and EcoQoS of the running process (tests, diagnostics).
    pub fn process_qos(&self) -> Option<(Option<host::Priority>, Option<bool>)> {
        let st = self.lock();
        st.proc.as_ref().map(|p| (p.priority(), p.eco_qos()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The running server's endpoint, starting (or restarting) it first if needed. Blocks while
    /// the model loads.
    pub fn ensure_running(&self) -> Result<Endpoint, String> {
        let _one_start = self.start_lock.lock().unwrap_or_else(|e| e.into_inner());
        let epoch = self.stop_epoch.load(Ordering::SeqCst);
        let mut backoff = 0;
        let mut incident = None;
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            if let Some(proc) = st.proc.as_mut() {
                if proc.is_alive() {
                    let ep = Endpoint::of(proc, st.generation);
                    st.last_used = Instant::now();
                    return Ok(ep);
                }
                // It died since the last use.
                let lost = proc.tail.device_lost();
                if proc.device.is_gpu() {
                    incident = Some(if lost { "device_lost" } else { "gpu_crash" });
                }
                st.proc = None;
                let crash = self.apply_crash(st, lost);
                if let Some(cause) = incident {
                    self.note_gpu_incident_locked(st, cause);
                }
                backoff = crash?;
            }
            if st.status == ServerStatus::SearchOnly && !st.policy.may_start_at(Instant::now()) {
                return Err(st
                    .message
                    .clone()
                    .unwrap_or_else(|| crashed_text(self.cfg.role).into()));
            }
            backoff = backoff.max(std::mem::take(&mut st.pending_backoff));
            st.status = ServerStatus::Starting;
        }
        if backoff > 0 && !self.backoff(backoff, epoch) {
            return Err(self.stopped_load());
        }
        let mut last_error = String::new();
        for _ in 0..4 {
            if self.stopped_since(epoch) {
                return Err(self.stopped_load());
            }
            let device = self.lock().device.clone();
            let device = match self.guard(&device) {
                Ok(d) => d,
                Err(message) => {
                    let mut st = self.lock();
                    st.status = ServerStatus::Failed;
                    st.message = Some(message.clone());
                    return Err(message);
                }
            };
            match self.spawn_on(&device, epoch) {
                Ok(proc) => {
                    let mut st = self.lock();
                    if self.stopped_since(epoch) {
                        // Stopped just as it became healthy.
                        drop(st);
                        drop(proc);
                        return Err(self.stopped_load());
                    }
                    st.policy.on_healthy();
                    st.generation += 1;
                    st.device = device.clone();
                    st.status = ServerStatus::Ready;
                    st.message = None;
                    st.last_used = Instant::now();
                    let ep = Endpoint::of(&proc, st.generation);
                    st.proc = Some(proc);
                    return Ok(ep);
                }
                Err(StartError::Stopped) => return Err(self.stopped_load()),
                Err(StartError::Exited {
                    port_in_use: true, ..
                }) => continue,
                Err(
                    e @ (StartError::Blocked(_)
                    | StartError::MissingDll(_)
                    | StartError::NotInstalled),
                ) => {
                    let message = e.user_message();
                    let mut st = self.lock();
                    st.status = ServerStatus::Failed;
                    st.message = Some(message.clone());
                    return Err(message);
                }
                Err(e) => {
                    last_error = e.user_message();
                    // A GPU load that exits (out of memory, driver fault) or never gets healthy
                    // is a lost GPU: the CPU next, not another GPU try.
                    let gpu_load_failed = device.is_gpu()
                        && matches!(e, StartError::Exited { .. } | StartError::Timeout(_));
                    let ram_ok = !gpu_load_failed || self.ram_ok_for_cpu();
                    if device.is_gpu() {
                        self.note_gpu_incident(if e.gpu_lost() {
                            "device_lost"
                        } else {
                            "gpu_load_failed"
                        });
                    }
                    let mut st = self.lock();
                    let wait = self.apply_crash(&mut st, e.gpu_lost() || gpu_load_failed)?;
                    if gpu_load_failed && st.forced_cpu {
                        st.remember_cpu = ram_ok;
                    }
                    drop(st);
                    if !self.backoff(wait, epoch) {
                        return Err(self.stopped_load());
                    }
                }
            }
        }
        let mut st = self.lock();
        st.status = ServerStatus::Failed;
        st.message = Some(last_error.clone());
        Err(last_error)
    }

    /// Record a crash; returns the backoff or an error once the policy gives up.
    fn apply_crash(&self, st: &mut State, device_lost: bool) -> Result<u64, String> {
        let was_gpu = st.device.is_gpu();
        let action = if device_lost && was_gpu {
            st.policy.on_device_lost()
        } else {
            st.policy.on_crash()
        };
        match action {
            SupervisorAction::Restart {
                after_secs,
                backend,
            } => {
                if backend == ChatBackend::Cpu && was_gpu {
                    st.device = Device::Cpu;
                    st.forced_cpu = true;
                    st.remember_cpu = true;
                }
                Ok(after_secs)
            }
            SupervisorAction::SearchOnly => {
                let message = crashed_text(self.cfg.role).to_string();
                st.status = ServerStatus::SearchOnly;
                st.message = Some(message.clone());
                Err(message)
            }
        }
    }

    /// Replace the free-RAM probe (tests), or restore the real one with `None`.
    pub fn set_ram_probe(&self, probe: Option<RamProbe>) {
        if let Ok(mut slot) = self.ram_probe.lock() {
            *slot = probe;
        }
    }

    /// Stop this server because another model is `short_mb` short of memory. `false`, and nothing
    /// stops, when it holds none or less than that. A load in progress counts, and has ended when
    /// this returns.
    pub fn give_way(&self, short_mb: u64) -> bool {
        // The file and about as much for its work: 315 MB measured for the 157 MB reranker.
        let holds_mb = self.cfg.model_mb * 2;
        if short_mb > holds_mb || !(self.is_running() || self.loading()) {
            return false;
        }
        if let Ok(mut at) = self.gave_way.lock() {
            *at = Some(Instant::now());
        }
        self.stop();
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.loading() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    /// What to stop when this model does not fit in memory (answers come before the reranker).
    pub fn set_make_room(&self, make_room: Option<MakeRoom>) {
        if let Ok(mut slot) = self.make_room.lock() {
            *slot = make_room;
        }
    }

    fn available_ram_mb(&self) -> Option<u64> {
        let probe = self.ram_probe.lock().ok().and_then(|p| p.clone());
        match probe {
            Some(probe) => probe(),
            None => msd_hw::available_ram_mb(),
        }
    }

    /// Whether free RAM would let this model load on the CPU now.
    fn ram_ok_for_cpu(&self) -> bool {
        memory::check(
            self.cfg.model_mb,
            self.cfg.ctx,
            None,
            self.available_ram_mb(),
        ) == Guard::Ok
    }

    /// Memory guard: may move a GPU load to the CPU, or refuse.
    fn guard(&self, device: &Device) -> Result<Device, String> {
        let gave_way = self.gave_way.lock().ok().and_then(|at| *at);
        if gave_way.is_some_and(|at| at.elapsed() < GAVE_WAY) {
            return Err(low_memory_message());
        }
        let mut verdict = self.guard_verdict(device);
        if let Err(Guard::RamLow {
            available_mb,
            needed_mb,
        }) = &verdict
        {
            let short_mb = needed_mb.saturating_sub(*available_mb);
            let make_room = self.make_room.lock().ok().and_then(|m| m.clone());
            if make_room.is_some_and(|free| free(short_mb)) {
                verdict = self.guard_verdict(device);
            }
        }
        if let Err(Guard::RamLow {
            available_mb,
            needed_mb,
        }) = &verdict
        {
            // The reranker is refused without a word in the window; the local log has the reason.
            crate::models::log_line(
                &self.cfg.logs_dir,
                &format!(
                    "{} not loaded: needs {needed_mb} MB of free memory, {available_mb} MB free",
                    self.cfg.role.key()
                ),
            );
        }
        let mut st = self.lock();
        st.last_guard = Some(match &verdict {
            Ok(_) => Guard::Ok,
            Err(g) => g.clone(),
        });
        verdict.map_err(|_| low_memory_message())
    }

    fn guard_verdict(&self, device: &Device) -> Result<Device, Guard> {
        // Search by meaning needs the embedding server; the others give way when memory is short.
        if !matches!(self.cfg.role, ServerRole::Chat | ServerRole::Rerank) {
            return Ok(device.clone());
        }
        let available = self.available_ram_mb();
        let gpu_name = self.lock().gpu_name.clone();
        let gpu = match (device, &gpu_name) {
            (Device::Gpu(_), Some(name)) => {
                msd_hw::probe::gpus().into_iter().find(|g| &g.name == name)
            }
            _ => None,
        };
        let on_gpu = device.is_gpu();
        match memory::check(
            self.cfg.model_mb,
            self.cfg.ctx,
            gpu.as_ref().filter(|_| on_gpu),
            available,
        ) {
            Guard::Ok => Ok(device.clone()),
            Guard::GpuFull => match memory::check(self.cfg.model_mb, self.cfg.ctx, None, available)
            {
                Guard::Ok => Ok(Device::Cpu),
                other => Err(other),
            },
            low @ Guard::RamLow { .. } => Err(low),
        }
    }

    fn spawn_on(&self, device: &Device, epoch: u64) -> Result<ServerProcess, StartError> {
        let port = free_port().map_err(|e| StartError::Io(e.to_string()))?;
        let plan = LaunchPlan {
            role: self.cfg.role,
            model_file: String::new(),
            ctx: self.cfg.ctx,
            // On battery a server that starts gets max(2, threads / 2) (plan 4.3).
            threads: host::threads_for(self.cfg.threads, self.ac_power()),
            device: device.clone(),
            port,
            api_key: random_key(),
            pooling: self.cfg.pooling.clone(),
            ubatch: None,
            batch: self.batch_for(device),
        };
        let mut proc = ServerProcess::spawn(SpawnSpec {
            exe: &self.cfg.exe,
            model: &self.cfg.model,
            logs_dir: &self.cfg.logs_dir,
            plan,
            background: self.cfg.background,
        })?;
        proc.wait_healthy_until(self.cfg.health_timeout, &|| self.stopped_since(epoch))?;
        Ok(proc)
    }

    /// Use `device` from the next start on (for example after the benchmark). A running
    /// process on another device is stopped, so the next question starts on the new device.
    /// A forced CPU switch (GPU crashes, lost device) is never undone here.
    pub fn set_preferred(&self, device: Device, gpu_name: Option<String>) {
        let mut st = self.lock();
        if (st.forced_cpu && device.is_gpu()) || st.device == device {
            return;
        }
        st.policy.backend = if device.is_gpu() {
            ChatBackend::Gpu
        } else {
            ChatBackend::Cpu
        };
        st.device = device;
        st.gpu_name = gpu_name;
        if let Some(mut proc) = st.proc.take() {
            proc.kill();
            st.status = ServerStatus::Stopped;
        }
    }

    /// A request on `generation` failed. A dead process is restarted on the next use; a live
    /// but stuck one is killed so the next use starts fresh.
    pub fn report_failure(&self, generation: u64) {
        let mut st = self.lock();
        if st.generation != generation {
            return;
        }
        if let Some(proc) = st.proc.as_mut() {
            if !proc.is_alive() {
                return;
            }
            let probe = http::Request::get("/health")
                .key(&proc.api_key)
                .timeout(Duration::from_secs(2));
            let healthy = http::send(proc.port, &probe).is_ok_and(|r| r.status == 200);
            if !healthy {
                proc.kill();
            }
        }
    }

    /// Kill the process (for example a slot still busy 2 s after Stop). The next use restarts
    /// it without counting a crash.
    pub fn restart(&self) {
        let mut st = self.lock();
        if let Some(mut proc) = st.proc.take() {
            proc.kill();
        }
        st.status = ServerStatus::Stopped;
    }

    /// Stop and forget (idle unload, shutdown, remove, move). A load in progress ends at once.
    pub fn stop(&self) {
        self.stop_epoch.fetch_add(1, Ordering::SeqCst);
        self.restart();
    }

    pub fn touch(&self) {
        self.lock().last_used = Instant::now();
    }

    pub fn idle_for(&self) -> Duration {
        self.lock().last_used.elapsed()
    }

    pub fn is_running(&self) -> bool {
        let mut st = self.lock();
        st.proc.as_mut().is_some_and(|p| p.is_alive())
    }

    pub fn status(&self) -> (ServerStatus, Device, Option<String>) {
        let mut st = self.lock();
        let alive = st.proc.as_mut().is_some_and(|p| p.is_alive());
        let status = match st.status {
            ServerStatus::Ready if !alive => ServerStatus::Stopped,
            other => other,
        };
        (status, st.device.clone(), st.message.clone())
    }

    pub fn forced_cpu(&self) -> bool {
        self.lock().forced_cpu
    }

    /// The CPU switch should be saved for the next start (two GPU crashes, a lost device, or a
    /// GPU load failure while RAM was fine). A GPU load that failed while RAM was short only
    /// moves this session to the CPU.
    pub fn forced_cpu_remembered(&self) -> bool {
        let st = self.lock();
        st.forced_cpu && st.remember_cpu
    }

    /// What the memory guard decided before the last load attempt (`None` before the first).
    pub fn last_guard(&self) -> Option<Guard> {
        self.lock().last_guard.clone()
    }

    /// Load counter: it grows by one each time a process becomes healthy.
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// Process id of the running child (tests and diagnostics).
    pub fn pid(&self) -> Option<u32> {
        self.lock().proc.as_ref().map(|p| p.pid())
    }
}

/// Status message after repeated crashes.
pub const CRASHED: &str =
    "Answers stopped after repeated crashes. Search and assistants keep working; see Help → Repair.";

/// The same for the server behind search by meaning.
pub const SEARCH_CRASHED: &str =
    "Search by meaning stopped after repeated crashes and is tried again in about 10 minutes. Search by words keeps working.";

fn crashed_text(role: ServerRole) -> &'static str {
    match role {
        ServerRole::Embed => SEARCH_CRASHED,
        _ => CRASHED,
    }
}

fn low_memory_message() -> String {
    "Not enough free memory to load the answer model right now. Close some apps and try again; search keeps working.".into()
}

/// The low-memory status message (for tests in other modules).
pub fn low_memory_text() -> String {
    low_memory_message()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_crashes_fall_back_to_cpu_then_search() {
        let mut supervisor = Supervisor::default();
        assert_eq!(
            supervisor.on_crash(),
            SupervisorAction::Restart {
                after_secs: 1,
                backend: ChatBackend::Gpu
            }
        );
        assert_eq!(
            supervisor.on_crash(),
            SupervisorAction::Restart {
                after_secs: 1,
                backend: ChatBackend::Cpu
            }
        );
        assert_eq!(supervisor.backend, ChatBackend::Cpu);
        for _ in 0..2 {
            assert!(matches!(
                supervisor.on_crash(),
                SupervisorAction::Restart {
                    backend: ChatBackend::Cpu,
                    ..
                }
            ));
        }
        assert_eq!(supervisor.on_crash(), SupervisorAction::SearchOnly);
        assert!(supervisor.search_available());
    }

    #[test]
    fn crashes_hours_apart_never_switch_a_server_off() {
        // Found in the long run on a real laptop: the third stop ended search by meaning until
        // the app was restarted, although hours had gone by between them.
        let mut s = Supervisor::starting_on(ChatBackend::Cpu);
        let t0 = Instant::now();
        for hour in 0..50 {
            let at = t0 + Duration::from_secs(hour * 3600);
            assert!(s.may_start_at(at));
            assert_eq!(
                s.on_crash_at(at),
                SupervisorAction::Restart {
                    after_secs: 1,
                    backend: ChatBackend::Cpu
                }
            );
            s.on_healthy();
        }
    }

    #[test]
    fn a_server_that_kept_crashing_is_tried_again_after_a_rest() {
        let mut s = Supervisor::starting_on(ChatBackend::Cpu);
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        s.on_crash_at(at(0));
        s.on_crash_at(at(5));
        assert_eq!(s.on_crash_at(at(10)), SupervisorAction::SearchOnly);
        assert!(!s.may_start_at(at(11)));
        assert!(!s.may_start_at(at(9 * 60)));
        assert!(s.may_start_at(at(10 + 600)));
        assert_eq!(s.backend, ChatBackend::Cpu);
        // From a clean count: again three before it is left alone.
        assert!(matches!(
            s.on_crash_at(at(700)),
            SupervisorAction::Restart { after_secs: 1, .. }
        ));
    }

    #[test]
    fn gpu_crashes_far_apart_stay_on_gpu() {
        let mut s = Supervisor::default();
        let t0 = Instant::now();
        s.on_crash_at(t0);
        let later = t0 + Duration::from_secs(11 * 60);
        assert_eq!(
            s.on_crash_at(later),
            SupervisorAction::Restart {
                after_secs: 2,
                backend: ChatBackend::Gpu
            }
        );
        assert_eq!(s.gpu_crashes_in_10_min, 1);
    }

    #[test]
    fn device_lost_moves_to_cpu_at_once() {
        let mut s = Supervisor::default();
        assert_eq!(
            s.on_device_lost(),
            SupervisorAction::Restart {
                after_secs: 1,
                backend: ChatBackend::Cpu
            }
        );
        assert_eq!(s.backend, ChatBackend::Cpu);
    }

    #[test]
    fn backoff_is_1_2_4() {
        assert_eq!(restart_backoff_secs(0), 1);
        assert_eq!(restart_backoff_secs(1), 2);
        assert_eq!(restart_backoff_secs(7), 4);
    }

    #[test]
    fn missing_runtime_fails_cleanly() {
        let dir = msd_components::scratch_dir().join(format!("sup-missing-{}", std::process::id()));
        let server = ManagedServer::new(ServerConfig {
            role: ServerRole::Embed,
            exe: dir.join("no-such-llama-server.exe"),
            model: dir.join("model.gguf"),
            logs_dir: dir.join("logs"),
            ctx: 2048,
            threads: 2,
            preferred: Device::Cpu,
            gpu_name: None,
            pooling: Some("mean".into()),
            model_mb: 300,
            health_timeout: Duration::from_secs(5),
            background: true,
        });
        let err = server.ensure_running().unwrap_err();
        assert!(err.contains("not installed"), "{err}");
        assert!(!server.is_running());
    }
}
