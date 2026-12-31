//! CHUNKER_V = 1. Whole timestamped segments, hard cap 400 estimated tokens.

use msd_normalize::V1Normalizer;
use msd_types::{
    CanonicalSegment, CanonicalTranscript, IndexedChunk, Normalizer, TimeQuality, CHUNKER_V,
};

use crate::identity::public_id;

const TARGET: f64 = 220.0;
const MIN_TOKENS: u32 = 60;
const HARD_CAP: u32 = 400;
/// A longer segment is split at its sentences (a transcript pasted as one paragraph), and no
/// piece is longer than this.
const SPLIT_OVER: u32 = 320;

pub fn chunk_transcript(
    transcript_id: &str,
    transcript: &CanonicalTranscript,
) -> Vec<IndexedChunk> {
    let language = transcript.language.as_deref();
    let pieces = split_long_segments(&transcript.segments, language);
    // Text above the first time ("Notes of the call") has no time, and a passage has only one:
    // together with timed lines it would be cited at a second where nobody says it.
    let first_timed = pieces
        .iter()
        .position(|piece| piece.start_ms.is_some())
        .unwrap_or(0);
    let (untimed, rest) = pieces.split_at(first_timed);
    let mut chunks = chunk_pieces(transcript_id, untimed, language);
    chunks.extend(chunk_pieces(transcript_id, rest, language));
    for (ord, chunk) in chunks.iter_mut().enumerate() {
        chunk.ord = ord as u32;
        chunk.public_id = public_id(transcript_id, chunk.ord, &chunk.text);
    }
    chunks
}

fn chunk_pieces(
    transcript_id: &str,
    pieces: &[CanonicalSegment],
    language: Option<&str>,
) -> Vec<IndexedChunk> {
    let mut chunks: Vec<IndexedChunk> = Vec::new();
    let mut start = 0usize;
    while start < pieces.len() {
        let mut end = start;
        let mut acc = 0u32;
        let mut best_break = start;
        let mut best_score = -1i32;
        while end < pieces.len() {
            let next = acc + estimate_tokens(&pieces[end].text, language);
            if next > HARD_CAP && end > start {
                break;
            }
            acc = next;
            end += 1;
            if end < pieces.len() {
                let score = break_score(&pieces[end - 1], &pieces[end]);
                if acc as f64 >= 0.6 * TARGET && score >= best_score {
                    best_score = score;
                    best_break = end;
                }
            }
            if acc as f64 >= 1.3 * TARGET {
                break;
            }
            if acc >= HARD_CAP {
                break;
            }
        }
        let close_at = if best_score >= 0 && best_break > start {
            best_break
        } else {
            end.max(start + 1)
        };
        chunks.push(build_chunk(
            transcript_id,
            chunks.len() as u32,
            &pieces[start..close_at],
            language,
        ));
        start = close_at;
    }

    merge_short_tail(&mut chunks, language);
    chunks
}

/// The pieces an over-long segment is chunked in, in order; `None` when it stays whole. A
/// transcript pasted as one paragraph is one such segment holding many chunks, so whoever shows
/// "the lines of a chunk" must not take the whole segment.
pub fn long_segment_pieces(text: &str, language: Option<&str>) -> Option<Vec<String>> {
    if estimate_tokens(text, language) <= SPLIT_OVER {
        return None;
    }
    // Pieces still over the cap (no sentence ends, as in auto captions) split at words.
    let pieces: Vec<String> = split_sentences(text)
        .into_iter()
        .flat_map(|sentence| split_words(&sentence, SPLIT_OVER, language))
        .collect();
    (pieces.len() > 1).then_some(pieces)
}

