//! API Markdown export and the website's "Copy as Markdown".
//!
//! API (`apps/api-mcp/src/export/formatters.ts`): `# Title`, a facts line such as
//! `public video · by Ada · language en · method captions · duration 00:02:05` (Markdown-escaped),
//! then one `[MM:SS] (Speaker N: )text` paragraph per segment.
//! Website (`apps/web/src/lib/transcript/markdown.ts`): `# Title`, then
//! `Platform: Public video · Author: Ada · Duration: 2:05 · Language: English · Method: Platform captions · Source: <url>`,
//! then one `[MM:SS] Speaker N: text` line per segment.
//!
//! Both can leave out the times, the speakers or the title and facts, and join lines into
//! paragraphs. TXT and DOCX exports can carry the same title and facts lines ([`plain_head`]).
//!
//! Any other `.md` file is a note: only its `# ` heading leaves the text, as the title.

use msd_types::{CanonicalSegment, CanonicalTranscript, TimeQuality};

use crate::merge::{
    declared_language, drop_empty, fill_end_times, job_id_from_name, map_speakers,
    parse_timestamp_ms, plausible_duration, repair_non_monotonic, split_speaker_prefix,
    title_from_name,
};
use crate::untimed::with_untimed_start;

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
    first.starts_with("# ") && is_api_facts(facts)
}

pub fn looks_like_copy_markdown(text: &str) -> bool {
    let Some((first, facts)) = first_two_lines(text) else {
        return false;
    };
    first.starts_with("# ") && is_copy_facts(facts)
}

/// The website's facts line. A partial transcript of a recording of unknown length has no
/// `Duration:`; the method is always there.
fn is_copy_facts(line: &str) -> bool {
    line.starts_with("Platform:") && line.contains(" · Method: ")
}

/// The API's facts line: a source label (until October 2026 the id of the source, one word),
/// and the method, which is always there.
fn is_api_facts(line: &str) -> bool {
    let mut parts = line.split(" · ");
    let first = parts.next().unwrap_or_default();
    (SOURCE_LABELS.iter().any(|(label, _, _)| first == *label) || !first.contains(' '))
        && parts.any(|part| part.starts_with("method "))
}

#[derive(Default)]
pub(crate) struct Facts {
    pub language: Option<String>,
    pub method: Option<String>,
    pub creator: Option<String>,
    pub source_url: Option<String>,
    pub duration_s: Option<f64>,
    /// How far a partial transcript goes; its last line does not end with the recording.
    pub transcribed_s: Option<f64>,
    pub platform: Option<String>,
    pub content_type: Option<String>,
}

impl Facts {
    /// Where the last line ends at the latest.
    pub fn end_s(&self) -> Option<f64> {
        self.transcribed_s.or(self.duration_s)
    }

    pub fn put_into(self, transcript: &mut CanonicalTranscript) {
        transcript.language = self.language;
        transcript.method = self.method;
        transcript.creator = self.creator;
        transcript.source_url = self.source_url;
        transcript.duration_s = self.duration_s;
        transcript.platform = self.platform;
        transcript.content_type = self.content_type;
    }
}

/// The title and facts lines a TXT or DOCX export opens with when details are on, and the text
/// after them. `None` when the second line is not a facts line, so no words are ever lost.
pub(crate) fn plain_head(text: &str) -> Option<(String, Facts, &str)> {
    let (title, line) = first_two_lines(text)?;
    let mut facts = Facts::default();
    if is_copy_facts(line) {
        parse_copy_facts(line, &mut facts);
    } else if is_api_facts(line) {
        parse_api_facts(line, &mut facts);
    } else {
        return None;
    }
    let after_title = text.find(title)? + title.len();
    let body = after_title + text[after_title..].find(line)? + line.len();
    let title = title.strip_prefix("# ").unwrap_or(title).trim();
    Some((title.to_string(), facts, &text[body..]))
}

