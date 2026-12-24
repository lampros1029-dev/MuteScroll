//! Shared ingest helpers: timestamps, speakers, SRT/VTT cue re-merge, job ids.

use msd_types::{CanonicalSegment, TimeQuality};

pub const MAX_SEGMENTS: usize = 50_000;

/// Parse `[MM:SS]`, `[HH:MM:SS]`, `HH:MM:SS,mmm`, or `HH:MM:SS.mmm` into milliseconds.
/// Two-part stamps may carry more than 59 minutes (`[75:12]`), as `formatTimestamp` writes them
/// when the duration is unknown.
pub fn parse_timestamp_ms(raw: &str) -> Option<u64> {
    let trimmed = raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    if trimmed.is_empty() || !trimmed.chars().next()?.is_ascii_digit() {
        return None;
    }
    let (clock, frac_ms) = split_fraction(trimmed);
    let parts: Vec<&str> = clock.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [m, s] => (0u64, parse_u64(m)?, parse_u64(s)?),
        [h, m, s] => {
            let minutes = parse_u64(m)?;
            if minutes >= 60 {
                return None;
            }
            (parse_u64(h)?, minutes, parse_u64(s)?)
        }
        _ => return None,
    };
    if seconds >= 60 {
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
    if raw.is_empty() || raw.len() > 6 || !raw.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

/// `transcript-(job_[0-9a-f-]{36})` anywhere in the file name (downloads may add " (1)").
pub fn job_id_from_name(file_name: &str) -> Option<String> {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let lower = base.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(found) = lower[search_from..].find("transcript-job_") {
        let start = search_from + found + "transcript-".len();
        let candidate: String = lower[start..].chars().take(40).collect();
        if candidate.len() == 40
            && candidate[4..]
                .chars()
                .all(|ch| ch.is_ascii_hexdigit() || ch == '-')
            && candidate[4..].matches('-').count() == 4
        {
            return Some(candidate);
        }
        search_from = start;
    }
    None
}

/// Title from a file name. Export names (`transcript-job_…`) carry no title, so those get
/// "Transcript from <date>" (editable); other names keep their stem.
pub fn title_from_name(file_name: &str) -> String {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let stem = base
        .rsplit_once('.')
        .map(|(name, _)| name)
        .unwrap_or(base)
        .trim();
    if stem.is_empty() || stem.eq_ignore_ascii_case("paste") {
        return format!("Transcript from {}", today_label());
    }
    if job_id_from_name(base).is_some() || stem.to_ascii_lowercase().starts_with("transcript-job_")
    {
        return format!("Transcript from {}", today_label());
    }
    stem.to_string()
}

/// Today's date as `YYYY-MM-DD` (UTC), without a date library.
pub fn today_label() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or(0) as i64;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Howard Hinnant's days-to-civil algorithm.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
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

/// MuteScroll splits segments over 7 s or 84 characters. Re-merge consecutive cues while the gap
/// is ≤ 40 ms, the previous cue does not end a sentence, the merged text stays ≤ 400 characters,
/// and the next cue does not start with a speaker label (a label starts a new segment).
pub fn merge_cues(cues: &[Cue]) -> Vec<CanonicalSegment> {
    let mut out: Vec<CanonicalSegment> = Vec::new();
    for cue in cues {
        let (speaker, text) = split_speaker_prefix(cue.text.trim());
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
            if speaker.is_none() && gap <= 40 && !ends_sentence && merged_len <= 400 {
                prev.text = format!("{} {}", prev.text.trim_end(), text);
                prev.end_ms = Some(cue.end_ms.max(prev.end_ms.unwrap_or(0)));
                prev.time_quality = TimeQuality::Derived;
                continue;
            }
        }
        out.push(CanonicalSegment {
            idx: out.len() as u32,
            start_ms: Some(cue.start_ms),
            end_ms: Some(cue.end_ms.max(cue.start_ms)),
            speaker,
            text,
            time_quality: TimeQuality::Exact,
            uncertain: Vec::new(),
        });
    }
    out
}

fn is_sentence_end(ch: char) -> bool {
    matches!(ch, '.' | '!' | '?' | ';' | '…' | '»' | '"' | '\u{037E}')
}

/// `Speaker N: text` → (`Speaker N`, `text`). Other prefixes stay part of the text.
pub fn split_speaker_prefix(text: &str) -> (Option<String>, String) {
    let trimmed = text.trim();
    for prefix in ["Speaker ", "Ομιλητής "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            if let Some((num, body)) = rest.split_once(':') {
                let num = num.trim();
                if !num.is_empty() && num.len() <= 3 && num.chars().all(|ch| ch.is_ascii_digit()) {
                    return (Some(format!("Speaker {num}")), body.trim().to_string());
                }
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
    fn long_minute_stamps_and_bad_stamps() {
        assert_eq!(parse_timestamp_ms("[75:12]"), Some(4_512_000));
        assert_eq!(parse_timestamp_ms("[01:75:00]"), None);
        assert_eq!(parse_timestamp_ms("[ab:cd]"), None);
        assert_eq!(parse_timestamp_ms("[12:60]"), None);
        assert_eq!(parse_timestamp_ms("00:00:01.5"), Some(1_500));
    }

    #[test]
    fn job_ids_and_titles_from_file_names() {
        let id = "job_0f1e2d3c-4b5a-4968-8776-655443322110";
        assert_eq!(
            job_id_from_name(&format!("transcript-{id}.txt")).as_deref(),
            Some(id)
        );
        assert_eq!(
            job_id_from_name(&format!("C:\\x\\transcript-{id} (1).srt")).as_deref(),
            Some(id)
        );
        assert_eq!(job_id_from_name("transcript-job_short.txt"), None);
        assert!(title_from_name(&format!("transcript-{id}.txt")).starts_with("Transcript from 20"));
        assert_eq!(
            title_from_name("Interview with Ada.txt"),
            "Interview with Ada"
        );
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_810), (2026, 12, 23));
    }

    #[test]
    fn speaker_label_starts_a_new_segment() {
        let cues = vec![
            Cue {
                start_ms: 0,
                end_ms: 1000,
                text: "Speaker 1: Hello there".into(),
            },
            Cue {
                start_ms: 1000,
                end_ms: 2000,
                text: "my friend".into(),
            },
            Cue {
                start_ms: 2000,
                end_ms: 3000,
                text: "Speaker 2: Hi".into(),
            },
        ];
        let merged = merge_cues(&cues);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(merged[0].text, "Hello there my friend");
        assert_eq!(merged[1].speaker.as_deref(), Some("Speaker 2"));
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
