//! Adaptive source budgets. Exact tokenize waits for the chat server.

pub fn source_budget(tier: &str) -> (u32, u32) {
    match tier {
        "t1" => (500, 1000),
        "t3" => (1800, 3600),
        _ => (900, 2200),
    }
}

pub fn answer_cap(tier: &str) -> u32 {
    match tier {
        "t1" => 400,
        "t3" => 800,
        _ => 600,
    }
}
