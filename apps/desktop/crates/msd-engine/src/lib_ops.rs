//! Library operations over the in-memory engine.

use crate::engine::Engine;

pub fn transcript_count(engine: &Engine) -> usize {
    engine.transcript_count()
}
