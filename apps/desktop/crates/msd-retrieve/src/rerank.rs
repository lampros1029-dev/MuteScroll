//! Optional cross-encoder rerank (ULTRAPLAN 3.9) over the top of the fused list.
//!
//! The reranker reads the question and one passage together, so it tells "about the same thing"
//! from "answers it" better than two separate vectors can. It gets the first [`RERANK_TOP`]
//! passages, each cut to the [`RERANK_CHARS`] characters that share the most words with the
//! question. On a private set of 1,079 talks (280 questions, 25 Dec 2026; Recall@5 / MRR@10):
//! no reranker 0.795 / 0.700, whole passages 0.849 / 0.766, these 600 characters 0.834 / 0.759 in
//! half the time (the difference is within noise), the first 600 characters 0.829 / 0.734.
//!
//! The final order mixes both opinions by rank, 70% reranker and 30% fusion, so one odd score
//! cannot bury a passage both searches agree on. On error the fused order is kept and the mode
//! says "fast mode".

use std::collections::HashSet;

use msd_types::{Reranker, RetrieveHit};

use crate::coverage::stems_of;
use crate::floor::sigmoid;

/// Candidates sent to the reranker.
pub const RERANK_TOP: usize = 20;
/// Characters of one passage the reranker reads.
pub const RERANK_CHARS: usize = 600;
/// The reranker's share of the final order; the fused order has the rest.
pub const RERANK_WEIGHT: f64 = 0.7;
/// Rank constant of the mix, the same as the fusion's.
const MIX_K: f64 = 20.0;

/// The part of `text` (at most `max_chars` characters) holding the most distinct `content_stems`
/// of the question; the earliest one on a tie. Parts start at a sentence or, inside long
/// sentences, at a word. A passage that fits is returned whole.
pub fn best_window<'t>(
    text: &'t str,
    content_stems: &[String],
    language: Option<&str>,
    max_chars: usize,
) -> &'t str {
    // Byte offset of every character, plus the end.
    let mut at: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let len = at.len();
    if len <= max_chars || max_chars == 0 {
        return text;
    }
    at.push(text.len());

    let wanted: HashSet<&str> = content_stems.iter().map(String::as_str).collect();
    let chars: Vec<char> = text.chars().collect();
    let half = max_chars / 2;
    // Words of the question found in the text: (first character, one past the last, which).
    let mut found: Vec<(usize, usize, usize)> = Vec::new();
    let mut starts: Vec<usize> = vec![0];
    let mut last_start = 0;
    let mut sentence_end = false;
    let mut i = 0;
    while i < len {
        if !chars[i].is_alphanumeric() {
            sentence_end |= matches!(chars[i], '.' | '!' | '?' | ';' | '\u{037E}');
            i += 1;
            continue;
        }
        let from = i;
        while i < len && chars[i].is_alphanumeric() {
            i += 1;
        }
        if from > 0 && (sentence_end || from - last_start >= half) {
            starts.push(from);
            last_start = from;
        }
        sentence_end = false;
        for stem in stems_of(&text[at[from]..at[i]], language) {
            if let Some(which) = content_stems.iter().position(|s| *s == stem) {
                if wanted.contains(stem.as_str()) {
                    found.push((from, i, which));
                }
            }
        }
    }

    let count = |start: usize| {
        found
            .iter()
            .filter(|(from, to, _)| *from >= start && *to <= start + max_chars)
            .map(|(_, _, which)| *which)
            .collect::<HashSet<usize>>()
            .len()
    };
    let mut best = (count(0), 0);
    for start in starts.into_iter().skip(1) {
        // A part shorter than half the size says too little.
        if start + half > len {
            break;
        }
        let n = count(start);
        if n > best.0 {
            best = (n, start);
        }
    }
    let start = best.1;
    &text[at[start]..at[(start + max_chars).min(len)]]
}

/// One reranked passage of the head, best first.
#[derive(Debug, Clone, PartialEq)]
pub struct Reranked {
    /// Index into the passages given to [`rerank_head`].
    pub index: usize,
    /// σ(cross-encoder score).
    pub ce: f32,
    /// Mixed ranking score; always above [`tail_score`] of the passages behind the head.
    pub score: f64,
}

