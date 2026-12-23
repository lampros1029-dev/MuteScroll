//! Headless mode serves MCP without loading the chat model.

pub fn is_headless(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--headless")
}

pub fn chat_autoload_allowed(headless: bool) -> bool {
    !headless
}
