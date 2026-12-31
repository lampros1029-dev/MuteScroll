//! Shared ingest helpers: timestamps, speakers, SRT/VTT cue re-merge, job ids.

use std::collections::HashMap;

use msd_types::texts::{fill, texts};
use msd_types::Lang;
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
    // Checked: `[99999999999999999:00:00]` is no time, not an overflow.
    let clock_s = hours
        .checked_mul(3600)?
        .checked_add(minutes.checked_mul(60)?)?
        .checked_add(seconds)?;
    clock_s.checked_mul(1000)?.checked_add(frac_ms)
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

/// Title from a file name (ULTRAPLAN 1.7 and 3.2: "Transcript from <date>", editable). A
/// meaningful stem ("Interview with Ada.srt") is the title. Export names
/// (`transcript-job_….srt`), pastes and generic names ("captions (1).vtt", "2026-12-24.txt")
/// carry none, so they get "Transcript from 24 Dec 2026, 14:05" in local time, plus the first
/// 8 characters of the job id when the name has one, so a batch of exports does not end up
/// with one title.
pub fn title_from_name(file_name: &str) -> String {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let stem = base
        .rsplit_once('.')
        .map(|(name, _)| name)
        .unwrap_or(base)
        .trim();
    let job = job_id_from_name(base);
    if job.is_some()
        || stem.to_ascii_lowercase().starts_with("transcript-job_")
        || !meaningful_stem(stem)
    {
        return untitled_title(job.as_deref(), local_now());
    }
    stem.to_string()
}

/// Local date and time: (year, month 1-12, day, hour, minute).
pub type LocalStamp = (i64, u32, u32, u32, u32);

static TITLE_LANGUAGE: std::sync::OnceLock<fn() -> Lang> = std::sync::OnceLock::new();

/// The app tells the importer the language of its UI, read at each import, so an untitled
/// import gets its title in the language the person uses (UX3-17). Unset: English.
pub fn set_title_language(language: fn() -> Lang) {
    let _ = TITLE_LANGUAGE.set(language);
}

/// "Transcript from 24 Dec 2026, 14:05" (+ " (0f1e2d3c)" with a job id), in the language of the
/// app's UI.
pub fn untitled_title(job_id: Option<&str>, at: LocalStamp) -> String {
    let lang = TITLE_LANGUAGE.get().map_or(Lang::En, |language| language());
    untitled_title_in(lang, job_id, at)
}

/// [`untitled_title`] in a given language.
pub fn untitled_title_in(lang: Lang, job_id: Option<&str>, at: LocalStamp) -> String {
    let (y, m, d, hh, mm) = at;
    let own = texts(lang);
    let mut title = fill(
        own.untitled,
        &[
            ("day", &d.to_string()),
            ("month", own.months[(m.clamp(1, 12) - 1) as usize]),
            ("year", &y.to_string()),
            ("time", &format!("{hh:02}:{mm:02}")),
        ],
    );
    if let Some(job) = job_id {
        let short: String = job
            .trim_start_matches("job_")
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .take(8)
            .collect();
        if !short.is_empty() {
            title.push_str(&format!(" ({short})"));
        }
    }
    title
}

/// A stem says something about the content: it has letters and is not only a generic word
/// ("transcript", "captions", "untitled", "New Text Document") with copy numbers.
fn meaningful_stem(stem: &str) -> bool {
    const GENERIC: &[&str] = &[
        "transcript",
        "transcription",
        "transcripts",
        "subtitles",
        "subtitle",
        "subs",
        "captions",
        "caption",
        "untitled",
        "new text document",
        "document",
        "text",
        "export",
        "file",
        "paste",
        "audio",
        "video",
        "output",
        // Spanish, German, French and Portuguese
        "transcripción",
        "transcripciones",
        "subtítulos",
        "sin título",
        "nuevo documento de texto",
        "documento",
        "texto",
        "archivo",
        "vídeo",
        "transkript",
        "transkripte",
        "transkription",
        "untertitel",
        "unbenannt",
        "neues textdokument",
        "dokument",
        "datei",
        "transcriptions",
        "sous titres",
        "sans titre",
        "nouveau document texte",
        "fichier",
        "texte",
        "transcrição",
        "transcrições",
        "legendas",
        "sem título",
        "novo documento de texto",
        "arquivo",
        "ficheiro",
        "áudio",
        // Greek
        "απομαγνητοφώνηση",
        "υπότιτλοι",
        "χωρίς τίτλο",
        "νέο έγγραφο κειμένου",
    ];
    let lower = stem.to_lowercase();
    let words: String = lower
        .chars()
        .map(|c| if c.is_alphabetic() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    !words.is_empty() && !GENERIC.contains(&words.as_str())
}

/// Local time now. Windows: `GetLocalTime`; elsewhere UTC.
pub fn local_now() -> LocalStamp {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: GetLocalTime only writes the SYSTEMTIME it is given.
        let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut st) };
        if st.wYear > 0 {
            return (
                i64::from(st.wYear),
                u32::from(st.wMonth),
                u32::from(st.wDay),
                u32::from(st.wHour),
                u32::from(st.wMinute),
            );
        }
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let rest = secs % 86_400;
    (y, m, d, (rest / 3_600) as u32, ((rest % 3_600) / 60) as u32)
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

