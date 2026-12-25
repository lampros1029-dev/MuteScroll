//! API Markdown export and the website's "Copy as Markdown".
//!
//! API (`apps/api-mcp/src/export/formatters.ts`): `# Title`, a facts line such as
//! `public video · by Ada · language en · method captions · duration 00:02:05` (Markdown-escaped),
//! then one `[MM:SS] (Speaker N: )text` paragraph per segment.
//! Website (`apps/web/src/lib/transcript/markdown.ts`): `# Title`, then
//! `Platform: Public video · Author: Ada · Duration: 2:05 · Language: English · Method: Platform captions · Source: <url>`,
//! then one `[MM:SS] Speaker N: text` line per segment.

use msd_types::{CanonicalSegment, CanonicalTranscript, TimeQuality};

use crate::merge::{
    drop_empty, fill_end_times, job_id_from_name, map_speakers, parse_timestamp_ms,
    plausible_duration, repair_non_monotonic, split_speaker_prefix, title_from_name,
};

const SOURCE_LABELS: &[(&str, &str, Option<&str>)] = &[
    // (label, platform, content_type)
    ("public video", "public", Some("video")),
    ("public audio", "public", Some("audio")),
    ("uploaded audio file", "upload", Some("audio")),
    ("uploaded video file", "upload", Some("video")),
    ("uploaded file", "upload", None),
    ("unknown source", "unknown", None),
];

fn first_two_lines(text: &str) -> Option<(&str, &str)> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next()?;
    let second = lines.next()?;
    Some((first, second))
}

pub fn looks_like_api_markdown(text: &str) -> bool {
    let Some((first, facts)) = first_two_lines(text) else {
        return false;
    };
    first.starts_with("# ")
        && SOURCE_LABELS
            .iter()
            .any(|(label, _, _)| facts.starts_with(label))
}

pub fn looks_like_copy_markdown(text: &str) -> bool {
    let Some((first, facts)) = first_two_lines(text) else {
        return false;
    };
    first.starts_with("# ") && facts.starts_with("Platform:") && facts.contains("Duration:")
}

#[derive(Default)]
struct Facts {
    language: Option<String>,
    method: Option<String>,
    creator: Option<String>,
    source_url: Option<String>,
    duration_s: Option<f64>,
    platform: Option<String>,
    content_type: Option<String>,
}

