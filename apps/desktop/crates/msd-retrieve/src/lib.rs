//! Retrieval: BM25 keyword search, snippets, citations. Dense/hybrid later.

pub mod bm25;
pub mod cite;
pub mod dense;
pub mod diversity;
pub mod expand;
pub mod floor;
pub mod fuse;
pub mod rerank;
pub mod seek;
pub mod snippet;

pub use bm25::{search_bm25, Bm25Doc};
pub use cite::{format_timestamp, untimed_label};
pub use dense::{dense_ready, dense_search, DenseHit};
pub use floor::confidence_for;
pub use fuse::rrf_fuse;
