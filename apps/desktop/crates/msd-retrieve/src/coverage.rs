//! Term coverage: the share of a query's distinct content stems found in a passage (its title
//! counts too). Recomputed in Rust from normalized text, so it matches what FTS matched.

use std::collections::HashSet;

use msd_normalize::{stem_token, V1Normalizer};
use msd_types::Normalizer;

/// Stems of `text` after NORMALIZER_V = 1, split the way FTS5 unicode61 splits words.
pub fn stems_of(text: &str, language: Option<&str>) -> HashSet<String> {
    let normalized = V1Normalizer.normalize_for_lang(text, language);
    let mut out = HashSet::new();
    let mut current = String::new();
    let flush = |word: &mut String, out: &mut HashSet<String>| {
        if !word.is_empty() {
            out.insert(stem_token(word, language));
            out.insert(std::mem::take(word));
        }
    };
    for ch in normalized.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch);
        } else {
            flush(&mut current, &mut out);
        }
    }
    flush(&mut current, &mut out);
    out
}

/// Coverage in [0, 1]. An empty query covers nothing.
pub fn term_coverage(content_stems: &[String], passage_stems: &HashSet<String>) -> f64 {
    if content_stems.is_empty() {
        return 0.0;
    }
    let found = content_stems
        .iter()
        .filter(|stem| passage_stems.contains(stem.as_str()))
        .count();
    found as f64 / content_stems.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_counts_distinct_content_stems() {
        let stems = stems_of("We kept the words as they were said.", Some("en"));
        let query = vec![
            stem_token("kept", Some("en")),
            stem_token("words", Some("en")),
            "zebra".into(),
        ];
        let coverage = term_coverage(&query, &stems);
        assert!((coverage - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(term_coverage(&[], &stems), 0.0);
    }

    #[test]
    fn greek_inflections_and_accents_match() {
        let stems = stems_of("Η οικονομία της Ελλάδας", Some("el"));
        assert_eq!(
            term_coverage(&[stem_token("οικονομιασ", Some("el"))], &stems),
            1.0
        );
    }
}
