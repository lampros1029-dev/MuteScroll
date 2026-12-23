//! FTS5 query builder. Index text and queries share NORMALIZER_V = 1.

use std::collections::HashSet;

use msd_normalize::noise::{STOPWORDS_EL, STOPWORDS_EN};
use msd_normalize::{stem_token, tokens, V1Normalizer};
use msd_types::Normalizer;

/// BM25 column weights from ultraplan 3.6: title, speakers, body, stem, phon.
pub const BM25_WEIGHTS: [f64; 5] = [2.5, 0.3, 1.0, 0.6, 0.0];

pub fn fts_document(
    title: &str,
    speakers: &[String],
    body: &str,
    language: Option<&str>,
) -> (String, String, String, String, String) {
    let title_n = V1Normalizer.normalize_for_lang(title, language);
    let speakers_n = V1Normalizer.normalize_for_lang(&speakers.join(" "), language);
    let body_n = V1Normalizer.normalize_for_lang(body, language);
    let body_tokens = tokens(&body_n);
    let stem = body_tokens
        .iter()
        .map(|token| stem_token(token, language))
        .collect::<Vec<_>>()
        .join(" ");
    (title_n, speakers_n, body_n, stem, String::new())
}

pub fn match_query(query: &str, language: Option<&str>) -> Option<String> {
    let (phrases, rest) = split_phrases(query);
    let normalized = V1Normalizer.normalize_for_lang(&rest, language);
    let raw = tokens(&normalized);
    if raw.is_empty() && phrases.is_empty() {
        return None;
    }
    let stop = stopwords(language);
    let content: Vec<String> = raw
        .iter()
        .filter(|token| !stop.contains(&token.as_str()))
        .cloned()
        .collect();
    let chosen = if content.len() >= 3 { content } else { raw };
    let mut body_terms: Vec<String> = chosen.iter().map(|token| fts_token(token)).collect();
    body_terms.retain(|token| !token.is_empty());
    let mut stem_terms: Vec<String> = chosen
        .iter()
        .map(|token| fts_token(&stem_token(token, language)))
        .collect();
    stem_terms.retain(|token| !token.is_empty());
    body_terms.sort();
    body_terms.dedup();
    stem_terms.sort();
    stem_terms.dedup();

    let mut parts = Vec::new();
    if !body_terms.is_empty() {
        parts.push(format!("{{body}}: {}", body_terms.join(" OR ")));
    }
    if !stem_terms.is_empty() {
        parts.push(format!("{{stem}}: {}", stem_terms.join(" OR ")));
    }
    for phrase in phrases {
        let phrase_n = V1Normalizer.normalize_for_lang(&phrase, language);
        let phrase_tokens: Vec<String> = tokens(&phrase_n)
            .into_iter()
            .map(|token| fts_token(&token))
            .filter(|token| !token.is_empty())
            .collect();
        if !phrase_tokens.is_empty() {
            parts.push(format!("{{body}}: \"{}\"", phrase_tokens.join(" ")));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" OR "))
    }
}

fn split_phrases(query: &str) -> (Vec<String>, String) {
    let mut phrases = Vec::new();
    let mut rest = String::new();
    let mut chars = query.chars().peekable();
    while let Some(ch) = chars.next() {
        let closer = match ch {
            '"' => Some('"'),
            '«' => Some('»'),
            '“' => Some('”'),
            _ => None,
        };
        if let Some(end) = closer {
            let mut phrase = String::new();
            for next in chars.by_ref() {
                if next == end {
                    break;
                }
                phrase.push(next);
            }
            if !phrase.trim().is_empty() {
                phrases.push(phrase);
            }
        } else {
            rest.push(ch);
        }
    }
    (phrases, rest)
}

fn fts_token(token: &str) -> String {
    token
        .chars()
        .filter(|ch| ch.is_alphanumeric() || *ch == '_')
        .collect()
}

fn stopwords(language: Option<&str>) -> HashSet<&'static str> {
    let list = if language == Some("el") {
        STOPWORDS_EL
    } else {
        STOPWORDS_EN
    };
    list.iter().copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_or_query_for_content_words() {
        let query = match_query("kept the words", Some("en")).unwrap();
        assert!(query.contains("{body}:"));
        assert!(query.contains("kept") || query.contains("keep"));
    }

    #[test]
    fn greek_unaccented_query_normalizes() {
        let query = match_query("οικονομια", Some("el")).unwrap();
        assert!(query.contains("οικονομ"));
    }
}