fn share(rank: usize) -> f64 {
    1.0 / (MIX_K + rank as f64 + 1.0)
}

/// Ranking score of a passage the reranker did not read, at `position` in the fused list.
pub fn tail_score(position: usize) -> f64 {
    (1.0 - RERANK_WEIGHT) * share(position)
}

/// Rerank the head of the fused list (`passages`, in fused order) with the scores the reranker
/// has ready: the head ends before the first passage it has not read. The error message when it
/// has read none, failed or answered nonsense: the caller keeps its order.
pub fn rerank_head(
    reranker: &dyn Reranker,
    query: &str,
    passages: &[String],
) -> Result<Vec<Reranked>, String> {
    let ready = reranker.ready_scores(query, passages)?;
    if ready.len() != passages.len() {
        return Err("The reranker returned a different number of scores.".to_string());
    }
    let scores: Vec<f32> = ready.into_iter().map_while(|score| score).collect();
    if scores.is_empty() && !passages.is_empty() {
        return Err("The reranker has not read these passages.".to_string());
    }
    if scores.iter().any(|s| !s.is_finite()) {
        return Err("The reranker returned a score that is not a number.".to_string());
    }
    let mut by_score: Vec<usize> = (0..scores.len()).collect();
    by_score.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]).then(a.cmp(b)));
    let mut out: Vec<Reranked> = by_score
        .into_iter()
        .enumerate()
        .map(|(rank, index)| Reranked {
            index,
            ce: sigmoid(f64::from(scores[index])) as f32,
            score: RERANK_WEIGHT * share(rank) + tail_score(index),
        })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.index.cmp(&b.index)));
    Ok(out)
}

/// A best passage below this is no clear match, and says nothing about the others.
const CLEAR_MATCH: f32 = 0.1;
/// The part of the best score an answer's passage must have.
const ANSWER_SHARE: f32 = 0.02;

/// Which ranked passages an answer should be written from, given their reranker scores (σ). The
/// small answer model mixes up what it reads: next to the right talk it also quoted a Greek one
/// for a Portuguese question (31 Dec 2026). When the best passage is a clear match, those the
/// reranker finds fifty times less relevant stay out. Of 343 private questions one lost its
/// answer this way (5% instead of 2%: four), and in the mixed test library 138 of 418 unrelated
/// passages were left. Search still shows them all.
pub fn for_the_answer(scores: &[Option<f32>]) -> Vec<bool> {
    let best = scores.iter().flatten().copied().fold(0.0, f32::max);
    scores
        .iter()
        .map(|score| best < CLEAR_MATCH || score.is_none_or(|s| s >= best * ANSWER_SHARE))
        .collect()
}

/// Older helper: keep the fast order.
pub fn keep_fast_order(hits: Vec<RetrieveHit>) -> Vec<RetrieveHit> {
    hits
}

#[cfg(test)]
mod tests {
    use msd_normalize::stem_token;

    use super::*;

    struct Fixed(Vec<f32>);
    impl Reranker for Fixed {
        fn model_id(&self) -> String {
            "fixed".into()
        }
        fn rerank(&self, _: &str, _: &[String]) -> Result<Vec<f32>, String> {
            Ok(self.0.clone())
        }
    }

    struct Broken;
    impl Reranker for Broken {
        fn model_id(&self) -> String {
            "broken".into()
        }
        fn rerank(&self, _: &str, _: &[String]) -> Result<Vec<f32>, String> {
            Err("down".into())
        }
    }

