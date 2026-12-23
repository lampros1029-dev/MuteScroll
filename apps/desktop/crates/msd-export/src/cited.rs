//! Copy cited passages as `[mm:ss] Speaker N: text`.

use msd_types::RetrieveHit;

pub fn copy_cited(hits: &[RetrieveHit]) -> String {
    hits.iter()
        .map(|hit| {
            let speaker = hit
                .speakers
                .first()
                .cloned()
                .unwrap_or_else(|| "Speaker 1".to_string());
            format!("{} {}: {}", hit.timestamp, speaker, hit.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}
