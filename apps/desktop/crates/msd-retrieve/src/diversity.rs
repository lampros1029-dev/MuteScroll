//! Query-time deduplication and diversity (ULTRAPLAN 3.11): collapse identical or near-identical
//! passages (content hash, SimHash Hamming ≤ 3), keep the best, record where else it appears;
//! then cap hits per transcript, lifted for a transcript filter and raised for explicit mentions.

use std::collections::HashMap;

use msd_types::RetrieveHit;

pub const SIMHASH_MAX_DISTANCE: u32 = 3;
pub const DEFAULT_CAP_CHAT: usize = 3;
pub const DEFAULT_CAP_MCP: usize = 2;
pub const EXPLICIT_MENTION_CAP: usize = 4;

pub fn hamming64(left: u64, right: u64) -> u32 {
    (left ^ right).count_ones()
}

/// What diversity needs to know about one ranked candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiversityItem {
    pub transcript_id: String,
    pub simhash: u64,
    /// Hash of the normalized passage text (exact duplicates).
    pub content_key: u64,
}

/// Indices (into the ranked input) that survive collapsing, each with the other transcripts
/// whose duplicate was folded into it.
pub fn collapse(items: &[DiversityItem]) -> Vec<(usize, Vec<String>)> {
    let mut kept: Vec<(usize, Vec<String>)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let duplicate_of = kept.iter_mut().find(|(at, _)| {
            let other = &items[*at];
            other.content_key == item.content_key
                || hamming64(other.simhash, item.simhash) <= SIMHASH_MAX_DISTANCE
        });
        match duplicate_of {
            Some((at, also)) => {
                if items[*at].transcript_id != item.transcript_id
                    && !also.contains(&item.transcript_id)
                {
                    also.push(item.transcript_id.clone());
                }
            }
            None => kept.push((index, Vec::new())),
        }
    }
    kept
}

/// MMR trade-off (ULTRAPLAN 3.11): 0.75 relevance, 0.25 novelty.
pub const MMR_LAMBDA: f64 = 0.75;

/// Maximal marginal relevance over a ranked list (ULTRAPLAN 3.11 step 2). `scores` is the
/// list's own score (cross-encoder when it ran, else RRF), min-max scaled to 0–1 here;
/// `vectors` are unit 256-d prefixes (`None` when a hit has no vector yet: it is never
/// penalized). The first pick is always the list's best; each next pick maximizes
/// `λ·relevance − (1 − λ)·max cosine to the picks so far`. Returns a permutation of indices.
pub fn mmr_order(scores: &[f64], vectors: &[Option<Vec<f32>>], lambda: f64) -> Vec<usize> {
    let n = scores.len().min(vectors.len());
    if n <= 2 {
        return (0..n).collect();
    }
    let (lo, hi) = scores[..n]
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), s| {
            (lo.min(*s), hi.max(*s))
        });
    let relevance: Vec<f64> = scores[..n]
        .iter()
        .map(|s| {
            if hi > lo && s.is_finite() {
                (s - lo) / (hi - lo)
            } else {
                1.0
            }
        })
        .collect();
    let cosine = |a: &[f32], b: &[f32]| -> f64 {
        a.iter()
            .zip(b)
            .map(|(x, y)| f64::from(x * y))
            .sum::<f64>()
            .max(0.0)
    };
    let mut picked: Vec<usize> = vec![0];
    let mut max_sim: Vec<f64> = vec![0.0; n];
    let mut left: Vec<usize> = (1..n).collect();
    while !left.is_empty() {
        let last = *picked.last().unwrap();
        if let Some(lv) = vectors[last].as_deref() {
            for &i in &left {
                if let Some(v) = vectors[i].as_deref() {
                    max_sim[i] = max_sim[i].max(cosine(lv, v));
                }
            }
        }
        let (pos, _) = left
            .iter()
            .enumerate()
            .map(|(pos, &i)| (pos, lambda * relevance[i] - (1.0 - lambda) * max_sim[i]))
            .fold((0usize, f64::NEG_INFINITY), |best, item| {
                if item.1 > best.1 {
                    item
                } else {
                    best
                }
            });
        picked.push(left.remove(pos));
    }
    picked
}

/// Keep at most `cap` hits per transcript (in rank order). `None` disables the cap; `raised`
/// transcripts (explicitly named in the query) get `EXPLICIT_MENTION_CAP` instead.
pub fn cap_indices(transcript_ids: &[&str], cap: Option<usize>, raised: &[String]) -> Vec<usize> {
    let Some(cap) = cap else {
        return (0..transcript_ids.len()).collect();
    };
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut out = Vec::new();
    for (index, id) in transcript_ids.iter().enumerate() {
        let limit = if raised.iter().any(|r| r == id) {
            cap.max(EXPLICIT_MENTION_CAP)
        } else {
            cap
        };
        let count = counts.entry(id).or_insert(0);
        if *count < limit {
            *count += 1;
            out.push(index);
        }
    }
    out
}

