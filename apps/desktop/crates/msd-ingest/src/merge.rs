//! Shared ingest helpers: timestamps, speakers, SRT/VTT cue re-merge, job ids.

use msd_types::{CanonicalSegment, TimeQuality};

pub const MAX_SEGMENTS: usize = 50_000;

/// Parse `[MM:SS]`, `[HH:MM:SS]`, `HH:MM:SS,mmm`, or `HH:MM:SS.mmm` into milliseconds.
pub fn parse_timestamp_ms(raw: &str) -> Option<u64> {
    let trimmed = raw.trim().trim_start_matches('[').trim_end_matches(']');
    let (clock, frac_ms) = split_fraction(trimmed);
    let parts: Vec<&str> = clock.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [m, s] => (0u64, parse_u64(m)?, parse_u64(s)?),
        [h, m, s] => (parse_u64(h)?, parse_u64(m)?, parse_u64(s)?),
        _ => return None,
    };
    if minutes >= 60 || seconds >= 60 {
        return None;
    }
    Some(((hours * 3600) + (minutes * 60) + seconds) * 1000 + frac_ms)
}

fn split_fraction(clock: &str) -> (&str, u64) {
    if let Some((head, frac)) = clock.split_once(',') {
        (head, fraction_to_ms(frac))
    } else if let Some((head, frac)) = clock.rsplit_once('.') {
        if head.contains(':') {
            (head, fraction_to_ms(frac))
        } else {
            (clock, 0)
        }
    } else {
        (clock, 0)
    }
}

fn fraction_to_ms(frac: &str) -> u64 {
    let digits: String = frac
        .chars()
        .take(3)
        .filter(|ch| ch.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return 0;
    }
    let padded = format!("{digits:0<3}");
    padded.parse().unwrap_or(0)
}

fn parse_u64(raw: &str) -> Option<u64> {
    raw.parse().ok()
}

pub fn job_id_from_name(file_name: &str) -> Option<String> {
    let lower = file_name.to_ascii_lowercase();
    let start = lower.find("transcript-job_")?;
    let rest = &file_name[start + "transcript-".len()..];
    let id = rest.split('.').next()?;
    if id.starts_with("job_") && id.len() >= 40 {
        Some(id.to_string())
    } else {
        None
    }
}

pub fn title_from_name(file_name: &str) -> String {
    let stem = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .rsplit_once('.')
        .map(|(name, _)| name)
        .unwrap_or(file_name);
    if stem.is_empty() {
        "Transcript".to_string()
    } else {
        stem.to_string()
    }
}

/// Map raw speaker labels to `Speaker N` by first appearance. Null stays null.
pub fn map_speakers(segments: &mut [CanonicalSegment]) {
    let mut seen: Vec<String> = Vec::new();
    for segment in segments.iter_mut() {
        let Some(raw) = segment.speaker.clone() else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            segment.speaker = None;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Speaker ") {
            if rest.chars().all(|ch| ch.is_ascii_digit()) {
                segment.speaker = Some(format!("Speaker {rest}"));
                continue;
            }
        }
        let index = if let Some(pos) = seen.iter().position(|item| item == trimmed) {
            pos
        } else {
            seen.push(trimmed.to_string());
            seen.len() - 1
        };
        segment.speaker = Some(format!("Speaker {}", index + 1));
    }
}

pub fn drop_empty(segments: Vec<CanonicalSegment>) -> (Vec<CanonicalSegment>, usize) {
    let mut kept = Vec::new();
    let mut dropped = 0usize;
    for mut segment in segments {
        if segment.text.trim().is_empty() {
            dropped += 1;
            continue;
        }
        segment.idx = kept.len() as u32;
        kept.push(segment);
    }
    (kept, dropped)
}

/// Fill missing end times from the next start, then duration, then chars/15.
pub fn fill_end_times(segments: &mut [CanonicalSegment], duration_s: Option<f64>) {
    for i in 0..segments.len() {
        if segments[i].end_ms.is_some() {
            continue;
        }
        if let Some(next) = segments.get(i + 1).and_then(|item| item.start_ms) {
            segments[i].end_ms = Some(next);
            continue;
        }
        if let Some(duration) = duration_s {
            segments[i].end_ms = Some((duration * 1000.0).round() as u64);
            continue;
        }
        if let Some(start) = segments[i].start_ms {
            let extra = ((segments[i].text.chars().count() as f64) / 15.0 * 1000.0).round() as u64;
            segments[i].end_ms = Some(start + extra.max(1));
        }
    }
}

pub fn repair_non_monotonic(segments: &mut [CanonicalSegment]) -> usize {
    let mut repaired = 0usize;
    let mut last = 0u64;
    for segment in segments.iter_mut() {
        if let Some(start) = segment.start_ms {
            if start < last {
                segment.start_ms = Some(last);
                repaired += 1;
            } else {
                last = start;
            }
        }
        if let (Some(start), Some(end)) = (segment.start_ms, segment.end_ms) {
            if end < start {
                segment.end_ms = Some(start);
                repaired += 1;
            }
        }
    }
    repaired
}

#[derive(Debug, Clone)]
pub struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// MuteScroll splits segments over 7 s or 84 characters. Re-merge consecutive cues.
pub fn merge_cues(cues: &[Cue]) -> Vec<CanonicalSegment> {
    let mut out: Vec<CanonicalSegment> = Vec::new();
    for cue in cues {
        let text = cue.text.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(prev) = out.last_mut() {
            let gap = cue
                .start_ms
                .saturating_sub(prev.end_ms.unwrap_or(cue.start_ms));
            let ends_sentence = prev
                .text
                .chars()
                .last()
                .map(is_sentence_end)
                .unwrap_or(false);
            let merged_len = prev.text.chars().count() + 1 + text.chars().count();
            if gap <= 40 && !ends_sentence && merged_len <= 400 {
                prev.text = format!("{} {}", prev.text.trim_end(), text);
                prev.end_ms = Some(cue.end_ms);
                prev.time_quality = TimeQuality::Derived;
                continue;
            }
        }
        out.push(CanonicalSegment {
            idx: out.len() as u32,
            start_ms: Some(cue.start_ms),
            end_ms: Some(cue.end_ms),
            speaker: None,
            text: text.to_string(),
            time_quality: TimeQuality::Exact,
            uncertain: Vec::new(),
        });
    }
    out
}

fn is_sentence_end(ch: char) -> bool {
    matches!(ch, '.' | '!' | '?' | ';' | '…' | '»' | '"' | '\u{037E}')
}

pub fn split_speaker_prefix(text: &str) -> (Option<String>, String) {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("Speaker ") {
        if let Some((num, body)) = rest.split_once(':') {
            if !num.is_empty() && num.chars().all(|ch| ch.is_ascii_digit()) {
                return (Some(format!("Speaker {num}")), body.trim().to_string());
            }
        }
    }
    (None, trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mm_ss_and_srt() {
        assert_eq!(parse_timestamp_ms("12:34"), Some(754_000));
        assert_eq!(parse_timestamp_ms("[01:02:03]"), Some(3_723_000));
        assert_eq!(parse_timestamp_ms("00:00:01,500"), Some(1_500));
    }

    #[test]
    fn merges_close_cues() {
        let cues = vec![
            Cue {
                start_ms: 0,
                end_ms: 1000,
                text: "Hello there".into(),
            },
            Cue {
                start_ms: 1020,
                end_ms: 2000,
                text: "friend".into(),
            },
        ];
        let merged = merge_cues(&cues);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].text, "Hello there friend");
        assert_eq!(merged[0].time_quality, TimeQuality::Derived);
    }
}
