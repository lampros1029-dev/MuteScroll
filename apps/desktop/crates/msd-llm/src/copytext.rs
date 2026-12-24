//! Text for Copy, Copy cited passages and chat export (ULTRAPLAN §3.13, §3.14, §4.8).
//! Copied answers end with the AI footer; exports carry front matter with the same fields.
//! Cited passages are verbatim transcript lines, so they carry no AI footer.

use msd_types::api::AnswerSource;

use crate::label::{export_footer, export_footer_el};
use crate::lang::Lang;

/// Best link for a source: the source page at that second when known, else the reader line.
pub fn source_link(source: &AnswerSource) -> &str {
    match source.source_url.as_deref() {
        Some(url) if url.starts_with("https://") || url.starts_with("http://") => url,
        _ => source.open_url.as_str(),
    }
}

fn range(source: &AnswerSource) -> String {
    if source.end_timestamp.is_empty() || source.end_timestamp == source.timestamp {
        source.timestamp.clone()
    } else {
        format!("{}–{}", source.timestamp, source.end_timestamp)
    }
}

/// `[1] Title @ [12:34]–[13:10] — <link>`
pub fn citation_line(source: &AnswerSource) -> String {
    let link = source_link(source);
    let mut line = format!("[{}] {} @ {}", source.n, source.title, range(source));
    if !link.is_empty() {
        line.push_str(" — ");
        line.push_str(link);
    }
    line
}