/// The language a file declares, in lower case. It counts only as a short code: two or three
/// letters, with a region or script behind them when there is one ("pt-BR", "zh-Hant-TW"). Any
/// other value is no language, and the text itself tells it.
pub(crate) fn declared_language(value: &str) -> Option<String> {
    let value = value.trim();
    let mut parts = value.split(['-', '_']);
    let language = parts.next()?;
    let regions: Vec<&str> = parts.collect();
    let valid = (2..=3).contains(&language.len())
        && language.bytes().all(|byte| byte.is_ascii_alphabetic())
        && regions.len() <= 2
        && regions.iter().all(|part| {
            (2..=4).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
    valid.then(|| value.to_ascii_lowercase())
}

/// Map raw speaker labels to `Speaker N` by first appearance. Null stays null.
pub fn map_speakers(segments: &mut [CanonicalSegment]) {
    let mut seen: HashMap<String, usize> = HashMap::new();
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
        let next = seen.len() + 1;
        let number = *seen.entry(trimmed.to_string()).or_insert(next);
        segment.speaker = Some(format!("Speaker {number}"));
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

/// The longest length a transcript may declare: a week. A longer, negative or not-finite value
/// (a damaged or hand-edited file) is no duration at all.
pub const MAX_DURATION_S: f64 = 7.0 * 24.0 * 3600.0;

/// `Some(seconds)` when `seconds` is a plausible transcript length (0 to [`MAX_DURATION_S`]).
pub fn plausible_duration(seconds: f64) -> Option<f64> {
    (seconds.is_finite() && (0.0..=MAX_DURATION_S).contains(&seconds)).then_some(seconds)
}

/// Fill missing end times from the next start, then duration, then chars/15.
pub fn fill_end_times(segments: &mut [CanonicalSegment], duration_s: Option<f64>) {
    // An implausible duration (1e308 would round to u64::MAX milliseconds) is ignored.
    let duration_s = duration_s.and_then(plausible_duration);
    for i in 0..segments.len() {
        if segments[i].end_ms.is_some() {
            continue;
        }
        if let Some(next) = segments.get(i + 1).and_then(|item| item.start_ms) {
            segments[i].end_ms = Some(next);
            continue;
        }
        // A declared duration ends the last segment only when it is not before that segment's
        // start (a wrong `duration` line must not make a segment end before it starts).
        if let Some(duration) = duration_s {
            let end = (duration * 1000.0).round() as u64;
            if segments[i].start_ms.is_none_or(|start| end >= start) {
                segments[i].end_ms = Some(end);
                continue;
            }
        }
        if let Some(start) = segments[i].start_ms {
            let extra = ((segments[i].text.chars().count() as f64) / 15.0 * 1000.0).round() as u64;
            segments[i].end_ms = Some(start.saturating_add(extra.max(1)));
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

pub(crate) fn is_sentence_end(ch: char) -> bool {
    matches!(ch, '.' | '!' | '?' | ';' | '…' | '»' | '"' | '\u{037E}')
}

/// "Speaker" before a number, as other tools and people write it.
const SPEAKER_WORDS: [&str; 13] = [
    "Speaker ",
    "Ομιλητής ",
    "Hablante ",
    "Orador ",
    "Interlocutor ",
    "Sprecher ",
    "Sprecherin ",
    "Locuteur ",
    "Intervenant ",
    "Orateur ",
    "Falante ",
    "Participante ",
    "Locutor ",
];

/// `Speaker N: text` → (`Speaker N`, `text`). Other prefixes stay part of the text.
pub fn split_speaker_prefix(text: &str) -> (Option<String>, String) {
    let trimmed = text.trim();
    for prefix in SPEAKER_WORDS {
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

/// "Anna: Welcome": up to four words and a colon. A title can look the same ("Rome: how it
/// fell"), so it only tells that someone may have said the line.
pub(crate) fn may_start_with_name(line: &str) -> bool {
    let Some((name, rest)) = line.split_once([':', '：']) else {
        return false;
    };
    let first = name.chars().find(|ch| ch.is_alphanumeric());
    first.is_some_and(char::is_alphabetic)
        && name.split_whitespace().count() <= 4
        && !rest.starts_with("//")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn untimed_end(start_ms: u64, text: &str) -> CanonicalSegment {
        CanonicalSegment {
            idx: 0,
            start_ms: Some(start_ms),
            end_ms: None,
            speaker: None,
            text: text.to_string(),
            time_quality: TimeQuality::Exact,
            uncertain: Vec::new(),
        }
    }

    #[test]
    fn a_clock_too_big_to_count_is_no_time() {
        assert_eq!(parse_timestamp_ms("[75:12]"), Some(4_512_000));
        assert_eq!(parse_timestamp_ms("99999999999999999:00:00"), None);
        assert_eq!(parse_timestamp_ms("18446744073709551615:59"), None);
    }

    #[test]
    fn a_declared_duration_ends_the_last_segment_only_when_it_is_after_its_start() {
        // Declared 5 s, last line at 1:00: the text-length estimate ends it instead.
        let mut short = vec![untimed_end(1_000, "first"), untimed_end(60_000, "last")];
        fill_end_times(&mut short, Some(5.0));
        assert_eq!(short[0].end_ms, Some(60_000));
        let end = short[1].end_ms.unwrap();
        assert!(end > 60_000, "{end}");
        // A duration after the last start is used as is.
        let mut long = vec![untimed_end(60_000, "last")];
        fill_end_times(&mut long, Some(90.0));
        assert_eq!(long[0].end_ms, Some(90_000));
    }

    #[test]
    fn untitled_imports_are_titled_in_greek_for_the_greek_ui() {
        let at = (2026, 12, 24, 9, 5);
        assert_eq!(
            untitled_title_in(Lang::El, None, at),
            "Απομαγνητοφώνηση από 24 Δεκ 2026, 09:05"
        );
        assert_eq!(
            untitled_title_in(Lang::El, Some("job_0f1e2d3c-4b5a"), at),
            "Απομαγνητοφώνηση από 24 Δεκ 2026, 09:05 (0f1e2d3c)"
        );
        assert_eq!(
            untitled_title_in(Lang::En, None, at),
            "Transcript from 24 Dec 2026, 09:05"
        );
    }

    #[test]
    fn untitled_imports_have_a_date_in_every_language() {
        for lang in Lang::ALL {
            let title = untitled_title_in(lang, Some("job_0f1e2d3c-4b5a"), (2026, 12, 24, 9, 5));
            assert!(title.contains("24") && title.contains("2026"), "{title}");
            assert!(title.contains("09:05"), "{title}");
            assert!(title.ends_with("(0f1e2d3c)"), "{title}");
            assert!(!title.contains('{'), "{title}");
        }
        for stem in [
            "transcripción",
            "Untertitel (2)",
            "sous-titres",
            "Sem título",
        ] {
            assert!(!meaningful_stem(stem), "{stem}");
        }
    }

    #[test]
    fn speakers_are_read_in_every_language() {
        for line in [
            "Speaker 2: hello",
            "Ομιλητής 2: hello",
            "Hablante 2: hello",
            "Sprecher 2: hello",
            "Locuteur 2 : hello",
            "Falante 2: hello",
        ] {
            assert_eq!(
                split_speaker_prefix(line),
                (Some("Speaker 2".into()), "hello".into()),
                "{line}"
            );
        }
    }

    #[test]
    fn untitled_imports_get_a_date_time_and_job_title() {
        let at = (2026, 12, 24, 9, 5);
        assert_eq!(
            untitled_title(None, at),
            "Transcript from 24 Dec 2026, 09:05"
        );
        assert_eq!(
            untitled_title(Some("job_0f1e2d3c-4b5a-4968-8776-655443322110"), at),
            "Transcript from 24 Dec 2026, 09:05 (0f1e2d3c)"
        );
        // Two exports of different jobs never share a title.
        let a = title_from_name("transcript-job_0f1e2d3c-4b5a-4968-8776-655443322110.srt");
        let b = title_from_name("transcript-job_11111111-2222-4333-8444-555555555555.vtt");
        assert_ne!(a, b);
        assert!(a.ends_with("(0f1e2d3c)") && b.ends_with("(11111111)"));
        // Meaningful stems stay; generic ones get the date title.
        assert_eq!(
            title_from_name("C:\\Talks\\Interview with Ada.srt"),
            "Interview with Ada"
        );
        assert_eq!(
            title_from_name("Συνέντευξη Μαρίας.txt"),
            "Συνέντευξη Μαρίας"
        );
        for generic in [
            "captions (1).vtt",
            "2026-12-24.txt",
            "New Text Document.txt",
            "paste",
            "transcript.srt",
            "subtitles_02.srt",
        ] {
            assert!(
                title_from_name(generic).starts_with("Transcript from "),
                "{generic}"
            );
        }
        let now = local_now();
        assert!(now.0 >= 2026 && (1..=12).contains(&now.1) && now.3 < 24 && now.4 < 60);
    }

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
        let untitled = title_from_name(&format!("transcript-{id}.txt"));
        assert!(untitled.starts_with("Transcript from "), "{untitled}");
        assert!(untitled.contains(", "), "the time is added: {untitled}");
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
