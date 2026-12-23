//! SRT cues, re-merged into MuteScroll segments.

use msd_types::CanonicalTranscript;

use crate::merge::{
    drop_empty, job_id_from_name, map_speakers, merge_cues, parse_timestamp_ms, title_from_name,
    Cue,
};

pub fn looks_like_srt(text: &str) -> bool {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or("").trim();
    if first.parse::<u32>().is_err() {
        return false;
    }
    let second = lines.next().unwrap_or("");
    second.contains("-->") && second.contains(',')
}

pub fn parse_srt(file_name: &str, text: &str) -> CanonicalTranscript {
    let cues = parse_cues(text);
    let mut segments = merge_cues(&cues);
    let (dropped_segments, _) = drop_empty(segments);
    segments = dropped_segments;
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
        duration_s: segments
            .last()
            .and_then(|segment| segment.end_ms)
            .map(|ms| ms as f64 / 1000.0),
        source_format: "srt".to_string(),
        format_rank: 7,
        segments,
        uncertain_spans: Vec::new(),
    }
}

fn parse_cues(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim().parse::<u32>().is_err() {
            continue;
        }
        let Some(timing) = lines.next() else {
            break;
        };
        let Some((start, end)) = split_timing(timing) else {
            continue;
        };
        let mut body = Vec::new();
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() {
                lines.next();
                break;
            }
            body.push(lines.next().unwrap().trim().to_string());
        }
        cues.push(Cue {
            start_ms: start,
            end_ms: end,
            text: body.join(" "),
        });
    }
    cues
}

fn split_timing(line: &str) -> Option<(u64, u64)> {
    let (left, right) = line.split_once("-->")?;
    let start = parse_timestamp_ms(left.trim())?;
    let end_raw = right.trim().split_whitespace().next()?;
    let end = parse_timestamp_ms(end_raw)?;
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_srt_cues() {
        let text = "1\n00:00:01,000 --> 00:00:02,000\nHello there\n\n2\n00:00:02,020 --> 00:00:03,000\nfriend\n";
        assert!(looks_like_srt(text));
        let parsed = parse_srt("clip.srt", text);
        assert_eq!(parsed.segments.len(), 1);
        assert_eq!(parsed.segments[0].text, "Hello there friend");
    }
}
