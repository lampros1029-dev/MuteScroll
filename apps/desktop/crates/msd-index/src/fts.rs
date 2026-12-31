//! FTS5 documents and query builder. Index text and queries share NORMALIZER_V = 1.

use std::collections::HashSet;

use msd_normalize::noise::STOPWORDS_EN;
use msd_normalize::{stem_token, tokens, V1Normalizer};
use msd_types::Normalizer;

/// BM25 column weights from ultraplan 3.6: title, speakers, body, stem, phon.
pub const BM25_WEIGHTS: [f64; 5] = [2.5, 0.3, 1.0, 0.6, 0.0];

/// Longest query kept (distinct terms); the rest is dropped.
const MAX_QUERY_TERMS: usize = 32;

pub fn fts_document(
    title: &str,
    speakers: &[String],
    body: &str,
    language: Option<&str>,
) -> (String, String, String, String, String) {
    let title_n = V1Normalizer.normalize_for_lang(title, language);
    let speakers_n = V1Normalizer.normalize_for_lang(&speakers.join(" "), language);
    let body_n = V1Normalizer.normalize_for_lang(body, language);
    let stem = word_tokens(&body_n)
        .iter()
        .map(|token| stem_token(token, language))
        .collect::<Vec<_>>()
        .join(" ");
    (title_n, speakers_n, body_n, stem, String::new())
}

/// Normalized query pieces shared by FTS, term coverage and snippets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryTerms {
    /// Tokens used for matching (stopwords pruned when at least 3 content tokens remain).
    pub tokens: Vec<String>,
    /// Stems of `tokens`.
    pub stems: Vec<String>,
    /// Distinct content stems (stopwords removed) for term coverage.
    pub content_stems: Vec<String>,
    /// Quoted phrases, each as its normalized tokens.
    pub phrases: Vec<Vec<String>>,
}

pub fn query_terms(query: &str, language: Option<&str>) -> QueryTerms {
    let (phrases_raw, rest) = split_phrases(query);
    let mut raw = word_tokens(&V1Normalizer.normalize_for_lang(&rest, language));
    // Numbers are spelled differently by language (1.000 is a decimal in English, a thousand
    // in the others); add the other reading so either spelling finds the passage.
    let other = match language {
        None | Some("en") => "el",
        Some(_) => "en",
    };
    for token in word_tokens(&V1Normalizer.normalize_for_lang(&rest, Some(other))) {
        if token.chars().any(|ch| ch.is_ascii_digit()) && !raw.contains(&token) {
            raw.push(token);
        }
    }
    let stop = stopwords(language);
    let content: Vec<String> = raw
        .iter()
        .filter(|token| !stop.contains(token.as_str()))
        .cloned()
        .collect();
    let mut chosen = if content.len() >= 3 {
        content.clone()
    } else {
        raw
    };
    dedup_keep_order(&mut chosen);
    chosen.truncate(MAX_QUERY_TERMS);
    let stems: Vec<String> = chosen
        .iter()
        .map(|token| stem_token(token, language))
        .collect();
    let mut content_stems: Vec<String> = content
        .iter()
        .map(|token| stem_token(token, language))
        .collect();
    if content_stems.is_empty() {
        content_stems = stems.clone();
    }
    let phrases: Vec<Vec<String>> = phrases_raw
        .iter()
        .map(|phrase| word_tokens(&V1Normalizer.normalize_for_lang(phrase, language)))
        .filter(|tokens| !tokens.is_empty())
        .collect();
    // Quoted words count for coverage too (a query can be only a quoted phrase).
    for token in phrases.iter().flatten() {
        if !stop.contains(token.as_str()) {
            content_stems.push(stem_token(token, language));
        }
    }
    dedup_keep_order(&mut content_stems);
    QueryTerms {
        tokens: chosen,
        stems,
        content_stems,
        phrases,
    }
}

