//! Rerank stays off until the eval gate. RRF / BM25 order is kept.

use msd_types::RetrieveHit;

pub fn keep_fast_order(hits: Vec<RetrieveHit>) -> Vec<RetrieveHit> {
    hits
}