fn split_long_segments(
    segments: &[CanonicalSegment],
    language: Option<&str>,
) -> Vec<CanonicalSegment> {
    let mut out = Vec::new();
    for segment in segments {
        let Some(sentences) = long_segment_pieces(&segment.text, language) else {
            out.push(segment.clone());
            continue;
        };
        let total_chars: usize = sentences.iter().map(|item| item.chars().count()).sum();
        let start_ms = segment.start_ms;
        let end_ms = segment.end_ms;
        let span = match (start_ms, end_ms) {
            (Some(start), Some(end)) if end > start => Some((start, end - start)),
            _ => None,
        };
        let mut consumed = 0usize;
        for sentence in sentences {
            let chars = sentence.chars().count();
            let (piece_start, piece_end) = if let Some((start, width)) = span {
                let from = start
                    + ((consumed as f64 / total_chars.max(1) as f64) * width as f64).round() as u64;
                consumed += chars;
                let to = start
                    + ((consumed as f64 / total_chars.max(1) as f64) * width as f64).round() as u64;
                (Some(from), Some(to.max(from)))
            } else {
                consumed += chars;
                (start_ms, end_ms)
            };
            out.push(CanonicalSegment {
                idx: segment.idx,
                start_ms: piece_start,
                end_ms: piece_end,
                speaker: segment.speaker.clone(),
                text: sentence,
                time_quality: TimeQuality::Interpolated,
                uncertain: segment.uncertain.clone(),
            });
        }
    }
    out
}

/// A segment as an assistant reads it: whole, or, when it is longer than a chunk, in parts of
/// whole sentences, about `part_chars` characters each. A part's time is its share of the segment.
pub fn reading_parts(
    segment: &CanonicalSegment,
    language: Option<&str>,
    part_chars: usize,
) -> Vec<CanonicalSegment> {
    let mut parts: Vec<CanonicalSegment> = Vec::new();
    let mut chars = 0usize;
    for piece in split_long_segments(std::slice::from_ref(segment), language) {
        let more = piece.text.chars().count() + 1;
        match parts.last_mut() {
            Some(part) if chars + more <= part_chars => {
                part.text.push(' ');
                part.text.push_str(&piece.text);
                part.end_ms = piece.end_ms;
                chars += more;
            }
            _ => {
                parts.push(piece);
                chars = more - 1;
            }
        }
    }
    if parts.len() > 1 {
        for CanonicalSegment {
            text, uncertain, ..
        } in &mut parts
        {
            uncertain.retain(|span| text.contains(&span.text));
        }
    }
    parts
}

