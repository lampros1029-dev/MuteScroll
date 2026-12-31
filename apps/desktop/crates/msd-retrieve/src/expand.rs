//! Small-to-big context expansion (ULTRAPLAN 3.12). The retrieval unit is the chunk; the answer
//! unit is a window of whole segments: the hit's `[seg_from, seg_to]` extended alternately left and
//! right until ±45 s or the per-passage token budget. Windows of one transcript that overlap or sit
//! within 30 s merge. Chat and MCP `fetch` call the same function, so both see the same evidence.

use msd_types::{CanonicalSegment, RetrieveHit};

pub const CONTEXT_SECONDS: u64 = 45;
pub const MERGE_GAP_MS: u64 = 30_000;
/// Hits in one merged window. A question about one transcript can bring sixteen hits from it; in
/// one source they would be read in the talk's order and cut at the token budget, the best hit
/// too when it was said last.
pub const MERGE_HITS: usize = 3;
/// Untimed imports extend by paragraphs instead of seconds.
pub const UNTIMED_NEIGHBOURS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowParams {
    pub context_ms: u64,
    /// Estimated tokens for the whole window (T1 300, T2 450, T3 600).
    pub token_budget: u32,
}

impl Default for WindowParams {
    fn default() -> Self {
        Self {
            context_ms: CONTEXT_SECONDS * 1000,
            token_budget: 600,
        }
    }
}

/// Inclusive segment index range `[from, to]` of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub from: u32,
    pub to: u32,
}

/// Expand `[seg_from, seg_to]` over `segments` (sorted by idx, may be a neighbourhood slice).
/// `estimate` returns estimated tokens for one segment's text.
pub fn expand_window(
    segments: &[CanonicalSegment],
    seg_from: u32,
    seg_to: u32,
    params: WindowParams,
    estimate: &dyn Fn(&str) -> u32,
) -> Window {
    let Some(first) = segments.iter().position(|s| s.idx >= seg_from) else {
        return Window {
            from: seg_from,
            to: seg_to,
        };
    };
    let last = segments
        .iter()
        .rposition(|s| s.idx <= seg_to)
        .unwrap_or(first)
        .max(first);
    let timed = segments[first].start_ms.is_some();
    let hit_start = segments[first].start_ms.unwrap_or(0);
    let hit_end = segments[last]
        .end_ms
        .or(segments[last].start_ms)
        .unwrap_or(hit_start);
    let mut used: u32 = segments[first..=last]
        .iter()
        .map(|s| estimate(&s.text))
        .sum();
    let (mut lo, mut hi) = (first, last);
    let (mut left_open, mut right_open) = (true, true);
    let mut added_left = 0usize;
    let mut added_right = 0usize;
    while left_open || right_open {
        if left_open {
            left_open = false;
            if lo > 0 {
                let cand = &segments[lo - 1];
                let in_time = if timed {
                    cand.start_ms
                        .map(|start| start + params.context_ms >= hit_start)
                        .unwrap_or(false)
                } else {
                    added_left < UNTIMED_NEIGHBOURS
                };
                let cost = estimate(&cand.text);
                if in_time && used + cost <= params.token_budget {
                    used += cost;
                    lo -= 1;
                    added_left += 1;
                    left_open = true;
                }
            }
        }
        if right_open {
            right_open = false;
            if hi + 1 < segments.len() {
                let cand = &segments[hi + 1];
                let in_time = if timed {
                    cand.start_ms
                        .map(|start| start <= hit_end + params.context_ms)
                        .unwrap_or(false)
                } else {
                    added_right < UNTIMED_NEIGHBOURS
                };
                let cost = estimate(&cand.text);
                if in_time && used + cost <= params.token_budget {
                    used += cost;
                    hi += 1;
                    added_right += 1;
                    right_open = true;
                }
            }
        }
    }
    Window {
        from: segments[lo].idx,
        to: segments[hi].idx,
    }
}

/// One window to merge: rank order is the input order.
#[derive(Debug, Clone, PartialEq)]
pub struct RankedWindow {
    pub transcript_id: String,
    pub window: Window,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    /// Indices of the hits this window covers (into the caller's hit list).
    pub hits: Vec<usize>,
}

/// Merge windows of the same transcript that overlap or sit within 30 s, up to [`MERGE_HITS`]
/// hits each. The merged window keeps the position of its best-ranked member.
pub fn merge_windows(mut windows: Vec<RankedWindow>) -> Vec<RankedWindow> {
    // A merge can bridge two earlier windows; repeat until nothing changes.
    loop {
        let before = windows.len();
        windows = merge_once(windows);
        if windows.len() == before {
            return windows;
        }
    }
}