    fn passages(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("passage {i}")).collect()
    }

    fn order(scores: &[f32]) -> Vec<usize> {
        rerank_head(&Fixed(scores.to_vec()), "q", &passages(scores.len()))
            .unwrap()
            .into_iter()
            .map(|r| r.index)
            .collect()
    }

    #[test]
    fn the_reranker_leads_and_the_fused_order_breaks_near_ties() {
        // The reranker's favourite goes first even from second place.
        assert_eq!(order(&[-5.0, 5.0]), vec![1, 0]);
        // Equal scores keep the fused order.
        assert_eq!(order(&[1.0, 1.0, 1.0]), vec![0, 1, 2]);
        // Its favourite from the bottom of a full list climbs into the first five, behind only
        // passages the fusion put at the very top.
        let mut scores = vec![0.0; RERANK_TOP];
        scores[RERANK_TOP - 1] = 4.0;
        assert_eq!(order(&scores)[..5], [0, 1, 2, RERANK_TOP - 1, 3]);
    }

    #[test]
    fn every_reranked_passage_stays_ahead_of_the_unread_tail() {
        let mut scores: Vec<f32> = (0..RERANK_TOP).map(|i| -(i as f32)).collect();
        scores.reverse();
        let head = rerank_head(&Fixed(scores), "q", &passages(RERANK_TOP)).unwrap();
        for pair in head.windows(2) {
            assert!(pair[0].score >= pair[1].score);
        }
        assert!(head.last().unwrap().score > tail_score(RERANK_TOP));
        assert!(tail_score(RERANK_TOP) > tail_score(RERANK_TOP + 1));
        assert!(head.iter().all(|r| (0.0..=1.0).contains(&r.ce)));
    }

    #[test]
    fn a_failed_or_nonsense_answer_is_an_error() {
        assert!(rerank_head(&Broken, "q", &passages(2)).is_err());
        assert!(rerank_head(&Fixed(vec![1.0]), "q", &passages(2)).is_err());
        assert!(rerank_head(&Fixed(vec![1.0, f32::NAN]), "q", &passages(2)).is_err());
        assert_eq!(rerank_head(&Fixed(vec![]), "q", &[]).unwrap(), vec![]);
    }

    #[test]
    fn an_answer_leaves_out_what_has_nothing_to_do_with_it() {
        let kept = |scores: &[Option<f32>]| for_the_answer(scores);
        assert_eq!(
            kept(&[Some(0.86), Some(0.001), Some(0.3), Some(0.018)]),
            [true, false, true, true]
        );
        // No clear match, or nothing read: all stay.
        assert_eq!(kept(&[Some(0.06), Some(0.0001)]), [true, true]);
        assert_eq!(kept(&[None, None]), [true, true]);
        assert_eq!(kept(&[Some(0.9), None]), [true, true]);
        assert!(kept(&[]).is_empty());
    }

    fn stems(words: &[&str], language: &str) -> Vec<String> {
        words
            .iter()
            .flat_map(|w| {
                let mut s: Vec<String> = stems_of(w, Some(language)).into_iter().collect();
                s.sort_by_key(|x| *x != stem_token(x, Some(language)));
                s.truncate(1);
                s
            })
            .collect()
    }

    #[test]
    fn the_window_is_the_part_that_shares_the_most_words() {
        let filler = "Nothing about it here at all. ".repeat(40);
        let text = format!("{filler}The bakery raised its prices in March. {filler}");
        let window = best_window(&text, &stems(&["bakery", "prices"], "en"), Some("en"), 300);
        assert!(
            window.contains("bakery raised its prices"),
            "{}",
            window.len()
        );
        assert_eq!(window.chars().count(), 300);
        assert!(window.starts_with(char::is_uppercase));
        // Nothing shared: the beginning.
        let none = best_window(&text, &stems(&["zebra"], "en"), Some("en"), 300);
        assert!(text.starts_with(none));
        // It fits: whole.
        assert_eq!(best_window("Short.", &[], Some("en"), 300), "Short.");
    }

    #[test]
    fn windows_cut_greek_and_unbroken_text_at_characters() {
        let filler = "Τίποτα σχετικό εδώ. ".repeat(40);
        let text = format!("{filler}Ο φούρνος ανέβασε τις τιμές. {filler}");
        let window = best_window(&text, &stems(&["τιμές"], "el"), Some("el"), 200);
        assert!(window.contains("τιμές"));
        assert_eq!(window.chars().count(), 200);
        // No sentence ends and no spaces: still a valid cut.
        let solid = "ω".repeat(5_000);
        assert_eq!(
            best_window(&solid, &stems(&["τιμές"], "el"), Some("el"), 600)
                .chars()
                .count(),
            600
        );
        for size in [1, 2, 7, 599] {
            let _ = best_window(&text, &stems(&["τιμές"], "el"), Some("el"), size);
        }
    }
}
