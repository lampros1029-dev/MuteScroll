//! Collapse near-duplicate SimHash hits and cap per transcript.

use msd_types::RetrieveHit;

pub fn hamming64(left: u64, right: u64) -> u32 {
    (left ^ right).count_ones()
}

pub fn collapse_simhash(hits: Vec<(RetrieveHit, u64)>) -> Vec<RetrieveHit> {
    let mut kept: Vec<(RetrieveHit, u64)> = Vec::new();
    for (hit, hash) in hits {
        if kept
            .iter()
            .any(|(_, existing)| hamming64(*existing, hash) <= 3)
        {
            continue;
        }
        kept.push((hit, hash));
    }
    kept.into_iter().map(|(hit, _)| hit).collect()
}

pub fn cap_per_transcript(hits: Vec<RetrieveHit>, max_per: usize) -> Vec<RetrieveHit> {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for hit in hits {
        let count = counts.entry(hit.transcript_id.clone()).or_insert(0);
        if *count >= max_per {
            continue;
        }
        *count += 1;
        out.push(hit);
    }
    out
}
