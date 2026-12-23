//! CHUNKER_V = 1. Whole timestamped segments, hard cap 400 estimated tokens.

use msd_normalize::V1Normalizer;
use msd_types::{
    CanonicalSegment, CanonicalTranscript, IndexedChunk, Normalizer, TimeQuality, CHUNKER_V,
};

use crate::identity::public_id;

const TARGET: f64 = 220.0;
const MIN_TOKENS: u32 = 60;
const HARD_CAP: u32 = 400;

pub fn chunk_transcript(
    transcript_id: &str,
    transcript: &CanonicalTranscript,
) -> Vec<IndexedChunk> {
    let language = transcript.language.as_deref();
    let pieces = split_long_segments(&transcript.segments, language);
    if pieces.is_empty() {
        return Vec::new();
    }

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
    for (ord, chunk) in chunks.iter_mut().enumerate() {
        chunk.ord = ord as u32;
        chunk.public_id = public_id(transcript_id, chunk.ord, &chunk.text);
    }
    chunks
}

fn split_long_segments(
    segments: &[CanonicalSegment],
    language: Option<&str>,
) -> Vec<CanonicalSegment> {
    let mut out = Vec::new();
    for segment in segments {
        if estimate_tokens(&segment.text, language) <= HARD_CAP {
            out.push(segment.clone());
            continue;
        }
        let sentences = split_sentences(&segment.text);
        if sentences.len() <= 1 {
            out.push(segment.clone());
            continue;
        }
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

fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?' | ';' | '…' | '\u{037E}') {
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
    let ratio = if language == Some("el") { 2.8 } else { 4.4 };
    (chars / ratio).ceil().max(1.0) as u32
}

pub fn simhash64(text: &str) -> u64 {
    let mut weights = [0i32; 64];
    for token in text.split_whitespace() {
        let hash = fnv64(token.as_bytes());
        for bit in 0..64 {
            if (hash >> bit) & 1 == 1 {
                weights[bit] += 1;
            } else {
                weights[bit] -= 1;
            }
        }
    }
    let mut out = 0u64;
    for bit in 0..64 {
        if weights[bit] >= 0 {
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
    fn chunks_short_transcript() {
        let chunks = chunk_transcript("tr_test", &sample());
        assert!(!chunks.is_empty());
        assert!(chunks.iter().all(|chunk| !chunk.text.is_empty()));
        assert!(chunks.iter().all(|chunk| chunk.est_tokens <= 400));
        assert_eq!(chunker_version(), 1);
    }
}
