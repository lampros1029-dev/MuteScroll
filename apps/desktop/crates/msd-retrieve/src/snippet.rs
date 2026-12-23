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
        for end in start..sentences.len() {
            if !window.is_empty() {
                window.push(' ');
            }
            window.push_str(&sentences[end]);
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
    let snippet = sentences[best_start..best_end].join(" ");
    if snippet.chars().count() <= max_chars {
        snippet
    } else {
        snippet.chars().take(max_chars).collect()
    }
}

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
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?' | ';' | '…' | '\u{037E}') {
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
