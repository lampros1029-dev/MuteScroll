//! Assistant detection, CLI snippets, and config merge. Hosted MCP stays frozen.

pub mod cli;
pub mod detect;
pub mod journal;
pub mod merge;
pub mod vendor;
pub mod writer;

pub use detect::{claude_found, codex_found, cursor_found, vscode_found};
pub use merge::{merge_claude_desktop, merge_codex, merge_cursor, merge_vscode};
pub use writer::{plan, write_plan_to_dir, ClientId, WritePlan};
