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
