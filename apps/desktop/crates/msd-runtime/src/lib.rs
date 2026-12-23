//! Runtime supervisor helpers. Process spawn lands with the Tauri build.

pub mod job;
pub mod launch;
pub mod memory;
pub mod supervisor;

pub use memory::can_load;
pub use supervisor::{
    force_cpu_after_gpu_crashes, restart_backoff_secs, search_only_after_cpu_crashes, ChatBackend,
    Supervisor, SupervisorAction,
};