/// FTS5 MATCH expression: `{title body}: (t1 OR t2 …) OR {stem}: (s1 OR …)`, AND every quoted
/// phrase (exact, on the body). `None` when the query has no searchable term.
/// The terms of a question whose words do not say its language ("budget de départ 145 euros"
/// beside German and French talks): the words and stems of every language given. A word that only
/// joins others in one of them ("de") is left out while three real ones remain.
pub fn query_terms_in(query: &str, languages: &[String]) -> QueryTerms {
    let [first, rest @ ..] = languages else {
        return query_terms(query, None);
    };
    let mut all = query_terms(query, Some(first));
    for language in rest {
        let more = query_terms(query, Some(language));
        all.tokens.extend(more.tokens);
        all.stems.extend(more.stems);
        all.content_stems.extend(more.content_stems);
    }
    if !rest.is_empty() {
        let joins = |token: &str| {
            let any = |language: &String| stopwords(Some(language)).contains(token);
            languages.iter().any(any)
        };
        let lists = [
            (&mut all.tokens, 3),
            (&mut all.stems, 3),
            (&mut all.content_stems, 1),
        ];
        for (list, enough) in lists {
            dedup_keep_order(list);
            if list.iter().filter(|token| !joins(token)).count() >= enough {
                list.retain(|token| !joins(token));
            }
        }
    }
    all
}

pub fn match_query(query: &str, language: Option<&str>) -> Option<String> {
    match_terms(&query_terms(query, language))
}

/// The FTS5 expression for a question's terms, or `None` when it has none.
pub fn match_terms(terms: &QueryTerms) -> Option<String> {
    let quote = |token: &String| format!("\"{}\"", token.replace('"', ""));
    let mut body_terms: Vec<String> = terms.tokens.iter().map(quote).collect();
    body_terms.dedup();
    let mut stem_terms: Vec<String> = terms
        .stems
        .iter()
        .filter(|stem| !stem.is_empty())
        .map(quote)
        .collect();
    stem_terms.sort();
    stem_terms.dedup();
    let mut any = Vec::new();
    if !body_terms.is_empty() {
        any.push(format!("{{title body}} : ({})", body_terms.join(" OR ")));
    }
    if !stem_terms.is_empty() {
        any.push(format!("{{stem}} : ({})", stem_terms.join(" OR ")));
    }
    let phrases: Vec<String> = terms
        .phrases
        .iter()
        .map(|tokens| format!("{{body}} : \"{}\"", tokens.join(" ").replace('"', "")))
        .collect();
    match (any.is_empty(), phrases.is_empty()) {
        (true, true) => None,
        (true, false) => Some(phrases.join(" AND ")),
        (false, true) => Some(any.join(" OR ")),
        (false, false) => Some(format!(
            "({}) AND {}",
            any.join(" OR "),
            phrases.join(" AND ")
        )),
    }
}

/// Word tokens the way FTS5 unicode61 splits them: runs of letters and digits.
pub fn word_tokens(normalized: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in tokens(normalized) {
        let mut current = String::new();
        for ch in token.chars() {
            if ch.is_alphanumeric() || ch == '_' {
                current.push(ch);
            } else if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
    }
    out
}

fn split_phrases(query: &str) -> (Vec<String>, String) {
    let mut phrases = Vec::new();
    let mut rest = String::new();
    let mut left = query;
    while let Some(ch) = left.chars().next() {
        left = &left[ch.len_utf8()..];
        // German opens with „ and closes with “; »…« is the German and Danish way round.
        let closers: &[char] = match ch {
            '"' => &['"'],
            '«' => &['»'],
            '»' => &['«'],
            '“' => &['”'],
            '„' => &['“', '”', '"'],
            _ => &[],
        };
        // Without its other half a mark is an ordinary character, not the start of a phrase that
        // swallows the rest of the question.
        let Some(end) = left.find(closers).filter(|_| !closers.is_empty()) else {
            rest.push(if closers.is_empty() { ch } else { ' ' });
            continue;
        };
        let phrase = &left[..end];
        if !phrase.trim().is_empty() {
            phrases.push(phrase.to_string());
        }
        rest.push(' ');
        left = left[end..].trim_start_matches(|c| closers.contains(&c));
    }
    (phrases, rest)
}

fn dedup_keep_order(items: &mut Vec<String>) {
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.clone()));
}

