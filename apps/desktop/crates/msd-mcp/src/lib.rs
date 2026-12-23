//! Desktop MCP server definitions. Hosted apps/api-mcp tools stay frozen.

pub mod http;
pub mod pipe;
pub mod prompts;
pub mod resources;
pub mod server;
pub mod tools;

pub use server::{discover, instructions, server_info};
pub use tools::{tools_list, SERVER_KEY, SERVER_TITLE};
