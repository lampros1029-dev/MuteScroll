//! In-memory BM25 over normalized + stemmed chunk text. SQLite FTS5 replaces this later.

use std::collections::{HashMap, HashSet};

use msd_normalize::noise::{STOPWORDS_EL, STOPWORDS_EN};
use msd_normalize::{stem_token, tokens, V1Normalizer};
use msd_types::{IndexedChunk, Normalizer, RetrieveHit};

use crate::cite::{format_ms, untimed_label};
use crate::snippet::query_biased_snippet;

const K1: f64 = 1.2;
const B: f64 = 0.75;

#[derive(Debug, Clone)]
pub struct Bm25Doc {
    pub chunk: IndexedChunk,
    pub title: String,
    pub duration_s: f64,
    pub language: Option<String>,
}

pub fn search_bm25(docs: &[Bm25Doc], query: &str, limit: usize) -> Vec<RetrieveHit> {
    if docs.is_empty() || query.trim().is_empty() {
        return Vec::new();
    }
    let language = docs
        .iter()
        .find_map(|doc| doc.language.clone())
        .or_else(|| Some("en".to_string()));
    let lang = language.as_deref();
    let query_terms = content_terms(query, lang);
    if query_terms.is_empty() {
        return Vec::new();
    }

    let tokenized: Vec<Vec<String>> = docs
        .iter()
        .map(|doc| doc_terms(&doc.chunk.text, &doc.title, doc.language.as_deref()))
        .collect();
    let avgdl = tokenized.iter().map(|item| item.len() as f64).sum::<f64>() / docs.len() as f64;
    let mut df: HashMap<String, usize> = HashMap::new();
    for terms in &tokenized {
        let unique: HashSet<_> = terms.iter().cloned().collect();
        for term in unique {
            *df.entry(term).or_insert(0) += 1;
        }
    }
    let n = docs.len() as f64;
    let mut scored: Vec<(usize, f64, f64)> = Vec::new();
    for (index, terms) in tokenized.iter().enumerate() {
        let mut tf: HashMap<&str, usize> = HashMap::new();
        for term in terms {
            *tf.entry(term.as_str()).or_insert(0) += 1;
        }
        let mut score = 0.0;
        let mut matched = 0usize;
        for query_term in &query_terms {
            let freq = *tf.get(query_term.as_str()).unwrap_or(&0) as f64;
            if freq > 0.0 {
                matched += 1;
            }
            let doc_freq = *df.get(query_term).unwrap_or(&0) as f64;
            let idf = ((n - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
            let denom = freq + K1 * (1.0 - B + B * (terms.len() as f64 / avgdl.max(1.0)));
            score += idf * (freq * (K1 + 1.0)) / denom.max(1e-9);
        }
        if score > 0.0 {
            let coverage = matched as f64 / query_terms.len() as f64;
            scored.push((index, score, coverage));
        }
    }
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    scored
        .into_iter()
        .take(limit)
        .map(|(index, score, coverage)| {
            let doc = &docs[index];
            hit_from_doc(doc, query, score, coverage)
        })
        .collect()
}

fn hit_from_doc(doc: &Bm25Doc, query: &str, score: f64, coverage: f64) -> RetrieveHit {
    let timestamp = if doc.chunk.start_ms.is_some() {
        format_ms(doc.chunk.start_ms, doc.duration_s)
    } else {
        untimed_label(doc.chunk.seg_from)
    };
    let end = if doc.chunk.end_ms.is_some() {
        format_ms(doc.chunk.end_ms, doc.duration_s)
    } else {
        timestamp.clone()
    };
    RetrieveHit {
        public_id: doc.chunk.public_id.clone(),
        transcript_id: doc.chunk.transcript_id.clone(),
        title: doc.title.clone(),
        start_ms: doc.chunk.start_ms,
        end_ms: doc.chunk.end_ms,
        timestamp: timestamp.clone(),
        citation: format!("{} @ {}–{}", doc.title, timestamp, end),
        snippet: query_biased_snippet(&doc.chunk.text, query, doc.language.as_deref(), 1200),
        text: doc.chunk.text.clone(),
        score,
        term_coverage: coverage,
        speakers: doc.chunk.speakers.clone(),
    }
}

fn content_terms(query: &str, language: Option<&str>) -> Vec<String> {
    let normalized = V1Normalizer.normalize_for_lang(query, language);
    let raw = tokens(&normalized);
    let stop = stopwords(language);
    let content: Vec<String> = raw
        .iter()
        .filter(|token| !stop.contains(&token.as_str()))
        .cloned()
        .collect();
    let chosen = if content.len() >= 3 { content } else { raw };
    let mut stems: Vec<String> = chosen
        .iter()
        .map(|token| stem_token(token, language))
        .collect();
    stems.extend(chosen);
    stems.sort();
    stems.dedup();
    stems
}

fn doc_terms(text: &str, title: &str, language: Option<&str>) -> Vec<String> {
    let body = V1Normalizer.normalize_for_lang(text, language);
    let heading = V1Normalizer.normalize_for_lang(title, language);
    let mut terms = tokens(&body);
    terms.extend(tokens(&heading));
    let stems: Vec<String> = terms
        .iter()
        .map(|token| stem_token(token, language))
        .collect();
    terms.extend(stems);
    terms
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

    fn doc(id: &str, title: &str, text: &str, start_ms: u64) -> Bm25Doc {
        Bm25Doc {
            chunk: IndexedChunk {
                public_id: id.to_string(),
                transcript_id: "tr_1".into(),
                ord: 0,
                seg_from: 0,
                seg_to: 0,
                start_ms: Some(start_ms),
                end_ms: Some(start_ms + 2000),
                speakers: Vec::new(),
                text: text.to_string(),
                est_tokens: 10,
                simhash: 0,
                has_uncertain: false,
                injection_flag: false,
            },
            title: title.to_string(),
            duration_s: 60.0,
            language: Some("en".into()),
        }
    }

    #[test]
    fn finds_keyword_and_cites_time() {
        let docs = vec![
            doc(
                "c_1",
                "Interview",
                "We kept the words as they were said.",
                754_000,
            ),
            doc("c_2", "Interview", "Unrelated weather report.", 10_000),
        ];
        let hits = search_bm25(&docs, "kept the words", 5);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].public_id, "c_1");
        assert_eq!(hits[0].timestamp, "[12:34]");
    }

    #[test]
    fn greek_unaccented_query_matches() {
        let docs = vec![Bm25Doc {
            chunk: IndexedChunk {
                public_id: "c_el".into(),
                transcript_id: "tr_el".into(),
                ord: 0,
                seg_from: 0,
                seg_to: 0,
                start_ms: Some(1000),
                end_ms: Some(2000),
                speakers: Vec::new(),
                text: "Η οικονομία της Ελλάδας.".into(),
                est_tokens: 8,
                simhash: 0,
                has_uncertain: false,
                injection_flag: false,
            },
            title: "Ομιλία".into(),
            duration_s: 30.0,
            language: Some("el".into()),
        }];
        let hits = search_bm25(&docs, "οικονομια", 5);
        assert_eq!(hits.len(), 1);
    }
}
