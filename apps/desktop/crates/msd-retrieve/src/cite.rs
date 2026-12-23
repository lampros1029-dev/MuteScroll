//! Timestamp labels and in-app citations. Untimed lines use "¶ N, no timestamp".

/// `[MM:SS]` under one hour, `[HH:MM:SS]` otherwise. Matches MuteScroll `formatTimestamp`.
pub fn format_timestamp(seconds: f64, total_duration_seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "[00:00]".to_string();
    }
    let whole = seconds.floor() as u64;
    let h = whole / 3600;
    let m = (whole % 3600) / 60;
    let s = whole % 60;
    if total_duration_seconds >= 3600.0 {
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

pub fn untimed_label(paragraph_idx: u32) -> String {
    format!("¶ {}, no timestamp", paragraph_idx + 1)
}

pub fn citation_line(title: &str, start: &str, end: &str) -> String {
    format!("{title} @ {start}–{end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_one_hour_uses_mm_ss() {
        assert_eq!(format_timestamp(754.0, 1200.0), "[12:34]");
    }

    #[test]
    fn over_one_hour_uses_hh_mm_ss() {
        assert_eq!(format_timestamp(3723.0, 4000.0), "[01:02:03]");
    }

    #[test]
    fn untimed_paragraph() {
        assert_eq!(untimed_label(11), "¶ 12, no timestamp");
    }
}
