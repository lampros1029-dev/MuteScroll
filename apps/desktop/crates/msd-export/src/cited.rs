//! Copy cited passages as `[mm:ss] Speaker N: text`, with the transcript title.

use msd_types::RetrieveHit;

/// One line per passage. A speaker is only shown when the transcript has one; it is never guessed.
pub fn copy_cited(hits: &[RetrieveHit]) -> String {
    hits.iter()
        .map(|hit| {
            let stamp = if hit.timestamp.starts_with('[') || hit.timestamp.starts_with('¶') {
                hit.timestamp.clone()
            } else {
                format!("[{}]", hit.timestamp)
            };
            let speaker = hit
                .speakers
                .first()
                .map(|speaker| format!(" {speaker}:"))
                .unwrap_or_default();
            let title = hit.title.trim();
            let text = hit.text.replace(['\r', '\n'], " ");
            if title.is_empty() {
                format!("{stamp}{speaker} {text}")
            } else {
                format!("{title} {stamp}{speaker} {text}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(timestamp: &str, speakers: &[&str]) -> RetrieveHit {
        serde_json::from_value(serde_json::json!({
            "public_id": "c1",
            "transcript_id": "t1",
            "title": "Interview",
            "start_ms": 754000,
            "end_ms": 760000,
            "timestamp": timestamp,
            "citation": "Interview @ 12:34",
            "snippet": "We sold 1,250 units.",
            "text": "We sold 1,250 units.",
            "score": 1.0,
            "term_coverage": 1.0,
            "speakers": speakers,
        }))
        .unwrap()
    }

    #[test]
    fn keeps_numbers_and_never_invents_a_speaker() {
        assert_eq!(
            copy_cited(&[hit("[12:34]", &["Speaker 2"])]),
            "Interview [12:34] Speaker 2: We sold 1,250 units."
        );
        assert_eq!(
            copy_cited(&[hit("12:34", &[])]),
            "Interview [12:34] We sold 1,250 units."
        );
    }
}
