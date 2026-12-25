//! Untimed text or paste. Paragraphs become segments cited as "¶ N, no timestamp".

use msd_types::{CanonicalSegment, CanonicalTranscript, TimeQuality};

use crate::merge::{drop_empty, job_id_from_name, map_speakers, title_from_name};

pub fn parse_untimed(file_name: &str, text: &str) -> CanonicalTranscript {
    let mut segments = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !current.trim().is_empty() {
                segments.push(paragraph(segments.len() as u32, current.trim()));
                current.clear();
            }
            continue;
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(line.trim());
    }
    if !current.trim().is_empty() {
        segments.push(paragraph(segments.len() as u32, current.trim()));
    }
    let (mut segments, _) = drop_empty(segments);
    map_speakers(&mut segments);
    CanonicalTranscript {
        schema_v: 1,
        title: title_from_name(file_name),
        creator: None,
        language: None,
        method: None,
        source_url: None,
        job_id: job_id_from_name(file_name),
        platform: None,
        content_type: None,
        duration_s: None,
        source_format: "untimed".to_string(),
        format_rank: 9,
        segments,
        uncertain_spans: Vec::new(),
    }
}

fn paragraph(idx: u32, text: &str) -> CanonicalSegment {
    CanonicalSegment {
        idx,
        start_ms: None,
        end_ms: None,
        speaker: None,
        text: text.to_string(),
        time_quality: TimeQuality::None,
        uncertain: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_have_no_timestamps() {
        let parsed = parse_untimed("notes.txt", "First paragraph.\n\nSecond paragraph.");
        assert_eq!(parsed.segments.len(), 2);
        assert_eq!(parsed.segments[1].time_quality, TimeQuality::None);
        assert_eq!(parsed.segments[1].idx, 1);
    }
}
