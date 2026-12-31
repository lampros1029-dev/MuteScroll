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
pub fn term_coverage(
    content_stems: &[String],
    passage_stems: &HashSet<String>,
    language: Option<&str>,
) -> f64 {
    if content_stems.is_empty() {
        return 0.0;
    }
    let found: f64 = content_stems
        .iter()
        .map(|stem| {
            if passage_stems.contains(stem.as_str()) {
                1.0
            } else if language == Some("de") {
                compound_match(stem, passage_stems)
            } else {
                0.0
            }
        })
        .sum();
    found / content_stems.len() as f64
}

/// German writes a thing and what it is made of as one word, so a question about "Läuse" is about
/// the "Blattläuse" of a talk, and one about "Tomatenpflanzen" about its "Tomaten" and "Pflanzen".
/// 1 for the main word of a passage's compound or both parts of the question's, 0.5 for one part.
fn compound_match(stem: &str, passage_stems: &HashSet<String>) -> f64 {
    // Bytes are letters here: German words are folded to a-z before they are stemmed.
    let long = |word: &str, least: usize| {
        word.len() >= least && word.bytes().all(|byte| byte.is_ascii_lowercase())
    };
    if !long(stem, 4) {
        return 0.0;
    }
    let (mut head, mut first, mut part) = (0usize, 0usize, 0.0f64);
    for word in passage_stems.iter().filter(|word| long(word, 4)) {
        if word.len() >= stem.len() + 3 {
            if word.ends_with(stem) {
                return 1.0;
            }
            if stem.len() >= 5 && word.starts_with(stem) {
                part = 0.5;
            }
        } else if stem.len() >= word.len() + 3 {
            if stem.ends_with(word.as_str()) {
                head = head.max(word.len());
            }
            if stem.starts_with(word.as_str()) {
                first = first.max(word.len());
            }
        }
    }
    // Up to two letters join the parts: "Arbeit-s-zeit", "Tomate-n-pflanze".
    if head > 0 && first > 0 && head + first + 2 >= stem.len() {
        1.0
    } else if head >= 5 || first >= 5 {
        0.5
    } else {
        part
    }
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
        let coverage = term_coverage(&query, &stems, Some("en"));
        assert!((coverage - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(term_coverage(&[], &stems, Some("en")), 0.0);
    }

    #[test]
    fn greek_inflections_and_accents_match() {
        let stems = stems_of("Η οικονομία της Ελλάδας", Some("el"));
        assert_eq!(
            term_coverage(&[stem_token("οικονομιασ", Some("el"))], &stems, Some("el")),
            1.0
        );
    }

    #[test]
    fn german_compounds_meet_their_parts() {
        let talk = "Gegen Blattläuse hilft Seifenwasser. Die Tomaten kommen erst im Mai raus, \
                    andere Pflanzen früher. Der Akku hält im Winter kürzer.";
        let stems = stems_of(talk, Some("de"));
        let share = |word: &str| {
            let word = V1Normalizer.normalize_for_lang(word, Some("de"));
            term_coverage(&[stem_token(&word, Some("de"))], &stems, Some("de"))
        };
        for word in ["Läuse", "Tomatenpflanzen", "Tomate", "Wasser", "Blattläuse"] {
            assert_eq!(share(word), 1.0, "{word}");
        }
        assert_eq!(share("Tomatensorten"), 0.5);
        for word in ["Hochzeitsfotos", "Erbschaftssteuer", "Reis", "Kamera"] {
            assert_eq!(share(word), 0.0, "{word}");
        }
        // Only German writes them together.
        let english = stems_of("a bathroom", Some("en"));
        assert_eq!(term_coverage(&["room".into()], &english, Some("en")), 0.0);
    }
}