fn merge_once(windows: Vec<RankedWindow>) -> Vec<RankedWindow> {
    let mut out: Vec<RankedWindow> = Vec::new();
    for window in windows {
        if let Some(existing) = out.iter_mut().find(|e| {
            e.transcript_id == window.transcript_id
                && e.hits.len() + window.hits.len() <= MERGE_HITS
                && close(e, &window)
        }) {
            existing.window.from = existing.window.from.min(window.window.from);
            existing.window.to = existing.window.to.max(window.window.to);
            existing.start_ms = min_opt(existing.start_ms, window.start_ms);
            existing.end_ms = max_opt(existing.end_ms, window.end_ms);
            existing.hits.extend(window.hits);
        } else {
            out.push(window);
        }
    }
    out
}

fn close(a: &RankedWindow, b: &RankedWindow) -> bool {
    let overlap = a.window.from <= b.window.to + 1 && b.window.from <= a.window.to + 1;
    if overlap {
        return true;
    }
    match (a.start_ms, a.end_ms, b.start_ms, b.end_ms) {
        (Some(a_start), Some(a_end), Some(b_start), Some(b_end)) => {
            let gap = b_start
                .saturating_sub(a_end)
                .max(a_start.saturating_sub(b_end));
            gap <= MERGE_GAP_MS
        }
        _ => false,
    }
}

fn min_opt(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, None) => x,
        (None, y) => y,
    }
}

fn max_opt(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, None) => x,
        (None, y) => y,
    }
}

/// Older helpers.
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
    use msd_types::TimeQuality;

    fn seg(idx: u32, start_s: u64, text: &str) -> CanonicalSegment {
        CanonicalSegment {
            idx,
            start_ms: Some(start_s * 1000),
            end_ms: Some(start_s * 1000 + 9_000),
            speaker: None,
            text: text.into(),
            time_quality: TimeQuality::Exact,
            uncertain: Vec::new(),
        }
    }

    fn ten() -> u32 {
        10
    }

    #[test]
    fn pads_forty_five_seconds() {
        assert_eq!(
            window_ms(Some(50_000), Some(55_000)),
            (Some(5_000), Some(100_000))
        );
    }

    #[test]
    fn expands_by_time_both_ways() {
        // One segment every 10 s from 0 to 300 s.
        let segments: Vec<_> = (0..31)
            .map(|i| seg(i, u64::from(i) * 10, "words"))
            .collect();
        let est = |_: &str| ten();
        let window = expand_window(
            &segments,
            15,
            15,
            WindowParams {
                context_ms: 45_000,
                token_budget: 10_000,
            },
            &est,
        );
        // Hit starts at 150 s and ends at 159 s: left to 110 s (idx 11), right to 200 s (idx 20).
        assert_eq!(window, Window { from: 11, to: 20 });
    }

    #[test]
    fn token_budget_limits_growth() {
        let segments: Vec<_> = (0..31)
            .map(|i| seg(i, u64::from(i) * 10, "words"))
            .collect();
        let est = |_: &str| ten();
        let window = expand_window(
            &segments,
            15,
            15,
            WindowParams {
                context_ms: 45_000,
                token_budget: 30,
            },
            &est,
        );
        assert_eq!(window, Window { from: 14, to: 16 });
    }

    #[test]
    fn untimed_uses_neighbouring_paragraphs() {
        let mut segments: Vec<_> = (0..10).map(|i| seg(i, 0, "p")).collect();
        for s in &mut segments {
            s.start_ms = None;
            s.end_ms = None;
        }
        let est = |_: &str| 1;
        let window = expand_window(&segments, 5, 5, WindowParams::default(), &est);
        assert_eq!(window, Window { from: 3, to: 7 });
    }

    #[test]
    fn merges_close_windows_of_one_transcript() {
        let w = |t: &str, from, to, s: u64, e: u64, hit| RankedWindow {
            transcript_id: t.into(),
            window: Window { from, to },
            start_ms: Some(s),
            end_ms: Some(e),
            hits: vec![hit],
        };
        let merged = merge_windows(vec![
            w("a", 10, 12, 100_000, 130_000, 0),
            w("b", 1, 2, 0, 10_000, 1),
            w("a", 15, 16, 150_000, 170_000, 2), // 20 s after the first: merges
            w("a", 40, 41, 900_000, 910_000, 3), // far: stays apart
        ]);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].window, Window { from: 10, to: 16 });
        assert_eq!(merged[0].hits, vec![0, 2]);
        assert_eq!(merged[1].transcript_id, "b");
        // Many hits side by side: the three best stay together, the rest follow in rank order.
        let merged = merge_windows(
            (0..7)
                .map(|i| w("a", 20 - i, 20 - i, 200_000, 210_000, i as usize))
                .collect(),
        );
        let hits: Vec<_> = merged.iter().map(|m| m.hits.clone()).collect();
        assert_eq!(hits, vec![vec![0, 1, 2], vec![3, 4, 5], vec![6]]);
    }
}
