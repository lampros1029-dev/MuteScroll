//! Runtime: supervised `llama-server` processes behind the shared model contract.
//!
//! - [`start_models`] / [`shutdown`]: the startup entry points the app calls (shared contract).
//! - [`embed::LlamaEmbedder`] and [`chat::LlamaChat`] implement `msd_types::backend::{Embedder,
//!   ChatModel}` and are published in `msd_types::backend::models()`.
//! - [`rerank::LlamaReranker`]: optional; improves the order of the first results, never waited
//!   for while it loads.
//! - [`supervisor::ManagedServer`]: Job Object, random port and key, `/health` wait, restart
//!   policy with GPU → CPU fallback, memory guard, idle unload, and a load that a Stop can leave
//!   ([`supervisor::ManagedServer::ensure_running_until`]).
//! - [`startcheck`]: import tables and `llama-server --version` before anything starts.
//! - [`host`]: host-PC protection (priority, EcoQoS, battery, GPU incidents).

pub mod chat;
pub mod embed;
pub mod host;
pub mod http;
pub mod job;
pub mod launch;
pub mod memory;
pub mod models;
pub mod rerank;
pub mod server;
pub mod startcheck;
pub mod supervisor;

pub use memory::can_load;
pub use models::{
    announce_start, benchmark_running, chat_expected, gpu_denied, is_started, list_devices,
    running_pids, set_chat_enabled, set_gpu_deny_check, shutdown, start_models, start_models_in,
    start_models_with, status, tier_choice, GpuDenyCheck,
};
pub use supervisor::{
    force_cpu_after_gpu_crashes, restart_backoff_secs, search_only_after_cpu_crashes, ChatBackend,
    ManagedServer, ServerConfig, Supervisor, SupervisorAction,
};
