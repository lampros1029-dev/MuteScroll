//! WebVTT cues, unescaped, settings ignored, then re-merged.

use msd_types::CanonicalTranscript;

use crate::merge::{
    drop_empty, job_id_from_name, map_speakers, merge_cues, parse_timestamp_ms, title_from_name,
    Cue,
};

pub fn looks_like_vtt(text: &str) -> bool {
    text.trim_start().starts_with("WEBVTT")
}

pub fn parse_vtt(file_name: &str, text: &str) -> CanonicalTranscript {
    let cues = parse_cues(text);
    let mut segments = merge_cues(&cues);
    let (kept, _) = drop_empty(segments);
    segments = kept;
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
        source_format: "vtt".to_string(),
        format_rank: 8,
        segments,
        uncertain_spans: Vec::new(),
    }
}

fn parse_cues(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim_start().starts_with("NOTE") || line.trim_start().starts_with("STYLE") {
            // Skip the block.
            while let Some(next) = lines.peek() {
                if next.trim().is_empty() {
                    break;
                }
                lines.next();
            }
            continue;
        }
        if !line.contains("-->") {
            continue;
        }
        let Some((start, end)) = split_timing(line) else {
            continue;
        };
        let mut body = Vec::new();
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() {
                lines.next();
                break;
            }
            body.push(unescape(lines.next().unwrap().trim()));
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
    let end_raw = right.split_whitespace().next()?;
    let end = parse_timestamp_ms(end_raw)?;
    Some((start, end))
}

/// Drop cue markup (`<v Speaker>`, `<c.x>`, `<00:00:01.000>`, `<b>`), then unescape entities.
/// MuteScroll escapes `& < >` in cue text, so real text never contains a raw tag.
fn unescape(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => plain.push(ch),
            _ => {}
        }
    }
    plain
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&lrm;", "")
        .replace("&rlm;", "")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vtt_and_unescapes() {
        let text = "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nA &amp; B.\n";
        assert!(looks_like_vtt(text));
        let parsed = parse_vtt("clip.vtt", text);
        assert_eq!(parsed.segments[0].text, "A & B.");
    }

    #[test]
    fn strips_markup_and_notes() {
        let text = "WEBVTT\n\nNOTE a comment\nmore\n\ncue-1\n00:00:01.000 --> 00:00:02.000 align:start\n<v Bob><c.loud>&lt;Hi&gt;</c> there.</v>\n";
        let parsed = parse_vtt("clip.vtt", text);
        assert_eq!(parsed.segments.len(), 1);
        assert_eq!(parsed.segments[0].text, "<Hi> there.");
        assert_eq!(parsed.segments[0].start_ms, Some(1000));
    }
}
