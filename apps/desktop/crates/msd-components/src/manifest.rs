//! Compiled-in component ids. Remote manifests may add mirrors, never change hashes.

pub const EMBED_ID: &str = "embed";
pub const STARTER_ID: &str = "chat-starter";
pub const RUNTIME_ID: &str = "runtime";

pub fn known_ids() -> [&'static str; 3] {
    [EMBED_ID, STARTER_ID, RUNTIME_ID]
}
