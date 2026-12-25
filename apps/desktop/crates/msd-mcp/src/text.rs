//! Text helpers for tool output: sanitizing third-party text, timestamps, links, caps.

/// Removes control characters (except newline and tab), bidi overrides and isolates, and
/// zero-width characters, then caps the length in characters. Display text is otherwise
/// kept as imported: numbers and words are never rewritten.
pub fn sanitize(text: &str, max_chars: usize) -> String {
    let cleaned: String = text.chars().filter(|ch| !is_hidden(*ch)).collect();
    cap_chars(&cleaned, max_chars)
}

/// Single-line variant for titles, names and ids.
pub fn sanitize_line(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .chars()
        .filter(|ch| !is_hidden(*ch))
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .collect();
    cap_chars(cleaned.trim(), max_chars)
}

fn is_hidden(ch: char) -> bool {
    if ch == '\n' || ch == '\t' {
        return false;
    }
    if ch.is_control() {
        return true;
    }
    matches!(
        ch,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
            | '\u{061C}'
            | '\u{180E}'
    )
}

/// Caps `text` at `max_chars` characters, ending with an ellipsis when it was cut.
pub fn cap_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// `mm:ss`, or `hh:mm:ss` when the transcript is an hour or longer.
pub fn timestamp(ms: u64, duration_seconds: Option<f64>) -> String {
    let whole = ms / 1000;
    let h = whole / 3600;
    let m = (whole % 3600) / 60;
    let s = whole % 60;
    let long = duration_seconds.map(|d| d >= 3600.0).unwrap_or(false) || h > 0;
    if long {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Label for a passage without timestamps.
pub fn untimed_label(paragraph_index: u32) -> String {
    format!("¶ {}, no timestamp", paragraph_index + 1)
}

/// Parses `"12:34"`, `"1:02:03"` or `"95"` (seconds) into milliseconds.
pub fn parse_start(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    if parts.len() > 3 || parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    let mut seconds: f64 = 0.0;
    for (index, part) in parts.iter().enumerate() {
        let value: f64 = part.parse().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        if index > 0 && index == parts.len() - 1 && value >= 60.0 {
            return None;
        }
        seconds = seconds * 60.0 + value;
    }
    Some((seconds * 1000.0).round() as u64)
}

/// Link to a moment: the source page at that second when its host takes a start time (the
/// engine's limited host list, ported from the website), else the in-app reader link
/// `mutescroll-desktop://open?transcript=…&t=…`.
pub fn passage_link(
    source_url: Option<&str>,
    transcript_id: &str,
    start_ms: Option<u64>,
) -> String {
    msd_retrieve::seek::citation_link(source_url, transcript_id, start_ms).0
}

/// A link the engine already computed, when it is one of ours to hand out.
pub fn usable_link(link: Option<&str>) -> Option<String> {
    let link = link?.trim();
    (link.starts_with("https://")
        || link.starts_with("http://")
        || link.starts_with("mutescroll-desktop://open?"))
    .then(|| link.to_string())
}

/// Case-insensitive containment used for title and creator filters.
pub fn contains_folded(haystack: &str, needle: &str) -> bool {
    haystack
        .to_lowercase()
        .contains(&needle.trim().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_bidi_zero_width_and_controls() {
        let raw = "Price\u{202E}gnp.exe\u{200B} is 1,000\u{0007}\r\nok";
        assert_eq!(sanitize(raw, 100), "Pricegnp.exe is 1,000\nok");
        assert_eq!(sanitize_line("  A\ttitle\n ", 100), "A title");
    }

    #[test]
    fn caps_on_characters_not_bytes() {
        assert_eq!(cap_chars("Ελλάδα", 4), "Ελλ…");
        assert_eq!(cap_chars("short", 10), "short");
    }

    #[test]
    fn formats_and_parses_times() {
        assert_eq!(timestamp(754_000, Some(900.0)), "12:34");
        assert_eq!(timestamp(3_723_000, Some(4000.0)), "01:02:03");
        assert_eq!(timestamp(5_000, Some(4000.0)), "00:00:05");
        assert_eq!(parse_start("12:34"), Some(754_000));
        assert_eq!(parse_start("1:02:03"), Some(3_723_000));
        assert_eq!(parse_start("95"), Some(95_000));
        assert_eq!(parse_start("12:75"), None);
        assert_eq!(parse_start("abc"), None);
        assert_eq!(parse_start(""), None);
    }

    #[test]
    fn links_open_the_reader_unless_the_host_takes_a_start_time() {
        // Hosts outside the engine's limited list never get a guessed time parameter.
        assert_eq!(
            passage_link(Some("https://example.com/watch?v=abc"), "t1", Some(75_500)),
            "mutescroll-desktop://open?transcript=t1&t=75"
        );
        assert_eq!(
            passage_link(None, "t1", None),
            "mutescroll-desktop://open?transcript=t1&t=0"
        );
        assert_eq!(usable_link(Some("javascript:alert(1)")), None);
        assert_eq!(
            usable_link(Some("mutescroll-desktop://open?transcript=t1&t=5")).as_deref(),
            Some("mutescroll-desktop://open?transcript=t1&t=5")
        );
    }
}
