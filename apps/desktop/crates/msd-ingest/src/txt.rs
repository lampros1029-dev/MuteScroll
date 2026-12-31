//! TXT transcripts: `[ts] (Speaker N: )?text`. Title comes from the title and facts lines, a
//! heading or the file name.

use msd_types::{CanonicalSegment, CanonicalTranscript, TimeQuality};

use crate::markdown::plain_head;
use crate::merge::{
    drop_empty, fill_end_times, job_id_from_name, map_speakers, parse_timestamp_ms,
    repair_non_monotonic, split_speaker_prefix, title_from_name,
};

/// A longer first line is text, not a title.
const MAX_TITLE_CHARS: usize = 120;

pub fn looks_like_txt(text: &str) -> bool {
    let mut spare = 1;
    let mut nonempty = 0usize;
    let mut stamped = 0usize;
    let body = plain_head(text).map_or(text, |(_, _, body)| body);
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        nonempty += 1;
        if timestamp_line(trimmed).is_some() {
            stamped += 1;
        } else if nonempty == 1 && trimmed.chars().count() > MAX_TITLE_CHARS {
            spare = 0;
        }
    }
    // A title above a single line with a time is a transcript too; a paragraph is not a title, and
    // as one it would be left out.
    stamped > 0 && (stamped + spare >= nonempty || (stamped as f64) / (nonempty as f64) >= 0.60)
}

pub fn parse_txt(file_name: &str, text: &str) -> CanonicalTranscript {
    let head = plain_head(text);
    let body = head.as_ref().map_or(text, |(_, _, body)| body);
    let mut title = title_from_name(file_name);
    let mut segments = Vec::new();
    let mut saw_title = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("# ") {
            if segments.is_empty() {
                title = heading.trim().to_string();
                saw_title = true;
            }
            continue;
        }
        if segments.is_empty() && timestamp_line(trimmed).is_none() {
            // A plain first line before any timestamp is the title ("Sample interview").
            if !saw_title && trimmed.chars().count() <= MAX_TITLE_CHARS {
                title = trimmed.to_string();
                saw_title = true;
            }
            continue;
        }
        if let Some((stamp, body)) = timestamp_line(trimmed) {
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
        } else if let Some(last) = segments.last_mut() {
            last.text = format!("{} {}", last.text, trimmed);
        }
    }
    let (mut segments, _) = drop_empty(segments);
    let end_s = head.as_ref().and_then(|(_, facts, _)| facts.end_s());
    fill_end_times(&mut segments, end_s);
    repair_non_monotonic(&mut segments);
    map_speakers(&mut segments);
    let mut transcript = CanonicalTranscript {
        schema_v: 1,
        title,
        creator: None,
        language: None,
        method: None,
        source_url: None,
        job_id: job_id_from_name(file_name),
        platform: None,
        content_type: None,
        duration_s: None,
        source_format: "txt".to_string(),
        format_rank: 5,
        segments,
        uncertain_spans: Vec::new(),
    };
    if let Some((title, facts, _)) = head {
        transcript.title = title;
        facts.put_into(&mut transcript);
    }
    transcript
}

fn timestamp_line(line: &str) -> Option<(&str, &str)> {
    if !line.starts_with('[') {
        return None;
    }
    let end = line.find(']')?;
    let stamp = &line[1..end];
    parse_timestamp_ms(stamp)?;
    let body = line[end + 1..].trim();
    Some((stamp, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stamped_txt() {
        let text = "[00:01] We kept the words as they were said.\n[00:04] Speaker 1: Every answer shows where it was said.\n";
        assert!(looks_like_txt(text));
        let parsed = parse_txt(
            "transcript-job_aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.txt",
            text,
        );
        assert_eq!(parsed.segments.len(), 2);
        assert_eq!(parsed.segments[0].start_ms, Some(1000));
        assert_eq!(parsed.segments[1].speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(
            parsed.job_id.as_deref(),
            Some("job_aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
        );
    }

    #[test]
    fn first_plain_line_is_the_title() {
        let parsed = parse_txt(
            "x.txt",
            "Sample interview\n[00:12] We kept the words.\n[00:20] More.\n",
        );
        assert_eq!(parsed.title, "Sample interview");
        assert_eq!(parsed.segments.len(), 2);
        assert_eq!(parsed.segments[0].end_ms, Some(20_000));
    }
    #[test]
    fn title_and_facts_lines_are_read() {
        let api = "Pricing talk\nuploaded audio file · language el · method asr · duration 00:01:04\n\n[00:02] Hello.\n";
        let copy = "Pricing talk\nPlatform: Uploaded file · Duration: 1:04 · Language: Greek · Method: Speech recognition\n\n[00:02] Hello.\n";
        for text in [api, copy] {
            assert!(looks_like_txt(text), "{text}");
            let parsed = parse_txt("t.txt", text);
            assert_eq!(parsed.title, "Pricing talk");
            assert_eq!(parsed.language.as_deref(), Some("el"));
            assert_eq!(parsed.method.as_deref(), Some("asr"));
            assert_eq!(parsed.segments.len(), 1);
            assert_eq!(parsed.segments[0].end_ms, Some(64_000));
        }
        assert!(looks_like_txt("Only a title\n[00:02] Hello.\n"));
        let long = "We kept the words as they were said. ".repeat(5);
        assert!(!looks_like_txt(&format!("{long}\n[00:02] Hello.\n")));
        assert!(looks_like_txt(&format!("[00:02] {long}\nand more\n")));
        let kept = crate::ingest_bytes("t.txt", format!("{long}\n[00:02] Hello.\n").as_bytes());
        let words = kept.unwrap().transcript.joined_text();
        assert!(words.contains("kept the words") && words.contains("Hello"));
        assert!(!looks_like_txt("One.\nTwo.\n[00:02] Hello.\nThree.\n"));
    }
}
