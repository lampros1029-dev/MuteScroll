//! Optional cross-encoder rerank (ULTRAPLAN 3.9) over the top candidates. Final order is σ(ce),
//! ties broken by the RRF order. On error the RRF order is kept and the mode says "fast mode".

use msd_types::{Reranker, RetrieveHit};

use crate::floor::sigmoid;

/// Candidates sent to the reranker (R2 GPU top 30; R1 CPU would be 12).
pub const RERANK_TOP: usize = 30;

/// Pair text `«title» — chunk`, cut near `max_chars` at a sentence end when possible.
pub fn pair_text(title: &str, text: &str, max_chars: usize) -> String {
    let mut body: String = text.chars().take(max_chars).collect();
    if body.chars().count() < text.chars().count() {
        if let Some(cut) = body.rfind(['.', '!', '?', ';', '\u{037E}']) {
            if cut > max_chars / 2 {
                body.truncate(cut + 1);
            }
        }
    }
    format!("«{title}» — {body}")
}

/// Rerank `order` (indices into `passages`). Returns the new order and σ(ce) per index, or the
/// error message when the reranker failed (the caller keeps its order).
pub fn rerank_order(
    reranker: &dyn Reranker,
    query: &str,
    passages: &[String],
    order: &[usize],
    top: usize,
) -> Result<(Vec<usize>, Vec<Option<f32>>), String> {
    let take = order.len().min(top);
    let head: Vec<usize> = order[..take].to_vec();
    let texts: Vec<String> = head.iter().map(|i| passages[*i].clone()).collect();
    let scores = reranker.rerank(query, &texts)?;
    if scores.len() != texts.len() {
        return Err("The reranker returned a different number of scores.".to_string());
    }
    let mut sig: Vec<Option<f32>> = vec![None; passages.len()];
    let mut ranked: Vec<(usize, usize, f32)> = head
        .iter()
        .enumerate()
        .map(|(pos, idx)| {
            let s = sigmoid(f64::from(scores[pos])) as f32;
            sig[*idx] = Some(s);
            (pos, *idx, s)
        })
        .collect();
    ranked.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
    let mut out: Vec<usize> = ranked.into_iter().map(|(_, idx, _)| idx).collect();
    out.extend_from_slice(&order[take..]);
    Ok((out, sig))
}

/// Older helper: keep the fast order.
pub fn keep_fast_order(hits: Vec<RetrieveHit>) -> Vec<RetrieveHit> {
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ByLength;
    impl Reranker for ByLength {
        fn model_id(&self) -> String {
            "len".into()
        }
        fn rerank(&self, _: &str, passages: &[String]) -> Result<Vec<f32>, String> {
            Ok(passages.iter().map(|p| p.len() as f32).collect())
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

    #[test]
    fn reorders_the_head_and_keeps_the_tail() {
        let passages = vec!["a".to_string(), "ccc".into(), "bb".into(), "dddd".into()];
        let (order, sig) = rerank_order(&ByLength, "q", &passages, &[0, 1, 2, 3], 3).unwrap();
        assert_eq!(order, vec![1, 2, 0, 3]);
        assert!(sig[3].is_none());
        assert!(sig[1].unwrap() > sig[0].unwrap());
        assert!(rerank_order(&Broken, "q", &passages, &[0, 1], 3).is_err());
    }

    #[test]
    fn pair_text_cuts_at_a_sentence() {
        let text = "First sentence here. Second sentence that runs long.";
        assert_eq!(pair_text("T", text, 30), "«T» — First sentence here.");
    }
}
