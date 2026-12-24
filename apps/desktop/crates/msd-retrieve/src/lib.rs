//! Retrieval algorithms: BM25 helpers, dense vector index, RRF fusion, rerank, score floor,
//! deduplication and diversity, small-to-big windows, snippets, citations and seek links.
//! Storage lives in `msd-index`; the pipeline is assembled in `msd-engine`.

pub mod bm25;
pub mod cite;
pub mod coverage;
pub mod dense;
pub mod diversity;
pub mod expand;
pub mod floor;
pub mod fuse;
pub mod rerank;
pub mod seek;
pub mod snippet;

pub use bm25::{search_bm25, Bm25Doc};
pub use cite::{citation_line, format_timestamp, numbered_citation, segment_label, untimed_label};
pub use dense::{dense_ready, dense_search, encode, DenseHit, EncodedVector, VectorIndex};
pub use floor::{answerability, bucket, confidence_for, Confidence, FloorFeatures, FloorParams};
pub use fuse::{rrf, rrf_fuse, Fused, RRF_K};
pub use seek::{citation_link, in_app_seek, seek_url};
