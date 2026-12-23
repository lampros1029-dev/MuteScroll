//! Keyword floor: keep hits with term coverage, mark empty results as none.

pub fn confidence_for(hit_count: usize, top_coverage: f64) -> &'static str {
    if hit_count == 0 {
        "none"
    } else if top_coverage >= 0.75 {
        "high"
    } else if top_coverage >= 0.5 {
        "medium"
    } else {
        "low"
    }
}
