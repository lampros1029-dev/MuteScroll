//! Small-to-big windows: keep the hit chunk and note the ±45 s context span.

use msd_types::RetrieveHit;

pub const CONTEXT_SECONDS: u64 = 45;

pub fn keep_chunk_text(hits: Vec<RetrieveHit>) -> Vec<RetrieveHit> {
    hits
}

pub fn window_ms(start_ms: Option<u64>, end_ms: Option<u64>) -> (Option<u64>, Option<u64>) {
    let pad = CONTEXT_SECONDS * 1000;
    (
        start_ms.map(|start| start.saturating_sub(pad)),
        end_ms.map(|end| end.saturating_add(pad)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pads_forty_five_seconds() {
        assert_eq!(
            window_ms(Some(50_000), Some(55_000)),
            (Some(5_000), Some(100_000))
        );
    }
}
