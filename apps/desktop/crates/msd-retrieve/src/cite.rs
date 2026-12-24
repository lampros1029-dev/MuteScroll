//! Timestamp labels and citations. Untimed lines use "¶ N, no timestamp".

/// `[MM:SS]` under one hour, `[HH:MM:SS]` otherwise. Port of MuteScroll `formatTimestamp`
/// (`apps/web/src/lib/format.ts`): the total duration decides the format.
pub fn format_timestamp(seconds: f64, total_duration_seconds: f64) -> String {
    let secs = if seconds.is_finite() && seconds > 0.0 {
        seconds
    } else {
        0.0
    };
    let total = if total_duration_seconds.is_finite() && total_duration_seconds > 0.0 {
        total_duration_seconds
    } else {
        0.0
    };
    let whole = secs.floor() as u64;
    let h = whole / 3600;
    let m = (whole % 3600) / 60;
    let s = whole % 60;
    if total >= 3600.0 {
        format!("[{h:02}:{m:02}:{s:02}]")
    } else {
        format!("[{:02}:{s:02}]", h * 60 + m)
    }
}

pub fn format_ms(start_ms: Option<u64>, duration_s: f64) -> String {
    match start_ms {
        Some(ms) => format_timestamp(ms as f64 / 1000.0, duration_s),
        None => "¶ no timestamp".to_string(),
    }
}

/// Label for a segment: its timestamp, or its paragraph number when the import had no times.
pub fn segment_label(start_ms: Option<u64>, idx: u32, duration_s: f64) -> String {
    match start_ms {
        Some(ms) => format_timestamp(ms as f64 / 1000.0, duration_s),
        None => untimed_label(idx),
    }
}

pub fn untimed_label(paragraph_idx: u32) -> String {
    format!("¶ {}, no timestamp", paragraph_idx + 1)
}

/// `Title @ [12:34]–[13:10]` (a single label when start and end are the same).
pub fn citation_line(title: &str, start: &str, end: &str) -> String {
    if end.is_empty() || end == start {
        format!("{title} @ {start}")
    } else {
        format!("{title} @ {start}–{end}")
    }
}

/// Numbered citation for copies and exports: `[1] Title @ 12:34–13:10 — <url>`.
pub fn numbered_citation(
    n: usize,
    title: &str,
    start: &str,
    end: &str,
    link: Option<&str>,
) -> String {
    let strip = |label: &str| {
        label
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string()
    };
    let span = if end.is_empty() || end == start {
        strip(start)
    } else {
        format!("{}–{}", strip(start), strip(end))
    };
    match link {
        Some(url) if !url.is_empty() => format!("[{n}] {title} @ {span} — {url}"),
        _ => format!("[{n}] {title} @ {span}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_one_hour_uses_mm_ss() {
        assert_eq!(format_timestamp(754.0, 1200.0), "[12:34]");
        assert_eq!(format_timestamp(3599.9, 3599.0), "[59:59]");
    }

    #[test]
    fn over_one_hour_uses_hh_mm_ss() {
        assert_eq!(format_timestamp(3723.0, 4000.0), "[01:02:03]");
        assert_eq!(format_timestamp(12.0, 3600.0), "[00:00:12]");
    }

    #[test]
    fn bad_numbers_clamp_to_zero() {
        assert_eq!(format_timestamp(f64::NAN, 10.0), "[00:00]");
        assert_eq!(format_timestamp(-3.0, f64::INFINITY), "[00:00]");
    }

    #[test]
    fn untimed_paragraph() {
        assert_eq!(untimed_label(11), "¶ 12, no timestamp");
        assert_eq!(segment_label(None, 2, 0.0), "¶ 3, no timestamp");
    }

    #[test]
    fn citations() {
        assert_eq!(
            citation_line("Talk", "[12:34]", "[13:10]"),
            "Talk @ [12:34]–[13:10]"
        );
        assert_eq!(
            citation_line("Talk", "[12:34]", "[12:34]"),
            "Talk @ [12:34]"
        );
        assert_eq!(
            numbered_citation(1, "Talk", "[12:34]", "[13:10]", Some("https://youtu.be/x")),
            "[1] Talk @ 12:34–13:10 — https://youtu.be/x"
        );
    }
}
