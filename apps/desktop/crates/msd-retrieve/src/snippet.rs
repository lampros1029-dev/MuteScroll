//! Query-biased snippet: sentences scored by matched stems.

use msd_normalize::{stem_token, tokens, V1Normalizer};
use msd_types::Normalizer;

pub fn query_biased_snippet(
    text: &str,
    query: &str,
    language: Option<&str>,
    max_chars: usize,
) -> String {
    let sentences = split_sentences(text);
    if sentences.is_empty() {
        return text.chars().take(max_chars).collect();
    }
    let query_norm = V1Normalizer.normalize_for_lang(query, language);
    let query_stems: Vec<String> = tokens(&query_norm)
        .into_iter()
        .map(|token| stem_token(&token, language))
        .collect();
    let mut best_start = 0usize;
    let mut best_end = 1usize;
    let mut best_score = -1.0f64;
    for start in 0..sentences.len() {
        let mut window = String::new();
        for (end, sentence) in sentences.iter().enumerate().skip(start) {
            if !window.is_empty() {
                window.push(' ');
            }
            window.push_str(sentence);
            if window.chars().count() > max_chars && end > start {
                break;
            }
            let score = score_window(&window, &query_stems, language);
            if score > best_score {
                best_score = score;
                best_start = start;
                best_end = end + 1;
            }
        }
    }
    // No query word in the passage (a dense-only hit): return the passage from its start, cut at
    // a sentence end, so the citation keeps the whole chunk span.
    if best_score <= 0.0 {
        return leading_text(&sentences, max_chars);
    }
    // Trim sentences without a query term from both ends, so the snippet (and the timestamp
    // derived from it) starts at the matching line.
    let hits = |index: usize| score_window(&sentences[index], &query_stems, language) > 0.0;
    while best_end - best_start > 1 && !hits(best_start) {
        best_start += 1;
    }
    while best_end - best_start > 1 && !hits(best_end - 1) {
        best_end -= 1;
    }
    // Short matches get following context (then preceding) up to about 300 characters.
    let length = |a: usize, b: usize| {
        sentences[a..b]
            .iter()
            .map(|s| s.chars().count() + 1)
            .sum::<usize>()
    };
    let context = CONTEXT_CHARS.min(max_chars);
    while length(best_start, best_end) < context {
        if best_end < sentences.len() && length(best_start, best_end + 1) <= max_chars {
            best_end += 1;
        } else if best_start > 0
            && length(best_start - 1, best_end) <= max_chars
            && best_score <= 0.0
        {
            best_start -= 1;
        } else {
            break;
        }
    }
    let snippet = sentences[best_start..best_end].join(" ");
    if snippet.chars().count() <= max_chars {
        snippet
    } else {
        snippet.chars().take(max_chars).collect()
    }
}

/// Whole sentences from the start, up to `max_chars` (at least one sentence, cut if needed).
fn leading_text(sentences: &[String], max_chars: usize) -> String {
    let mut out = String::new();
    for sentence in sentences {
        let next = if out.is_empty() {
            sentence.chars().count()
        } else {
            out.chars().count() + 1 + sentence.chars().count()
        };
        if next > max_chars && !out.is_empty() {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(sentence);
    }
    out.chars().take(max_chars).collect()
}

/// Snippets shorter than this get neighbouring sentences for context.
const CONTEXT_CHARS: usize = 300;

fn score_window(text: &str, query_stems: &[String], language: Option<&str>) -> f64 {
    let normalized = V1Normalizer.normalize_for_lang(text, language);
    let stems: Vec<String> = tokens(&normalized)
        .into_iter()
        .map(|token| stem_token(&token, language))
        .collect();
    let mut score = 0.0;
    for stem in query_stems {
        if stems.iter().any(|item| item == stem) {
            score += 1.0;
        }
        if stem.chars().any(|ch| ch.is_ascii_digit()) && normalized.contains(stem) {
            score += 0.5;
        }
    }
    score
}

fn split_sentences(text: &str) -> Vec<String> {
    // A sentence ends at . ! ? ; … or the Greek question mark when whitespace or the end of the
    // text follows, so decimals ("3.5%"), times ("12:30") and dotted acronyms stay whole.
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        current.push(ch);
        let ends = matches!(ch, '.' | '!' | '?' | ';' | '…' | '\u{037E}')
            && chars
                .peek()
                .map(|next| next.is_whitespace())
                .unwrap_or(true);
        if ends {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
            current.clear();
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
    if out.is_empty() {
        vec![text.to_string()]
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_starts_at_the_matching_sentence() {
        let text = "First paragraph about apples. Second paragraph about pricing.";
        assert_eq!(
            query_biased_snippet(text, "pricing", Some("en"), 1200),
            "Second paragraph about pricing."
        );
    }

    #[test]
    fn short_matches_get_following_context_and_long_text_is_capped() {
        let text = "Pricing is here. Then a second sentence. And a third one follows.";
        assert_eq!(
            query_biased_snippet(text, "pricing", Some("en"), 1200),
            text
        );
        let long = "word ".repeat(600);
        assert!(
            query_biased_snippet(&long, "word", Some("en"), 1200)
                .chars()
                .count()
                <= 1200
        );
    }

    #[test]
    fn no_matching_word_returns_the_passage_start() {
        let text = "Φακές και φασόλια. Δύο φορές την εβδομάδα. Και ψάρι.";
        assert_eq!(
            query_biased_snippet(text, "beans lentils", Some("en"), 1200),
            text
        );
    }

    #[test]
    fn decimals_do_not_end_sentences() {
        let text = "What about churn? It was hard. Monthly churn was 3.5% when we started.";
        assert_eq!(
            query_biased_snippet(text, "monthly churn 3.5%", Some("en"), 40),
            "Monthly churn was 3.5% when we started."
        );
        assert_eq!(
            split_sentences("Pay 3.5 now. Then 12:30."),
            vec!["Pay 3.5 now.", "Then 12:30."]
        );
    }

    #[test]
    fn greek_numbers_score() {
        let text = "Άσχετη πρόταση εδώ. Η τιμή ανέβηκε 3,5% τον Μάρτιο.";
        assert_eq!(
            query_biased_snippet(text, "3,5%", Some("el"), 1200),
            "Η τιμή ανέβηκε 3,5% τον Μάρτιο."
        );
    }
}
