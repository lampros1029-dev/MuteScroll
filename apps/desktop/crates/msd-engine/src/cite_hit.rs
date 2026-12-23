//! Build a RetrieveHit from an FTS row. Display text stays verbatim.

use msd_retrieve::snippet::query_biased_snippet;
use msd_retrieve::{format_timestamp, untimed_label};
use msd_types::RetrieveHit;

pub fn hit_from_parts(
    public_id: &str,
    transcript_id: &str,
    title: &str,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    seg_from: u32,
    duration_s: f64,
    text: &str,
    query: &str,
    language: Option<&str>,
    score: f64,
    speakers: &[String],
) -> RetrieveHit {
    let timestamp = if start_ms.is_some() {
        format_ms(start_ms, duration_s)
    } else {
        untimed_label(seg_from)
    };
    let end = if end_ms.is_some() {
        format_ms(end_ms, duration_s)
    } else {
        timestamp.clone()
    };
    RetrieveHit {
        public_id: public_id.to_string(),
        transcript_id: transcript_id.to_string(),
        title: title.to_string(),
        start_ms,
        end_ms,
        timestamp: timestamp.clone(),
        citation: format!("{title} @ {timestamp}–{end}"),
        snippet: query_biased_snippet(text, query, language, 1200),
        text: text.to_string(),
        score,
        term_coverage: 1.0,
        speakers: speakers.to_vec(),
    }
}

fn format_ms(start_ms: Option<u64>, duration_s: f64) -> String {
    match start_ms {
        Some(ms) => format_timestamp(ms as f64 / 1000.0, duration_s),
        None => "¶ no timestamp".to_string(),
    }
}