/// Answer text, its citation lines, then the AI footer.
pub fn answer_copy(
    answer: &str,
    cited: &[AnswerSource],
    model: &str,
    version: &str,
    lang: Lang,
) -> String {
    let mut out = answer.trim().to_string();
    if !cited.is_empty() {
        out.push_str("\n\n");
        out.push_str(
            &cited
                .iter()
                .map(citation_line)
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    out.push_str("\n\n");
    out.push_str(&match lang {
        Lang::En => export_footer(model, version),
        Lang::El => export_footer_el(model, version),
    });
    out
}

/// Verbatim `[mm:ss] Speaker N: text` lines under a «Title» · time · link header per source.
/// `lines` gives each source's timestamped lines when the caller has them, else the window text.
pub fn cited_passages(
    sources: &[AnswerSource],
    lines: &dyn Fn(&AnswerSource) -> Vec<String>,
) -> String {
    let mut blocks = Vec::new();
    for source in sources {
        let mut block = format!("«{}» · {}", source.title, range(source));
        let link = source_link(source);
        if !link.is_empty() {
            block.push('\n');
            block.push_str(link);
        }
        let mut body = lines(source);
        if body.is_empty() {
            body = source
                .text
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| {
                    if line.starts_with('[') || line.starts_with('¶') {
                        line.to_string()
                    } else {
                        format!("{} {line}", source.timestamp)
                    }
                })
                .collect();
        }
        for line in body {
            block.push('\n');
            block.push_str(&line);
        }
        blocks.push(block);
    }
    blocks.join("\n\n")
}

/// One exported turn.
#[derive(Debug, Clone, Default)]
pub struct ExportTurn {
    pub question: String,
    pub answer: String,
    pub cited: Vec<AnswerSource>,
    pub label: String,
    /// True when a model wrote the answer (refusals and notices are not AI text).
    pub ai_generated: bool,
}

fn yaml_value(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Markdown export of a conversation, with front matter when any answer is AI-generated.
pub fn export_markdown(title: &str, turns: &[ExportTurn], model: &str, version: &str) -> String {
    let mut out = String::new();
    if turns.iter().any(|t| t.ai_generated) {
        out.push_str("---\n");
        out.push_str("ai_generated: true\n");
        out.push_str("generator: \"MuteScroll Desktop\"\n");
        out.push_str(&format!("version: {}\n", yaml_value(version)));
        out.push_str(&format!("model: {}\n", yaml_value(model)));
        out.push_str("---\n\n");
    }
    out.push_str(&format!("# {}\n", title.trim()));
    for turn in turns {
        out.push_str(&format!("\n## {}\n\n", turn.question.trim()));
        out.push_str(turn.answer.trim());
        out.push('\n');
        if !turn.label.is_empty() {
            out.push_str(&format!("\n_{}_\n", turn.label));
        }
        if !turn.cited.is_empty() {
            out.push('\n');
            for source in &turn.cited {
                out.push_str(&format!("- {}\n", citation_line(source)));
            }
        }
    }
    if turns.iter().any(|t| t.ai_generated) {
        out.push('\n');
        out.push_str(&export_footer(model, version));
        out.push('\n');
    }
    out
}

/// Unix milliseconds as `2026-12-23T10:15:00Z`.
pub fn iso_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(n: u32) -> AnswerSource {
        AnswerSource {
            n,
            transcript_id: "t1".into(),
            title: "Pricing talk".into(),
            timestamp: "[12:34]".into(),
            end_timestamp: "[13:10]".into(),
            start_ms: Some(754_000),
            text: "Speaker 1: The price is 20 euros.\nSpeaker 2: Per seat.".into(),
            open_url: "mutescroll-desktop://open?transcript=t1&t=754".into(),
            ..AnswerSource::default()
        }
    }

    #[test]
    fn copied_answers_carry_citation_lines_and_the_ai_footer() {
        let text = answer_copy(
            "It is 20 euros [1].",
            &[source(1)],
            "Qwen3.5-2B",
            "0.1.0",
            Lang::En,
        );
        assert!(text.starts_with("It is 20 euros [1]."));
        assert!(text.contains(
            "[1] Pricing talk @ [12:34]–[13:10] — mutescroll-desktop://open?transcript=t1&t=754"
        ));
        assert!(text.ends_with(
            "— AI-generated by Qwen3.5-2B in MuteScroll Desktop 0.1.0 from your transcripts. Check the cited timestamps."
        ));
        let mut linked = source(1);
        linked.source_url = Some("https://example.org/watch?t=754".into());
        assert_eq!(source_link(&linked), "https://example.org/watch?t=754");
        assert!(answer_copy("x", &[], "M", "1", Lang::El).contains("Δημιουργήθηκε από ΤΝ"));
    }

    #[test]
    fn cited_passages_are_verbatim_lines_without_an_ai_footer() {
        let text = cited_passages(&[source(1)], &|_| {
            vec!["[12:34] Speaker 1: The price is 20 euros.".into()]
        });
        assert!(text.starts_with("«Pricing talk» · [12:34]–[13:10]\nmutescroll-desktop://"));
        assert!(text.ends_with("[12:34] Speaker 1: The price is 20 euros."));
        assert!(!text.contains("AI-generated"));
        let fallback = cited_passages(&[source(1)], &|_| Vec::new());
        assert!(fallback.contains("[12:34] Speaker 2: Per seat."));
    }

    #[test]
    fn export_has_front_matter_turns_and_footer() {
        let turns = vec![ExportTurn {
            question: "What is the price?".into(),
            answer: "It is 20 euros [1].".into(),
            cited: vec![source(1)],
            label: "AI answer from Qwen3.5-2B on this PC".into(),
            ai_generated: true,
        }];
        let md = export_markdown("What is the price?", &turns, "Qwen3.5-2B", "0.1.0");
        assert!(md.starts_with("---\nai_generated: true\ngenerator: \"MuteScroll Desktop\"\nversion: \"0.1.0\"\nmodel: \"Qwen3.5-2B\"\n---\n"));
        assert!(md.contains("## What is the price?"));
        assert!(md.contains("- [1] Pricing talk @ [12:34]–[13:10]"));
        assert!(md.trim_end().ends_with("Check the cited timestamps."));
        let plain = export_markdown(
            "Q",
            &[ExportTurn {
                question: "Q".into(),
                answer: "No.".into(),
                ..ExportTurn::default()
            }],
            "M",
            "1",
        );
        assert!(!plain.contains("ai_generated"));
    }

    #[test]
    fn iso_dates() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_798_000_000_000), "2026-12-23T04:26:40Z");
        assert_eq!(iso_utc(951_782_400_000), "2000-02-29T00:00:00Z");
    }
}