fn stopwords(language: Option<&str>) -> HashSet<&'static str> {
    let list = msd_normalize::noise::stopwords(language.unwrap_or("en"));
    list.unwrap_or(STOPWORDS_EN).iter().copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_or_query_for_content_words() {
        let query = match_query("kept the words", Some("en")).unwrap();
        assert!(query.contains("{title body} : ("));
        assert!(query.contains("\"kept\""));
        assert!(query.contains("{stem} : ("));
    }

    #[test]
    fn greek_unaccented_query_normalizes() {
        let query = match_query("οικονομια", Some("el")).unwrap();
        assert!(query.contains("οικονομ"));
    }

    #[test]
    fn quoted_phrases_are_required() {
        let query = match_query("pricing \"as they were said\"", Some("en")).unwrap();
        assert!(query.contains("AND {body} : \"as they were said\""));
        let only = match_query("«τα λόγια»", Some("el")).unwrap();
        assert_eq!(only, "{body} : \"τα λογια\"");
    }

    #[test]
    fn quotation_marks_of_every_language_and_marks_without_a_partner() {
        for query in [
            "Was heißt „fester Preis“ im Vertrag?",
            "Was heißt „fester Preis” im Vertrag?",
            "Was heißt »fester Preis« im Vertrag?",
            "Was heißt «fester Preis» im Vertrag?",
            "Was heißt “fester Preis” im Vertrag?",
        ] {
            let terms = query_terms(query, Some("de"));
            assert_eq!(terms.phrases, vec![vec!["fester", "preis"]], "{query}");
            assert!(terms.tokens.contains(&"vertrag".to_string()), "{query}");
        }
        for query in [
            "a 27\" screen for the desk",
            "das “feste Budget im Vertrag",
            "le prix « fixe du contrat",
        ] {
            let terms = query_terms(query, None);
            assert!(terms.phrases.is_empty(), "{query}: {:?}", terms.phrases);
            assert!(terms.tokens.len() >= 3, "{query}: {:?}", terms.tokens);
        }
    }

    #[test]
    fn phrase_only_queries_have_content_stems() {
        let terms = query_terms("\"bake twenty minutes with the lid on\"", Some("en"));
        assert!(terms.tokens.is_empty());
        assert!(terms.content_stems.contains(&"bake".to_string()));
        assert!(terms.content_stems.contains(&"lid".to_string()));
    }

    #[test]
    fn a_question_of_unknown_language_is_read_in_each_one() {
        let one = |code: &str| vec![code.to_string()];
        let query = "budget de départ 145 euros";
        assert_eq!(
            query_terms_in(query, &one("fr")),
            query_terms(query, Some("fr"))
        );
        let both = query_terms_in(query, &["de".to_string(), "fr".to_string()]);
        assert!(!both.tokens.contains(&"de".to_string()), "{both:?}");
        for language in ["de", "fr"] {
            let stem = stem_token("euros", Some(language));
            assert!(both.stems.contains(&stem), "{language}: {both:?}");
        }
        assert_eq!(query_terms_in(query, &[]), query_terms(query, None));
    }

    #[test]
    fn hyphenated_words_split_like_the_tokenizer() {
        assert_eq!(
            word_tokens("self-driving cars"),
            vec!["self", "driving", "cars"]
        );
    }

    #[test]
    fn numbers_get_both_language_readings() {
        let terms = query_terms("1.000", Some("en"));
        assert!(terms.tokens.contains(&"1p000".to_string()));
        assert!(terms.tokens.contains(&"1000".to_string()));
    }

    #[test]
    fn stopwords_drop_only_with_three_content_words() {
        let terms = query_terms("what did they say about the pricing model", Some("en"));
        assert!(!terms.tokens.contains(&"the".to_string()));
        let short = query_terms("the words", Some("en"));
        assert!(short.tokens.contains(&"the".to_string()));
        assert_eq!(short.content_stems, vec!["word".to_string()]);
    }

    #[test]
    fn empty_queries_have_no_expression() {
        assert!(match_query("  ...  ", Some("en")).is_none());
    }
}
