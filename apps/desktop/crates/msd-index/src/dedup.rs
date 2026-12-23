//! Exact content-hash duplicate check. MinHash near-dup is reserved for later.

pub fn is_exact_duplicate(existing_sha: &str, incoming_sha: &str) -> bool {
    !existing_sha.is_empty() && existing_sha == incoming_sha
}
