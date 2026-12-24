//! Duplicate checks (ULTRAPLAN 3.11): the exact content hash, and MinHash near-duplicates.
//!
//! MinHash: 128 values over word 5-shingles of the normalized transcript text (timestamps are not
//! part of the text). LSH: 32 bands of 4 rows; two transcripts are candidates when any band is
//! equal. Jaccard ≥ 0.95 with durations within 2 s merges automatically (the TXT and the JSON of
//! the same video); 0.85–0.95 asks "Looks like the same transcript".

use msd_normalize::tokens;

pub const MINHASH_SIZE: usize = 128;
pub const LSH_BANDS: usize = 32;
pub const LSH_ROWS: usize = 4;
pub const SHINGLE_WORDS: usize = 5;
/// Auto-merge at or above this Jaccard estimate (with durations within [`MERGE_DURATION_S`]).
pub const MERGE_JACCARD: f64 = 0.95;
/// Ask the user at or above this estimate.
pub const PROMPT_JACCARD: f64 = 0.85;
pub const MERGE_DURATION_S: f64 = 2.0;

pub fn is_exact_duplicate(existing_sha: &str, incoming_sha: &str) -> bool {
    !existing_sha.is_empty() && existing_sha == incoming_sha
}

/// FNV-1a, then a 64-bit finalizer (splitmix), so shingle hashes are well spread.
fn hash64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    mix(h)
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// MinHash signature of already-normalized text. Texts shorter than one shingle use their
/// words as one shingle; empty text gives an empty signature (never a near-duplicate).
pub fn minhash(normalized: &str) -> Vec<u32> {
    let words = tokens(normalized);
    if words.is_empty() {
        return Vec::new();
    }
    let mut sig = vec![u32::MAX; MINHASH_SIZE];
    let width = SHINGLE_WORDS.min(words.len());
    for window in words.windows(width) {
        let joined = window.join(" ");
        let h = hash64(joined.as_bytes());
        let (h1, h2) = (h as u32, (h >> 32) as u32 | 1);
        for (i, slot) in sig.iter_mut().enumerate() {
            // Double hashing: h_i = h1 + i·h2, then mixed so the 128 values are independent.
            let v = mix(u64::from(h1.wrapping_add((i as u32).wrapping_mul(h2)))) as u32;
            if v < *slot {
                *slot = v;
            }
        }
    }
    sig
}

/// Jaccard estimate: share of equal signature values (0 when either is empty or sizes differ).
pub fn jaccard(left: &[u32], right: &[u32]) -> f64 {
    if left.is_empty() || left.len() != right.len() {
        return 0.0;
    }
    let same = left.iter().zip(right).filter(|(a, b)| a == b).count();
    same as f64 / left.len() as f64
}

/// One key per LSH band (32 bands of 4 values each).
pub fn band_keys(sig: &[u32]) -> Vec<i64> {
    if sig.len() != MINHASH_SIZE {
        return Vec::new();
    }
    sig.chunks(LSH_ROWS)
        .map(|rows| {
            let mut bytes = Vec::with_capacity(LSH_ROWS * 4);
            for v in rows {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            hash64(&bytes) as i64
        })
        .collect()
}

pub fn to_bytes(sig: &[u32]) -> Vec<u8> {
    sig.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub fn from_bytes(bytes: &[u8]) -> Vec<u32> {
    if bytes.len() != MINHASH_SIZE * 4 {
        return Vec::new();
    }
    bytes
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

/// What to do with an incoming transcript that resembles an existing one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NearVerdict {
    /// Same transcript in another file: merge automatically.
    Merge,
    /// Probably the same: ask the user (Merge / Keep both).
    Ask,
    /// Different transcripts.
    Distinct,
}

pub fn near_verdict(similarity: f64, durations: (Option<f64>, Option<f64>)) -> NearVerdict {
    if similarity >= MERGE_JACCARD {
        let close = match durations {
            (Some(a), Some(b)) => (a - b).abs() <= MERGE_DURATION_S,
            // An unknown duration (untimed text) cannot confirm the same recording: ask.
            _ => false,
        };
        if close {
            NearVerdict::Merge
        } else {
            NearVerdict::Ask
        }
    } else if similarity >= PROMPT_JACCARD {
        NearVerdict::Ask
    } else {
        NearVerdict::Distinct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(n: usize, seed: u64) -> Vec<String> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                format!("w{}", (s >> 40) % 5000)
            })
            .collect()
    }

    #[test]
    fn identical_text_is_jaccard_one_and_shares_every_band() {
        let text = words(400, 7).join(" ");
        let a = minhash(&text);
        let b = minhash(&text);
        assert_eq!(a.len(), MINHASH_SIZE);
        assert_eq!(jaccard(&a, &b), 1.0);
        assert_eq!(band_keys(&a), band_keys(&b));
        assert_eq!(from_bytes(&to_bytes(&a)), a);
    }

    #[test]
    fn small_edits_stay_near_and_other_text_is_far() {
        let base = words(2000, 11);
        let mut edited = base.clone();
        // About 1% of the words changed (speaker labels, a merged line).
        for i in (0..edited.len()).step_by(100) {
            edited[i] = "changed".into();
        }
        let a = minhash(&base.join(" "));
        let b = minhash(&edited.join(" "));
        let c = minhash(&words(2000, 99).join(" "));
        let near = jaccard(&a, &b);
        assert!(near >= 0.85, "near {near}");
        assert!(jaccard(&a, &c) < 0.2);
        let shared = band_keys(&a)
            .iter()
            .zip(band_keys(&b))
            .filter(|(x, y)| **x == *y)
            .count();
        assert!(shared >= 1, "LSH finds the pair");
    }

    #[test]
    fn verdicts_follow_the_plan_thresholds() {
        assert_eq!(
            near_verdict(0.97, (Some(600.0), Some(601.5))),
            NearVerdict::Merge
        );
        assert_eq!(
            near_verdict(0.97, (Some(600.0), Some(605.0))),
            NearVerdict::Ask
        );
        assert_eq!(near_verdict(0.97, (None, Some(605.0))), NearVerdict::Ask);
        assert_eq!(
            near_verdict(0.90, (Some(600.0), Some(600.0))),
            NearVerdict::Ask
        );
        assert_eq!(
            near_verdict(0.80, (Some(600.0), Some(600.0))),
            NearVerdict::Distinct
        );
        assert!(minhash("").is_empty());
        assert_eq!(jaccard(&[], &[]), 0.0);
        assert_eq!(minhash("one two").len(), MINHASH_SIZE);
    }
}
