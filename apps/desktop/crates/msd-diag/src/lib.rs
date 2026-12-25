//! Local diagnostics. Nothing uploads and nothing opens mail (D20 override).

pub mod bundle;
pub mod crashdump;
pub mod location;
pub mod logs;
pub mod redact;
pub mod reg;
pub mod safemode;
pub mod selftest;
pub mod system;

pub use bundle::{write_diagnostics_zip, DiagBundle, DiagBundleInput};
pub use location::{free_bytes, location_problem, LocationProblem};
pub use logs::{init_logging, install_panic_hook, redact_line, LogGuard};
pub use redact::Redactor;
pub use safemode::{
    begin_startup, mark_clean_exit, mark_started, safe_mode_banner, shift_held,
    should_enter_safe_mode, StartupDecision,
};
pub use selftest::{check_writable, quick_self_test};
