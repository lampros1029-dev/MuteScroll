//! Weighted reciprocal-rank fusion (ULTRAPLAN 3.8): `score(d) = Σ_i w_i / (k + rank_i(d))`,
//! ranks from 1. Lists that do not contain a document add nothing.

use std::collections::HashMap;

use msd_types::RetrieveHit;

pub const RRF_K: f64 = 60.0;

/// One fused document with the rank it had in each input list (1-based).
#[derive(Debug, Clone, PartialEq)]
pub struct Fused {
    pub id: i64,
    pub score: f64,
    pub ranks: Vec<Option<u32>>,
}

/// Fuse ranked id lists. Ties break by best single rank, then by id, so output is stable.
pub fn rrf(lists: &[(&[i64], f64)], k: f64) -> Vec<Fused> {
    let mut table: HashMap<i64, Fused> = HashMap::new();
    for (list_index, (ids, weight)) in lists.iter().enumerate() {
        for (rank0, id) in ids.iter().enumerate() {
            let rank = rank0 as u32 + 1;
            let entry = table.entry(*id).or_insert_with(|| Fused {
                id: *id,
                score: 0.0,
                ranks: vec![None; lists.len()],
            });
            if entry.ranks[list_index].is_none() {
                entry.ranks[list_index] = Some(rank);
                entry.score += weight / (k + f64::from(rank));
            }
        }
    }
    let mut fused: Vec<Fused> = table.into_values().collect();
    fused.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| best_rank(a).cmp(&best_rank(b)))
            .then(a.id.cmp(&b.id))
    });
    fused
}

fn best_rank(item: &Fused) -> u32 {
    item.ranks
        .iter()
        .flatten()
        .copied()
        .min()
        .unwrap_or(u32::MAX)
}

/// Older helper over hits keyed by `public_id` (equal weights). Keyword-only stays unchanged.
pub fn rrf_fuse(bm25: &[RetrieveHit], dense: &[RetrieveHit], k: f64) -> Vec<RetrieveHit> {
    if dense.is_empty() {
        return bm25.to_vec();
    }
    let mut ids: HashMap<String, i64> = HashMap::new();
    let mut hits: HashMap<i64, RetrieveHit> = HashMap::new();
    let mut key = |hit: &RetrieveHit| -> i64 {
        let next = ids.len() as i64;
        let id = *ids.entry(hit.public_id.clone()).or_insert(next);
        hits.entry(id).or_insert_with(|| hit.clone());
        id
    };
    let a: Vec<i64> = bm25.iter().map(&mut key).collect();
    let b: Vec<i64> = dense.iter().map(&mut key).collect();
    rrf(&[(&a, 1.0), (&b, 1.0)], k)
        .into_iter()
        .filter_map(|fused| {
            let mut hit = hits.remove(&fused.id)?;
            hit.score = fused.score;
            Some(hit)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rrf_matches_the_formula() {
        let bm25 = [10i64, 20, 30];
        let dense = [30i64, 10];
        let fused = rrf(&[(&bm25, 1.0), (&dense, 1.0)], 60.0);
        let score = |id: i64| fused.iter().find(|f| f.id == id).unwrap().score;
        assert!((score(10) - (1.0 / 61.0 + 1.0 / 62.0)).abs() < 1e-12);
        assert!((score(30) - (1.0 / 63.0 + 1.0 / 61.0)).abs() < 1e-12);
        assert!((score(20) - 1.0 / 62.0).abs() < 1e-12);
        assert_eq!(fused[0].id, 10);
        assert_eq!(fused[0].ranks, vec![Some(1), Some(2)]);
        assert_eq!(
            fused.iter().find(|f| f.id == 20).unwrap().ranks,
            vec![Some(2), None]
        );
    }

    #[test]
    fn weights_shift_the_order() {
        let bm25 = [1i64, 2];
        let dense = [2i64, 1];
        assert_eq!(rrf(&[(&bm25, 1.5), (&dense, 1.0)], 60.0)[0].id, 1);
        assert_eq!(rrf(&[(&bm25, 1.0), (&dense, 1.5)], 60.0)[0].id, 2);
    }

    #[test]
    fn duplicates_inside_one_list_count_once() {
        let list = [5i64, 5, 6];
        let fused = rrf(&[(&list, 1.0)], 60.0);
        assert!((fused[0].score - 1.0 / 61.0).abs() < 1e-12);
    }
}
