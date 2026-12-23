//! Local diagnostics. Nothing uploads and nothing opens mail.

pub mod logs;
pub mod safemode;
pub mod selftest;
pub mod zip;

pub use logs::redact_line;
pub use safemode::{safe_mode_banner, should_enter_safe_mode};
pub use selftest::quick_self_test;
pub use zip::{build_stored_zip, preview_notes, DiagFile};
