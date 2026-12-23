//! Weighted RRF. Keyword-only search returns the BM25 list unchanged.

use msd_types::RetrieveHit;

pub fn rrf_fuse(bm25: &[RetrieveHit], dense: &[RetrieveHit], k: f64) -> Vec<RetrieveHit> {
    if dense.is_empty() {
        return bm25.to_vec();
    }
    let mut scores: std::collections::HashMap<String, (f64, RetrieveHit)> =
        std::collections::HashMap::new();
    for (rank, hit) in bm25.iter().enumerate() {
        let add = 1.0 / (k + (rank as f64) + 1.0);
        scores
            .entry(hit.public_id.clone())
            .and_modify(|item| item.0 += add)
            .or_insert((add, hit.clone()));
    }
    for (rank, hit) in dense.iter().enumerate() {
        let add = 1.0 / (k + (rank as f64) + 1.0);
        scores
            .entry(hit.public_id.clone())
            .and_modify(|item| item.0 += add)
            .or_insert((add, hit.clone()));
    }
    let mut fused: Vec<_> = scores.into_values().collect();
    fused.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    fused
        .into_iter()
        .map(|(score, mut hit)| {
            hit.score = score;
            hit
        })
        .collect()
}