pub fn parse_markdown(file_name: &str, text: &str) -> CanonicalTranscript {
    let copy_layout = looks_like_copy_markdown(text);
    let api_layout = !copy_layout && looks_like_api_markdown(text);
    let mut title = title_from_name(file_name);
    let mut facts = Facts::default();
    let mut segments = Vec::new();
    let mut saw_heading = false;
    let mut saw_facts = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !saw_heading {
            if let Some(heading) = trimmed.strip_prefix("# ") {
                title = unescape_markdown(heading.trim());
                saw_heading = true;
                continue;
            }
        }
        if saw_heading && !saw_facts && segments.is_empty() && markdown_stamp(trimmed).is_none() {
            saw_facts = true;
            if copy_layout {
                parse_copy_facts(trimmed, &mut facts);
            } else if api_layout {
                parse_api_facts(&unescape_markdown(trimmed), &mut facts);
            }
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
        } else if let Some(last) = segments.last_mut() {
            last.text = format!("{} {}", last.text, trimmed);
        }
    }

    let (mut segments, _) = drop_empty(segments);
    repair_non_monotonic(&mut segments);
    fill_end_times(&mut segments, facts.duration_s);
    map_speakers(&mut segments);
    CanonicalTranscript {
        schema_v: 1,
        title,
        creator: facts.creator,
        language: facts.language,
        method: facts.method,
        source_url: facts.source_url,
        job_id: job_id_from_name(file_name),
        platform: facts.platform,
        content_type: facts.content_type,
        duration_s: facts.duration_s,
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

/// `public video · by Ada · language en · method captions · duration 00:02:05`.
fn parse_api_facts(line: &str, facts: &mut Facts) {
    for part in line.split('·').map(str::trim) {
        if let Some((_, platform, kind)) = SOURCE_LABELS.iter().find(|(label, _, _)| part == *label)
        {
            facts.platform = Some((*platform).to_string());
            facts.content_type = kind.map(str::to_string);
        } else if let Some(value) = part.strip_prefix("by ") {
            facts.creator = non_empty(value);
        } else if let Some(value) = part.strip_prefix("language ") {
            facts.language = non_empty(value).map(|v| v.to_ascii_lowercase());
        } else if let Some(value) = part.strip_prefix("method ") {
            facts.method = non_empty(value);
        } else if let Some(value) = part.strip_prefix("duration ") {
            facts.duration_s = parse_duration(value.trim());
        }
    }
}

/// `Platform: … · Author: … · Duration: … · Language: English · Method: … · Source: <url>`.
fn parse_copy_facts(line: &str, facts: &mut Facts) {
    // Split on " · " so a title or author with a middle dot inside stays whole.
    for part in line.split(" · ").map(str::trim) {
        if let Some(value) = part.strip_prefix("Platform:") {
            let (platform, kind) = match value.trim() {
                "Uploaded file" => ("upload", None),
                "Unknown source" => ("unknown", None),
                "Public link" => ("public", Some("audio")),
                _ => ("public", Some("video")),
            };
            facts.platform = Some(platform.to_string());
            facts.content_type = kind.map(str::to_string);
        } else if let Some(value) = part.strip_prefix("Author:") {
            facts.creator = non_empty(value);
        } else if let Some(value) = part.strip_prefix("Language:") {
            facts.language = language_code(value.trim());
        } else if let Some(value) = part.strip_prefix("Method:") {
            facts.method = method_code(value.trim());
        } else if let Some(value) = part.strip_prefix("Source:") {
            let url = value.trim();
            if url.starts_with("https://") || url.starts_with("http://") {
                facts.source_url = Some(url.to_string());
            }
        } else if let Some(value) = part.strip_prefix("Duration:") {
            facts.duration_s = parse_duration(value.trim());
        }
    }
}

/// `00:02:05`, `2:05`, `1:02:03` or `125s`; `None` for anything that is not a plausible length
/// (the fuzzer found `m * 60` overflowing on a huge minutes value).
fn parse_duration(raw: &str) -> Option<f64> {
    let parts: Vec<&str> = raw.split(':').collect();
    let numbers: Option<Vec<u64>> = parts.iter().map(|p| p.trim().parse::<u64>().ok()).collect();
    let seconds = match numbers.as_deref() {
        Some([m, s]) if *s < 60 => m.checked_mul(60)?.checked_add(*s)? as f64,
        Some([h, m, s]) if *m < 60 && *s < 60 => {
            h.checked_mul(3600)?.checked_add(m * 60 + s)? as f64
        }
        _ => raw.trim_end_matches('s').trim().parse::<f64>().ok()?,
    };
    plausible_duration(seconds)
}

/// English language names written by `Intl.DisplayNames(["en"])` back to ISO 639-1.
fn language_code(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let code = match lower.as_str() {
        "english" => "en",
        "greek" | "modern greek" => "el",
        "spanish" => "es",
        "french" => "fr",
        "german" => "de",
        "italian" => "it",
        "portuguese" => "pt",
        "dutch" => "nl",
        "russian" => "ru",
        "turkish" => "tr",
        "arabic" => "ar",
        "chinese" => "zh",
        "japanese" => "ja",
        "korean" => "ko",
        "polish" => "pl",
        "swedish" => "sv",
        "bulgarian" => "bg",
        "romanian" => "ro",
        "ukrainian" => "uk",
        "hindi" => "hi",
        _ if lower.len() == 2 && lower.chars().all(|ch| ch.is_ascii_alphabetic()) => {
            return Some(lower);
        }
        _ => return None,
    };
    Some(code.to_string())
}

fn method_code(label: &str) -> Option<String> {
    let code = match label {
        "Platform captions" => "captions",
        "Auto-generated captions" => "captions_auto",
        "Vendor captions" => "captions_vendor",
        "Speech recognition" | "Transcribed from audio" => "asr",
        _ => return None,
    };
    Some(code.to_string())
}

/// Reverse of the API's `escapeMarkdown` (`\` before `` \ ` * _ [ ] < > ``).
fn unescape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.peek().copied() {
                if matches!(next, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>') {
                    out.push(next);
                    chars.next();
                    continue;
                }
            }
        }
        out.push(ch);
    }
    out
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_api_markdown() {
        let text = "# Long\\_talk \\[part \\*1\\*\\]\n\npublic video · by Ada\\_L · language en · method captions · duration 01:02:05\n\n[00:00:01] Hello from the talk.\n\n[01:02:03] Speaker 1: More words here.\n";
        assert!(looks_like_api_markdown(text));
        assert!(!looks_like_copy_markdown(text));
        let parsed = parse_markdown("talk.md", text);
        assert_eq!(parsed.title, "Long_talk [part *1*]");
        assert_eq!(parsed.segments.len(), 2);
        assert_eq!(parsed.language.as_deref(), Some("en"));
        assert_eq!(parsed.creator.as_deref(), Some("Ada_L"));
        assert_eq!(parsed.method.as_deref(), Some("captions"));
        assert_eq!(parsed.platform.as_deref(), Some("public"));
        assert_eq!(parsed.duration_s, Some(3725.0));
        assert_eq!(parsed.segments[1].start_ms, Some(3_723_000));
        assert_eq!(parsed.segments[1].speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(parsed.segments[1].end_ms, Some(3_725_000));
        assert_eq!(parsed.format_rank, 3);
    }

    #[test]
    fn an_implausible_duration_is_no_duration_and_never_panics() {
        // The fuzzer's crash (desktop-linux, markdown_api): `m * 60` overflowed on its
        // `duration 0444444444444444440:02`.
        let bytes = include_bytes!("../tests/fixtures/fuzz-crashes/markdown_api-657e99dc.md");
        let parsed = parse_markdown("crash.md", &String::from_utf8_lossy(bytes));
        assert_eq!(parsed.duration_s, None);
        assert_eq!(parse_duration("0444444444444444440:02"), None);
        assert_eq!(parse_duration("18446744073709551615:00:00"), None);
        assert_eq!(parse_duration("-5s"), None);
        assert_eq!(parse_duration("NaN"), None);
        assert_eq!(parse_duration("1e400s"), None);
        assert_eq!(parse_duration("700000s"), None, "longer than a week");
        assert_eq!(parse_duration("2:05"), Some(125.0));
        assert_eq!(parse_duration("1:02:03"), Some(3723.0));
        assert_eq!(parse_duration("125s"), Some(125.0));
    }

    #[test]
    fn parses_copy_markdown() {
        let text = "# Interview\n\nPlatform: Public video · Author: Ada · Duration: 2:05 · Language: Greek · Method: Speech recognition · Source: https://example.test/a\n\n[00:02] Speaker 1: Cited line.\n";
        assert!(looks_like_copy_markdown(text));
        let parsed = parse_markdown("interview.md", text);
        assert_eq!(parsed.creator.as_deref(), Some("Ada"));
        assert_eq!(parsed.language.as_deref(), Some("el"));
        assert_eq!(parsed.method.as_deref(), Some("asr"));
        assert_eq!(parsed.source_url.as_deref(), Some("https://example.test/a"));
        assert_eq!(parsed.duration_s, Some(125.0));
        assert_eq!(parsed.segments[0].speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(parsed.format_rank, 4);
    }

    #[test]
    fn copy_markdown_without_author_or_source_is_still_detected() {
        let text = "# Notes\n\nPlatform: Uploaded file · Duration: 1:04 · Method: Speech recognition\n\n[00:00] Hi.\n";
        assert!(looks_like_copy_markdown(text));
        let parsed = parse_markdown("n.md", text);
        assert_eq!(parsed.platform.as_deref(), Some("upload"));
        assert_eq!(parsed.creator, None);
    }
}
