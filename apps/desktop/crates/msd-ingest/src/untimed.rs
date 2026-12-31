//! Untimed text or paste. Paragraphs become segments cited as "¶ N, no timestamp".

use msd_types::{CanonicalSegment, CanonicalTranscript, TimeQuality};

use crate::markdown::plain_head;
use crate::merge::{
    drop_empty, is_sentence_end, job_id_from_name, map_speakers, split_speaker_prefix,
    title_from_name,
};

/// Lines without a blank line between them are one paragraph until it has this many characters
/// and a sentence ends, or in any case at the second number: an export with timestamps off is one
/// line per caption, and the whole talk must not become a single passage. The website joins
/// captions into paragraphs by the same two numbers.
const PARAGRAPH_CHARS: usize = 500;
const MAX_PARAGRAPH_CHARS: usize = 1_200;

pub fn parse_untimed(file_name: &str, text: &str) -> CanonicalTranscript {
    let head = plain_head(text);
    let body = head.as_ref().map_or(text, |(_, _, body)| body);
    let mut segments = with_untimed_start(body, Vec::new());
    map_speakers(&mut segments);
    let mut transcript = CanonicalTranscript {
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
    };
    if let Some((title, facts, _)) = head {
        transcript.title = title;
        facts.put_into(&mut transcript);
    }
    transcript
}

/// What stands before the first time as paragraphs without one, then the lines with times.
pub(crate) fn with_untimed_start(
    text: &str,
    timed: Vec<CanonicalSegment>,
) -> Vec<CanonicalSegment> {
    let mut segments = untimed_segments(text);
    segments.extend(timed);
    drop_empty(segments).0
}

/// Paragraphs of a text without times. A blank line, a `Speaker N:` at the start of a line or
/// the length above starts a new one.
fn untimed_segments(text: &str) -> Vec<CanonicalSegment> {
    let mut segments: Vec<CanonicalSegment> = Vec::new();
    let mut open = false;
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            open = false;
            continue;
        }
        let (speaker, spoken) = split_speaker_prefix(line);
        match segments.last_mut() {
            Some(last) if open && speaker.is_none() && !is_full(&last.text) => {
                last.text.push(' ');
                last.text.push_str(line);
            }
            _ => segments.push(CanonicalSegment {
                idx: segments.len() as u32,
                start_ms: None,
                end_ms: None,
                speaker,
                text: spoken,
                time_quality: TimeQuality::None,
                uncertain: Vec::new(),
            }),
        }
        open = true;
    }
    segments
}

fn is_full(text: &str) -> bool {
    // Bytes first: cheap, and never fewer than the characters.
    if text.len() < PARAGRAPH_CHARS {
        return false;
    }
    let chars = text.chars().count();
    chars >= MAX_PARAGRAPH_CHARS
        || (chars >= PARAGRAPH_CHARS && text.chars().next_back().is_some_and(is_sentence_end))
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
    #[test]
    fn captions_without_times_do_not_become_one_passage() {
        let line = "This is one caption of an ordinary length, and here it ends.";
        let text = vec![line; 200].join("\n");
        let parsed = parse_untimed("transcript.txt", &text);
        assert!(parsed.segments.len() > 15, "{}", parsed.segments.len());
        assert!(parsed.segments.iter().all(|s| s.text.len() <= 1_300));
        let words: usize = text.split_whitespace().count();
        assert_eq!(parsed.joined_text().split_whitespace().count(), words);
        // Without any sentence end it still stops.
        let endless = vec!["and then we went on and on"; 300].join("\n");
        assert!(parse_untimed("a.txt", &endless).segments.len() > 5);
    }

    #[test]
    fn speakers_and_details_are_read_without_times() {
        let text = "Pricing talk\npublic video · by Ada · language en · method captions · duration 00:02:05\n\nSpeaker 1: Welcome.\nSpeaker 2: Thanks for\nhaving me.\n";
        let parsed = parse_untimed("transcript.txt", text);
        assert_eq!(parsed.title, "Pricing talk");
        assert_eq!(parsed.creator.as_deref(), Some("Ada"));
        assert_eq!(parsed.duration_s, Some(125.0));
        assert_eq!(parsed.segments.len(), 2);
        assert_eq!(parsed.segments[1].speaker.as_deref(), Some("Speaker 2"));
        assert_eq!(parsed.segments[1].text, "Thanks for having me.");
        // Two ordinary lines are words, not a title and facts.
        let plain = parse_untimed("n.txt", "Shopping\npublic video is not a fact here\n");
        assert_eq!(plain.segments.len(), 1);
        assert!(plain.segments[0].text.starts_with("Shopping public"));
    }
}