pub fn parse_markdown(file_name: &str, text: &str) -> CanonicalTranscript {
    let copy_layout = looks_like_copy_markdown(text);
    let api_layout = !copy_layout && looks_like_api_markdown(text);
    let mut title = title_from_name(file_name);
    let mut facts = Facts::default();
    let mut segments: Vec<CanonicalSegment> = Vec::new();
    let mut saw_heading = false;
    // Only an export of ours has a facts line; in a note the first line is text.
    let mut saw_facts = !(copy_layout || api_layout);
    let mut before_times = String::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !before_times.is_empty() {
                before_times.push('\n');
            }
            continue;
        }
        if !saw_heading && before_times.is_empty() && segments.is_empty() {
            if let Some(heading) = trimmed.strip_prefix("# ") {
                title = unescape_markdown(heading.trim());
                saw_heading = true;
                continue;
            }
        }
        if !saw_facts {
            saw_facts = true;
            if copy_layout {
                parse_copy_facts(trimmed, &mut facts);
            } else {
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
            last.text.push(' ');
            last.text.push_str(trimmed);
        } else {
            before_times.push_str(&unescape_block_marker(trimmed));
            before_times.push('\n');
        }
    }

    // Without a single time the export was made with timestamps off: paragraphs, not lines.
    let untimed = segments.is_empty();
    let (source_format, format_rank) = match (untimed, copy_layout) {
        (true, _) => ("untimed", 9),
        (false, true) => ("copy_markdown", 4),
        (false, false) => ("api_markdown", 3),
    };
    let (mut segments, _) = drop_empty(segments);
    repair_non_monotonic(&mut segments);
    fill_end_times(&mut segments, facts.end_s());
    let mut segments = with_untimed_start(&before_times, segments);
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
        source_format: source_format.to_string(),
        format_rank,
        segments,
        uncertain_spans: Vec::new(),
    };
    facts.put_into(&mut transcript);
    transcript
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
            facts.language = declared_language(value);
        } else if let Some(value) = part.strip_prefix("method ") {
            facts.method = non_empty(value);
        } else if let Some(value) = part.strip_prefix("duration ") {
            facts.duration_s = parse_duration(value.trim());
        } else if let Some(value) = part.strip_prefix("first ") {
            facts.transcribed_s = parse_coverage(value);
        }
    }
}

