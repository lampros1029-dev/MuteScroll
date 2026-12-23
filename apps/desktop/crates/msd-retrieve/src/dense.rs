//! Dense retrieval over int8 vectors. Keyword search stays available when no
//! vectors exist yet. The embedding model fills the store later.

#[derive(Debug, Clone, PartialEq)]
pub struct DenseHit {
    pub public_id: String,
    pub score: f32,
}

pub fn dense_ready(store_len: usize) -> bool {
    store_len > 0
}

pub fn cosine_i8(left: &[i8], right: &[i8]) -> f32 {
    if left.is_empty() || left.len() != right.len() {
        return 0.0;
    }
    let mut dot = 0i32;
    let mut left_norm = 0i32;
    let mut right_norm = 0i32;
    for (a, b) in left.iter().zip(right.iter()) {
        let a = i32::from(*a);
        let b = i32::from(*b);
        dot += a * b;
        left_norm += a * a;
        right_norm += b * b;
    }
    if left_norm == 0 || right_norm == 0 {
        return 0.0;
    }
    (dot as f32) / ((left_norm as f32).sqrt() * (right_norm as f32).sqrt())
}

pub fn dense_search(query: &[i8], store: &[(String, Vec<i8>)], limit: usize) -> Vec<DenseHit> {
    let mut hits: Vec<_> = store
        .iter()
        .map(|(public_id, values)| DenseHit {
            public_id: public_id.clone(),
            score: cosine_i8(query, values),
        })
        .collect();
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_the_closer_vector_first() {
        assert!(!dense_ready(0));
        let store = vec![
            ("near".into(), vec![120, 10]),
            ("far".into(), vec![-80, 40]),
        ];
        let hits = dense_search(&[127, 0], &store, 1);
        assert_eq!(hits[0].public_id, "near");
        assert!(dense_ready(store.len()));
    }
}