/// Does the query explicitly name this transcript? Normalized title-token Jaccard ≥ 0.6, or the
/// query contains every title token, or the creator name appears in the query.
pub fn explicitly_mentioned(
    query_tokens: &[String],
    title_tokens: &[String],
    creator_tokens: &[String],
) -> bool {
    if !creator_tokens.is_empty() && creator_tokens.iter().all(|t| query_tokens.contains(t)) {
        return true;
    }
    if title_tokens.is_empty() {
        return false;
    }
    let inter = title_tokens
        .iter()
        .filter(|t| query_tokens.contains(t))
        .count();
    if inter == title_tokens.len()
        && inter >= 1
        && title_tokens.iter().any(|t| t.chars().count() >= 3)
    {
        return true;
    }
    let union = title_tokens.len()
        + query_tokens
            .iter()
            .filter(|t| !title_tokens.contains(t))
            .count();
    union > 0 && inter as f64 / union as f64 >= 0.6
}

/// Older helper kept for callers of the first version.
pub fn collapse_simhash(hits: Vec<(RetrieveHit, u64)>) -> Vec<RetrieveHit> {
    let mut kept: Vec<(RetrieveHit, u64)> = Vec::new();
    for (hit, hash) in hits {
        if kept
            .iter()
            .any(|(_, existing)| hamming64(*existing, hash) <= SIMHASH_MAX_DISTANCE)
        {
            continue;
        }
        kept.push((hit, hash));
    }
    kept.into_iter().map(|(hit, _)| hit).collect()
}

pub fn cap_per_transcript(hits: Vec<RetrieveHit>, max_per: usize) -> Vec<RetrieveHit> {
    let ids: Vec<&str> = hits.iter().map(|hit| hit.transcript_id.as_str()).collect();
    let keep = cap_indices(&ids, Some(max_per), &[]);
    hits.into_iter()
        .enumerate()
        .filter(|(index, _)| keep.contains(index))
        .map(|(_, hit)| hit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: &[f32]) -> Option<Vec<f32>> {
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        Some(v.iter().map(|x| x / n).collect())
    }

    #[test]
    fn mmr_moves_a_near_copy_below_a_new_point() {
        // 0 and 1 say the same thing; 2 is a little less relevant but new.
        let scores = [1.0, 0.95, 0.9, 0.1];
        let vectors = vec![
            unit(&[1.0, 0.0, 0.0]),
            unit(&[0.99, 0.05, 0.0]),
            unit(&[0.0, 1.0, 0.0]),
            unit(&[0.0, 0.0, 1.0]),
        ];
        let order = mmr_order(&scores, &vectors, MMR_LAMBDA);
        assert_eq!(order[0], 0, "the best hit stays first");
        assert_eq!(order[1], 2, "the new point comes before the near copy");
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(sorted, vec![0, 1, 2, 3]);
    }

    #[test]
    fn mmr_keeps_the_order_without_vectors_or_with_lambda_one() {
        let scores = [3.0, 2.0, 1.0];
        assert_eq!(
            mmr_order(&scores, &[None, None, None], MMR_LAMBDA),
            vec![0, 1, 2]
        );
        let same = vec![unit(&[1.0, 0.0]), unit(&[1.0, 0.0]), unit(&[1.0, 0.0])];
        assert_eq!(mmr_order(&scores, &same, 1.0), vec![0, 1, 2]);
        assert_eq!(mmr_order(&[1.0], &[None], MMR_LAMBDA), vec![0]);
    }

    fn item(t: &str, simhash: u64, key: u64) -> DiversityItem {
        DiversityItem {
            transcript_id: t.into(),
            simhash,
            content_key: key,
        }
    }

    #[test]
    fn collapses_exact_and_near_duplicates() {
        let items = vec![
            item("a", 0b0000, 1),
            item("b", 0b0111, 2), // Hamming 3 from the first: near duplicate
            item("c", 0xFFFF, 1), // same content key as the first
            item("d", 0xF0F0_F0F0, 9),
        ];
        let kept = collapse(&items);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0], (0, vec!["b".to_string(), "c".to_string()]));
        assert_eq!(kept[1].0, 3);
    }

    #[test]
    fn cap_per_transcript_with_raise_and_bypass() {
        let ids = ["a", "a", "a", "b", "a", "a"];
        assert_eq!(cap_indices(&ids, Some(2), &[]), vec![0, 1, 3]);
        assert_eq!(
            cap_indices(&ids, Some(2), &["a".to_string()]),
            vec![0, 1, 2, 3, 4]
        );
        assert_eq!(cap_indices(&ids, None, &[]).len(), 6);
    }

    #[test]
    fn explicit_mentions() {
        let q = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert!(explicitly_mentioned(
            &q("pricing in the founders interview"),
            &q("founders interview"),
            &[]
        ));
        assert!(explicitly_mentioned(
            &q("what did ada lovelace say"),
            &[],
            &q("ada lovelace")
        ));
        assert!(!explicitly_mentioned(
            &q("pricing"),
            &q("founders interview"),
            &[]
        ));
    }
}
