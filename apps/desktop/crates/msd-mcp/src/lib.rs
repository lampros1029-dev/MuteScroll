//! MuteScroll Desktop MCP server (`mutescroll-library`, display name "MuteScroll Desktop").
//!
//! The hosted `apps/api-mcp` server is a different product surface and its tools stay frozen.
//! This crate serves the user's local libraries to assistants on this PC over a per-user
//! named pipe; the `mutescroll-desktop-mcp.exe` bridge relays an assistant's stdio to it.

#[cfg(feature = "engine")]
pub mod engine_backend;

pub mod backend;
pub mod exec;
pub mod http;
pub mod pipe;
pub mod policy;
pub mod prompts;
pub mod resources;
pub mod server;
pub mod testing;
pub mod text;
pub mod tools;

pub use backend::LibraryBackend;
pub use pipe::{default_pipe_name, serve_stream, PipeHost};
pub use policy::{AccessPolicy, ClientDecision, LogEntry, PolicyState, SharedPolicy};
pub use server::{instructions, DesktopServer, SUPPORTED_VERSIONS};
pub use tools::{tools_hash, tools_list, SERVER_KEY, SERVER_TITLE, TOOL_NAMES};