/// `first 00:10:00 of 01:00:00`, or without the length when it is not known.
fn parse_coverage(value: &str) -> Option<f64> {
    let covered = value.trim().trim_start_matches("first ");
    parse_duration(covered.split(" of ").next()?.trim())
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
        } else if let Some(value) = part.strip_prefix("Transcribed:") {
            facts.transcribed_s = parse_coverage(value);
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

/// Reverse of the exporters' `escapeBlockMarkers`: without a time in front, a line that starts
/// like a list, quote, heading, rule, fence or link definition gets a backslash there.
fn unescape_block_marker(line: &str) -> String {
    if let Some(rest) = line.strip_prefix('\\') {
        if rest.starts_with(['<', '>', '#', '-', '+', '*', '_', '`', '~', '[']) {
            return rest.to_string();
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        if let Some(rest) = line[digits..].strip_prefix('\\') {
            if rest.starts_with(['.', ')']) {
                return format!("{}{rest}", &line[..digits]);
            }
        }
    }
    line.to_string()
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
    fn markdown_without_times_keeps_every_line_and_its_first_characters() {
        let text = "# Shopping\n\nuploaded audio file · language en · method asr · duration 00:01:00\n\nSpeaker 1: My number is 3.\n\nSpeaker 2: Mine too.\n\n\\- five degrees outside\n\n7\\) seven\n";
        let parsed = parse_markdown("transcript.md", text);
        assert_eq!(parsed.title, "Shopping");
        assert_eq!(parsed.source_format, "untimed");
        assert_eq!(parsed.format_rank, 9);
        assert_eq!(parsed.language.as_deref(), Some("en"));
        assert_eq!(parsed.duration_s, Some(60.0));
        let texts: Vec<&str> = parsed.segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "My number is 3.",
                "Mine too.",
                "- five degrees outside",
                "7) seven"
            ]
        );
        assert_eq!(parsed.segments[1].speaker.as_deref(), Some("Speaker 2"));
        assert!(parsed.segments.iter().all(|s| s.start_ms.is_none()));
        // With details off there is no heading, and with a heading of its own a note keeps it.
        let bare = parse_markdown("a.md", "First words.\n\n\\# not a heading\n");
        assert_eq!(bare.segments.len(), 2);
        assert_eq!(bare.segments[1].text, "# not a heading");
        let note = parse_markdown("b.md", "# My note\n\nOnly words.\n");
        assert_eq!(note.title, "My note");
        assert_eq!(note.segments[0].text, "Only words.");
    }

    fn texts(transcript: &CanonicalTranscript) -> Vec<&str> {
        transcript
            .segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect()
    }

    #[test]
    fn a_note_with_one_time_keeps_what_stands_before_it() {
        let note = "# Weekly meeting\n\nWe agreed on the plan.\n\nThe budget is 3.2 million.\nIt starts in May.\n\n[10:30] Call with Ann about the contract\n\nShe signs on Friday.\n";
        let parsed = crate::ingest_bytes("meeting-notes.md", note.as_bytes())
            .unwrap()
            .transcript;
        assert_eq!(parsed.title, "Weekly meeting");
        assert_eq!(
            texts(&parsed),
            [
                "We agreed on the plan.",
                "The budget is 3.2 million. It starts in May.",
                "Call with Ann about the contract She signs on Friday."
            ]
        );
        let first = &parsed.segments[0];
        assert_eq!((first.start_ms, first.end_ms), (None, None));
        assert_eq!(first.time_quality, TimeQuality::None);
        assert_eq!(parsed.segments[2].start_ms, Some(630_000));
        assert_eq!(parsed.segments[2].idx, 2);
    }

    #[test]
    fn a_first_line_of_words_is_no_facts_line() {
        for line in [
            "public video platforms are growing fast.",
            "public video · we watched it together",
            "Platform: phones only. Duration: 3 weeks.",
            "Platform: the new one · Duration: 45 min",
        ] {
            for rest in ["[10:30] Call with Ann\n", "Call with Ann\n"] {
                let text = format!("# Ideas\n\n{line}\n\nMore words.\n\nAnd more.\n\n{rest}");
                let parsed = crate::ingest_bytes("ideas.md", text.as_bytes())
                    .unwrap()
                    .transcript;
                assert_eq!(parsed.title, "Ideas");
                assert_eq!(
                    texts(&parsed),
                    [line, "More words.", "And more.", "Call with Ann"]
                );
            }
        }
    }

    #[test]
    fn a_note_with_a_time_on_most_lines_keeps_the_others() {
        let times = "[00:01] One.\n[00:02] Two.\n[00:03] Three.\n# Part two\n[00:04] Four.\n[00:05] Five.\n";
        let text = format!("# Talk\n\nRecorded in May.\n\n{times}");
        let parsed = crate::ingest_bytes("talk.md", text.as_bytes())
            .unwrap()
            .transcript;
        assert_eq!(parsed.title, "Talk");
        assert_eq!(
            texts(&parsed),
            [
                "Recorded in May.",
                "One.",
                "Two.",
                "Three. # Part two",
                "Four.",
                "Five."
            ]
        );
        // Without `# ` nothing says that the first line is a title: it names the talk and stays.
        let text = format!("Welcome, everyone.\n{times}");
        let parsed = crate::ingest_bytes("talk.md", text.as_bytes())
            .unwrap()
            .transcript;
        assert_eq!(parsed.title, "Welcome, everyone.");
        assert_eq!(texts(&parsed)[..2], ["Welcome, everyone.", "One."]);
        // A heading further down belongs to the text, also when no title stands above.
        let parsed = parse_markdown("talk.md", "[00:01] One.\n# Part two\n[00:04] Four.\n");
        assert_eq!(parsed.title, "talk");
        assert_eq!(texts(&parsed), ["One. # Part two", "Four."]);
    }

    #[test]
    fn the_first_layout_of_the_export_is_still_read() {
        // Until October 2026 the facts line began with the id of the source.
        let text = "# Talk\n\nupload · by Ada · language en · method captions\\_auto · duration 00:01:00\n\n[00:01] One.\n";
        assert!(looks_like_api_markdown(text));
        let parsed = parse_markdown("talk.md", text);
        assert_eq!(texts(&parsed), ["One."]);
        assert_eq!(parsed.method.as_deref(), Some("captions_auto"));
    }

    #[test]
    fn a_partial_transcript_ends_where_it_was_cut() {
        let api = "# Long talk\n\npublic video · method captions · duration 01:00:00 · first 00:10:00 of 01:00:00\n\n[00:00:00] Start.\n\n[00:09:50] Last words.\n";
        let copy = "# Long talk\n\nPlatform: Public video · Transcribed: first 10:00 · Method: Platform captions\n\n[00:00] Start.\n[09:50] Last words.\n";
        assert!(looks_like_copy_markdown(copy));
        for (text, duration) in [(api, Some(3600.0)), (copy, None)] {
            let parsed = parse_markdown("long.md", text);
            assert_eq!(parsed.duration_s, duration);
            assert_eq!(parsed.segments[1].end_ms, Some(600_000));
            assert_eq!(parsed.method.as_deref(), Some("captions"));
        }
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
