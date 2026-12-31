//! TXT transcripts: `[ts] (Speaker N: )?text`. Title comes from the title and facts lines, a
//! heading or the file name. Other lines before the first time are kept without one.

use msd_types::{CanonicalSegment, CanonicalTranscript, TimeQuality};

use crate::markdown::plain_head;
use crate::merge::{
    drop_empty, fill_end_times, job_id_from_name, map_speakers, may_start_with_name,
    parse_timestamp_ms, repair_non_monotonic, split_speaker_prefix, title_from_name,
};
use crate::untimed::with_untimed_start;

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

/// What a short first line without a time is.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FirstLine {
    /// The title. It stays in the text only when it may start with the name of its speaker.
    Title,
    /// The title, and text unless it is marked with `# `: Word and Markdown files mark their
    /// titles, so any other line may be what was said.
    TitleAndText,
    /// Text: the transcript has a title already, and the line would be in neither.
    Text,
}

pub fn parse_txt(file_name: &str, text: &str) -> CanonicalTranscript {
    parse_timed(file_name, text, FirstLine::Title)
}

/// Lines with times, and what stands before the first of them.
pub(crate) fn parse_timed(
    file_name: &str,
    text: &str,
    first_line: FirstLine,
) -> CanonicalTranscript {
    let head = plain_head(text);
    let body = head.as_ref().map_or(text, |(_, _, body)| body);
    let mut title = title_from_name(file_name);
    let mut segments: Vec<CanonicalSegment> = Vec::new();
    let mut before_times = String::new();
    // Under a title and facts there is no second title.
    let mut saw_first = head.is_some() || first_line == FirstLine::Text;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            before_times.push('\n');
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
            last.text.push(' ');
            last.text.push_str(trimmed);
        } else {
            // A plain first line before any timestamp is the title ("Sample interview").
            let heading = trimmed.strip_prefix("# ").map(str::trim);
            let is_title = !std::mem::replace(&mut saw_first, true)
                && (heading.is_some() || trimmed.chars().count() <= MAX_TITLE_CHARS);
            if is_title {
                title = heading.unwrap_or(trimmed).to_string();
            }
            let may_be_said = first_line == FirstLine::TitleAndText || may_start_with_name(trimmed);
            if !is_title || (heading.is_none() && may_be_said) {
                before_times.push_str(trimmed);
                before_times.push('\n');
            }
        }
    }
    let (mut segments, _) = drop_empty(segments);
    let end_s = head.as_ref().and_then(|(_, facts, _)| facts.end_s());
    fill_end_times(&mut segments, end_s);
    repair_non_monotonic(&mut segments);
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

pub(crate) fn timestamp_line(line: &str) -> Option<(&str, &str)> {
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
    fn a_first_line_with_the_name_of_its_speaker_stays_in_the_text() {
        let times = "[00:05] Speaker 2: Thanks.\n[00:09] Speaker 1: So, the numbers.\n";
        let said = "Welcome, today we talk about the 2027 budget of 3.2 million.";
        let parsed = parse_txt("x.txt", &format!("Speaker 1: {said}\n{times}"));
        assert_eq!(parsed.segments.len(), 3);
        assert_eq!(parsed.segments[0].text, said);
        assert_eq!(parsed.segments[0].speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(parsed.segments[0].start_ms, None);
        for name in ["Anna", "Dr. Ada Example", "Anna ", "Μαρία", "Interviewer 1"] {
            let line = format!("{name}: {said}");
            let parsed = parse_txt("x.txt", &format!("{line}\n{times}"));
            assert_eq!(parsed.segments[0].text, line);
            assert_eq!(parsed.segments.len(), 3, "{line}");
        }
        // No name: the title, as before.
        for title in [
            "Sample interview",
            "What we said about the budget in May: part 2",
            "https://example.test/talk",
        ] {
            let parsed = parse_txt("x.txt", &format!("{title}\n{times}"));
            assert_eq!(parsed.title, title);
            assert_eq!(parsed.segments.len(), 2, "{title}");
        }
    }

    #[test]
    fn lines_before_the_first_time_are_kept_without_one() {
        let times = "[00:12] We kept the words.\n[00:20] More.\n[00:30] The end.\n";
        let texts = |text: &str| -> Vec<String> {
            assert!(looks_like_txt(text), "{text}");
            let parsed = parse_txt("x.txt", text);
            assert_eq!(parsed.segments[0].start_ms, None);
            assert_eq!(parsed.segments[0].end_ms, None);
            assert_eq!(parsed.segments[1].start_ms, Some(12_000));
            parsed.segments.into_iter().map(|s| s.text).collect()
        };
        let got = texts(&format!("Sample interview\nRecorded in May.\n{times}"));
        assert_eq!(got[0], "Recorded in May.");
        assert_eq!(got.len(), 4);
        // Under a title and facts of its own the file has no second title.
        let got = texts(&format!(
            "Talk\nuploaded file · method asr · duration 00:01:00\n\nGood morning.\n{times}"
        ));
        assert_eq!(got[0], "Good morning.");
        let long = "We kept the words as they were said. ".repeat(5);
        let got = texts(&format!("{long}\n{times}"));
        assert_eq!(got[0], long.trim());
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
