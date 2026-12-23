//! API Markdown and website "Copy as Markdown" layouts.

use msd_types::{CanonicalSegment, CanonicalTranscript, TimeQuality};

use crate::merge::{
    drop_empty, fill_end_times, job_id_from_name, map_speakers, parse_timestamp_ms,
    repair_non_monotonic, split_speaker_prefix, title_from_name,
};

const SOURCE_LABELS: &[&str] = &[
    "public video",
    "public audio",
    "uploaded audio file",
    "uploaded video file",
    "uploaded file",
    "unknown source",
];

pub fn looks_like_api_markdown(text: &str) -> bool {
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let Some(first) = lines.next() else {
        return false;
    };
    if !first.starts_with("# ") {
        return false;
    }
    let Some(facts) = lines.next() else {
        return false;
    };
    facts.contains(" · ") && SOURCE_LABELS.iter().any(|label| facts.contains(label))
}

pub fn looks_like_copy_markdown(text: &str) -> bool {
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let Some(first) = lines.next() else {
        return false;
    };
    if !first.starts_with("# ") {
        return false;
    }
    let Some(facts) = lines.next() else {
        return false;
    };
    facts.contains("Platform:") && facts.contains("Author:") && facts.contains("Source:")
}

pub fn parse_markdown(file_name: &str, text: &str) -> CanonicalTranscript {
    let copy_layout = looks_like_copy_markdown(text);
    let mut title = title_from_name(file_name);
    let mut language = None;
    let mut method = None;
    let mut creator = None;
    let mut source_url = None;
    let mut duration_s = None;
    let mut segments = Vec::new();
    let mut saw_heading = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("# ") {
            if !saw_heading {
                title = heading.trim().to_string();
                saw_heading = true;
            }
            continue;
        }
        if saw_heading
            && segments.is_empty()
            && (trimmed.contains(" · ") || trimmed.contains("Platform:"))
        {
            parse_facts(
                trimmed,
                &mut language,
                &mut method,
                &mut creator,
                &mut source_url,
                &mut duration_s,
            );
            continue;
        }
        if let Some((stamp, body)) = markdown_stamp(trimmed) {
            let (speaker, spoken) = split_speaker_prefix(body);
            segments.push(CanonicalSegment {
                idx: segments.len() as u32,
                start_ms: parse_timestamp_ms(stamp),
                end_ms: None,
                speaker,
                text: spoken,
                time_quality: TimeQuality::Exact,
                uncertain: Vec::new(),
            });
        }
    }

    let (mut segments, _) = drop_empty(segments);
    fill_end_times(&mut segments, duration_s);
    repair_non_monotonic(&mut segments);
    map_speakers(&mut segments);
    CanonicalTranscript {
        schema_v: 1,
        title,
        creator,
        language,
        method,
        source_url,
        job_id: job_id_from_name(file_name),
        platform: None,
        content_type: None,
        duration_s,
        source_format: if copy_layout {
            "copy_markdown".to_string()
        } else {
            "api_markdown".to_string()
        },
        format_rank: if copy_layout { 4 } else { 3 },
        segments,
        uncertain_spans: Vec::new(),
    }
}

fn markdown_stamp(line: &str) -> Option<(&str, &str)> {
    if !line.starts_with('[') {
        return None;
    }
    let end = line.find(']')?;
    let stamp = &line[1..end];
    parse_timestamp_ms(stamp)?;
    Some((stamp, line[end + 1..].trim()))
}

fn parse_facts(
    line: &str,
    language: &mut Option<String>,
    method: &mut Option<String>,
    creator: &mut Option<String>,
    source_url: &mut Option<String>,
    duration_s: &mut Option<f64>,
) {
    for part in line.split('·') {
        let item = part.trim();
        if let Some(value) = item.strip_prefix("Language:") {
            *language = Some(value.trim().to_string());
        } else if let Some(value) = item.strip_prefix("Method:") {
            *method = Some(value.trim().to_string());
        } else if let Some(value) = item.strip_prefix("Author:") {
            *creator = Some(value.trim().to_string());
        } else if let Some(value) = item.strip_prefix("Source:") {
            let trimmed = value.trim();
            if trimmed.starts_with("http") {
                *source_url = Some(trimmed.to_string());
            }
        } else if let Some(value) = item.strip_prefix("Duration:") {
            *duration_s = parse_duration(value.trim());
        }
    }
}

fn parse_duration(raw: &str) -> Option<f64> {
    if let Some(ms) = parse_timestamp_ms(raw) {
        return Some(ms as f64 / 1000.0);
    }
    raw.trim_end_matches('s').parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_api_markdown() {
        let text = "# Talk\npublic video · Language: en · Method: captions\n\n[00:01] Hello from the talk.\n[00:04] More words here.\n";
        assert!(looks_like_api_markdown(text));
        let parsed = parse_markdown("talk.md", text);
        assert_eq!(parsed.title, "Talk");
        assert_eq!(parsed.segments.len(), 2);
        assert_eq!(parsed.language.as_deref(), Some("en"));
    }

    #[test]
    fn parses_copy_markdown() {
        let text = "# Interview\nPlatform: site · Author: Ada · Duration: 00:10 · Language: en · Method: asr · Source: https://example.test/a\n\n[00:02] Speaker 1: Cited line.\n";
        assert!(looks_like_copy_markdown(text));
        let parsed = parse_markdown("interview.md", text);
        assert_eq!(parsed.creator.as_deref(), Some("Ada"));
        assert_eq!(parsed.segments[0].speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(parsed.format_rank, 4);
    }
}