/// Split `text` at word boundaries into pieces of at most `cap` estimated tokens.
fn split_words(text: &str, cap: u32, language: Option<&str>) -> Vec<String> {
    if estimate_tokens(text, language) <= cap {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if !current.is_empty() && estimate_tokens(&candidate, language) > cap {
            out.push(std::mem::take(&mut current));
            current = word.to_string();
        } else {
            current = candidate;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn split_sentences(text: &str) -> Vec<String> {
    // A sentence ends at . ! ? ; … or the Greek question mark when whitespace or the end of the
    // text follows, so decimals ("3.5%"), times ("12:30") and dotted acronyms stay whole.
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        current.push(ch);
        let ends = matches!(ch, '.' | '!' | '?' | ';' | '…' | '\u{037E}')
            && chars
                .peek()
                .map(|next| next.is_whitespace())
                .unwrap_or(true);
        if ends {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
            current.clear();
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
    out
}

fn break_score(left: &CanonicalSegment, right: &CanonicalSegment) -> i32 {
    let mut score = 0;
    if left.speaker != right.speaker && (left.speaker.is_some() || right.speaker.is_some()) {
        score += 3;
    }
    if let (Some(end), Some(start)) = (left.end_ms, right.start_ms) {
        let pause = start.saturating_sub(end);
        if pause >= 3000 {
            score += 3;
        } else if pause >= 1500 {
            score += 2;
        }
    }
    if left
        .text
        .chars()
        .last()
        .map(|ch| matches!(ch, '.' | '!' | '?' | ';' | '…' | '\u{037E}'))
        .unwrap_or(false)
    {
        score += 2;
    }
    score
}

fn build_chunk(
    transcript_id: &str,
    ord: u32,
    segments: &[CanonicalSegment],
    language: Option<&str>,
) -> IndexedChunk {
    let text = segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let mut speakers = Vec::new();
    for segment in segments {
        if let Some(speaker) = &segment.speaker {
            if !speakers.contains(speaker) {
                speakers.push(speaker.clone());
            }
        }
    }
    let normalized = V1Normalizer.normalize_for_lang(&text, language);
    IndexedChunk {
        public_id: public_id(transcript_id, ord, &text),
        transcript_id: transcript_id.to_string(),
        ord,
        seg_from: segments.first().map(|item| item.idx).unwrap_or(0),
        seg_to: segments.last().map(|item| item.idx).unwrap_or(0),
        start_ms: segments.iter().find_map(|item| item.start_ms),
        end_ms: segments
            .iter()
            .rev()
            .find_map(|item| item.end_ms.or(item.start_ms)),
        speakers,
        est_tokens: estimate_tokens(&text, language),
        simhash: simhash64(&normalized),
        has_uncertain: segments.iter().any(|item| !item.uncertain.is_empty()),
        injection_flag: false,
        text,
    }
}

fn merge_short_tail(chunks: &mut Vec<IndexedChunk>, language: Option<&str>) {
    if chunks.len() < 2 {
        return;
    }
    let last_tokens = chunks.last().map(|item| item.est_tokens).unwrap_or(0);
    if last_tokens >= MIN_TOKENS {
        return;
    }
    let last = chunks.pop().unwrap();
    if let Some(prev) = chunks.last_mut() {
        if prev.est_tokens + last.est_tokens <= HARD_CAP {
            prev.text = format!("{} {}", prev.text, last.text);
            prev.seg_to = last.seg_to;
            prev.end_ms = last.end_ms.or(prev.end_ms);
            prev.est_tokens = estimate_tokens(&prev.text, language);
            prev.has_uncertain = prev.has_uncertain || last.has_uncertain;
            for speaker in last.speakers {
                if !prev.speakers.contains(&speaker) {
                    prev.speakers.push(speaker);
                }
            }
            let normalized = V1Normalizer.normalize_for_lang(&prev.text, language);
            prev.simhash = simhash64(&normalized);
        } else {
            chunks.push(last);
        }
    }
}

pub fn estimate_tokens(text: &str, language: Option<&str>) -> u32 {
    let chars = text.chars().count() as f64;
    let ratio = match language {
        Some("el") => 2.8,
        Some("es" | "de" | "fr" | "pt") => 4.0,
        _ => 4.4,
    };
    (chars / ratio).ceil().max(1.0) as u32
}

pub fn simhash64(text: &str) -> u64 {
    let mut weights = [0i32; 64];
    for token in text.split_whitespace() {
        let hash = fnv64(token.as_bytes());
        for (bit, weight) in weights.iter_mut().enumerate() {
            if (hash >> bit) & 1 == 1 {
                *weight += 1;
            } else {
                *weight -= 1;
            }
        }
    }
    let mut out = 0u64;
    for (bit, weight) in weights.iter().enumerate() {
        if *weight >= 0 {
            out |= 1 << bit;
        }
    }
    out
}

fn fnv64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn chunker_version() -> u32 {
    CHUNKER_V
}

#[cfg(test)]
mod tests {
    use super::*;
    use msd_types::{CanonicalSegment, TimeQuality};

    fn sample() -> CanonicalTranscript {
        CanonicalTranscript {
            schema_v: 1,
            title: "Clip".into(),
            creator: None,
            language: Some("en".into()),
            method: None,
            source_url: None,
            job_id: None,
            platform: None,
            content_type: None,
            duration_s: Some(6.0),
            source_format: "txt".into(),
            format_rank: 5,
            segments: vec![
                CanonicalSegment {
                    idx: 0,
                    start_ms: Some(1000),
                    end_ms: Some(3000),
                    speaker: None,
                    text: "Short line one.".into(),
                    time_quality: TimeQuality::Exact,
                    uncertain: Vec::new(),
                },
                CanonicalSegment {
                    idx: 1,
                    start_ms: Some(3000),
                    end_ms: Some(6000),
                    speaker: None,
                    text: "Short line two.".into(),
                    time_quality: TimeQuality::Exact,
                    uncertain: Vec::new(),
                },
            ],
            uncertain_spans: Vec::new(),
        }
    }

    #[test]
    fn long_unpunctuated_segments_split_under_the_cap() {
        let mut t = sample();
        let words: Vec<String> = (0..900).map(|i| format!("word{i}")).collect();
        t.segments[0].text = words.join(" ");
        t.segments[0].end_ms = Some(600_000);
        let chunks = chunk_transcript("tr_long", &t);
        assert!(chunks.len() > 3);
        assert!(
            chunks.iter().all(|c| c.est_tokens <= HARD_CAP),
            "{:?}",
            chunks.iter().map(|c| c.est_tokens).collect::<Vec<_>>()
        );
        let rejoined = chunks
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(rejoined, format!("{} Short line two.", words.join(" ")));
        // Interpolated times stay inside the segment.
        assert!(chunks.iter().all(|c| c.start_ms.unwrap() >= 1000));
    }

    #[test]
    fn one_paragraph_of_any_length_splits_at_sentences() {
        // A short clip pasted as one paragraph: 330 to 400 tokens used to stay one passage.
        for sentences in 1..120usize {
            let text = (0..sentences)
                .map(|i| format!("Sentence number {i} says one plain thing about the topic."))
                .collect::<Vec<_>>()
                .join(" ");
            let mut t = sample();
            t.segments.truncate(1);
            t.segments[0].text = text.clone();
            let chunks = chunk_transcript("tr_par", &t);
            let sizes: Vec<u32> = chunks.iter().map(|c| c.est_tokens).collect();
            assert!(
                sizes.iter().all(|s| *s <= HARD_CAP),
                "{sentences}: {sizes:?}"
            );
            // A leftover under MIN_TOKENS joins the passage before it, so a little over is fine.
            if estimate_tokens(&text, Some("en")) > HARD_CAP {
                assert!(chunks.len() > 1, "{sentences}: {sizes:?}");
            }
            let rejoined: Vec<&str> = chunks.iter().map(|c| c.text.as_str()).collect();
            assert_eq!(rejoined.join(" "), text, "no word is lost");
        }
    }

    #[test]
    fn chunk_sizes_follow_the_target() {
        let mut t = sample();
        t.segments = (0..200u32)
            .map(|i| CanonicalSegment {
                idx: i,
                start_ms: Some(u64::from(i) * 5_000),
                end_ms: Some(u64::from(i) * 5_000 + 4_000),
                speaker: None,
                text: "This is one spoken sentence of ordinary length here.".into(),
                time_quality: TimeQuality::Exact,
                uncertain: Vec::new(),
            })
            .collect();
        let chunks = chunk_transcript("tr_sizes", &t);
        let mut sizes: Vec<u32> = chunks.iter().map(|c| c.est_tokens).collect();
        sizes.sort_unstable();
        let p95 = sizes[(sizes.len() * 95 / 100).min(sizes.len() - 1)];
        assert!(p95 <= 330, "p95 {p95}");
        assert!(sizes.iter().all(|s| *s <= HARD_CAP));
        // Every segment is covered exactly once, in order.
        let mut next = 0;
        for chunk in &chunks {
            assert_eq!(chunk.seg_from, next);
            next = chunk.seg_to + 1;
        }
        assert_eq!(next, 200);
        // Public ids are stable for the same input.
        assert_eq!(chunk_transcript("tr_sizes", &t), chunks);
    }

    #[test]
    fn chunks_short_transcript() {
        let chunks = chunk_transcript("tr_test", &sample());
        assert!(!chunks.is_empty());
        assert!(chunks.iter().all(|chunk| !chunk.text.is_empty()));
        assert!(chunks.iter().all(|chunk| chunk.est_tokens <= 400));
        assert_eq!(chunker_version(), 1);
    }
}
