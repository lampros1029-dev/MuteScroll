//! Command modules. Bodies live here; `main.rs` stays frozen after Phase 1.

pub mod assistants;
pub mod backup;
pub mod chat;
pub mod chatbot;
pub mod components;
pub mod connect;
pub mod connections;
pub mod copy;
pub mod diag;
pub mod import;
pub mod library;
pub mod open_external;
pub mod pack;
pub mod repair;
pub mod search;
pub mod settings;
pub mod system;
pub mod transcript;
pub mod update;

#[cfg(test)]
mod tests {
    /// Commands that only read or set a flag in memory.
    const ON_THE_MAIN_THREAD: &[&str] = &["app_take_screen", "chat_stop"];

    /// A `#[tauri::command]` on a plain `fn` runs on the window's main thread, and every other
    /// call from the page waits for it. On 25 Dec one settings save on a busy hard disk held the
    /// whole window for 11.5 s, so a command that may touch the disk or wait for a lock says
    /// `async`.
    #[test]
    fn commands_do_not_hold_up_the_window() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
        let mut found = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            let mut attribute: Option<&str> = None;
            for line in text.lines() {
                if line.starts_with("#[tauri::command") {
                    attribute = Some(line);
                } else if let Some(signature) = line.strip_prefix("pub ") {
                    let Some(attribute) = attribute.take() else {
                        continue;
                    };
                    found += 1;
                    let name = signature
                        .trim_start_matches("async ")
                        .trim_start_matches("fn ")
                        .split(['(', '<'])
                        .next()
                        .unwrap();
                    assert!(
                        signature.starts_with("async fn")
                            || attribute.contains("(async")
                            || ON_THE_MAIN_THREAD.contains(&name),
                        "{name} in {} runs on the window's main thread",
                        path.display()
                    );
                }
            }
        }
        assert!(found > 60, "only {found} commands found");
    }
}
