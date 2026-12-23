//! Memory guard before a chat-model load. RAM figures come from the later Windows probe.

pub fn can_load(available_mb: u64, model_mb: u64, kv_mb: u64) -> bool {
    available_mb > model_mb.saturating_mul(105) / 100 + kv_mb + 512
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_when_ram_is_tight() {
        assert!(!can_load(1000, 1281, 400));
        assert!(can_load(4096, 1281, 400));
    }
}
