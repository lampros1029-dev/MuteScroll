//! Deterministic answer checks (ULTRAPLAN §4.7). They add badges and never rewrite the answer.
//!
//! - Every `[n]` must exist.
//! - Every number in a sentence must appear in the passages that sentence cites, else in some
//!   passage (`3,5` ≡ `3.5`, `1.000` ≡ `1,000` ≡ `1000`).
//! - No citation and no refusal → "not supported".
//! - Language mismatch.

use msd_types::api::{AnswerBadge, AnswerSource};

use crate::lang::{self, Lang};
use crate::prompt::{source_header, REFUSAL_EL, REFUSAL_EN};

/// Phase 1 badge type, kept for callers.
pub type VerifyBadge = AnswerBadge;

fn badge(kind: &str, detail: String, value: Option<String>) -> AnswerBadge {
    AnswerBadge {
        kind: kind.to_string(),
        detail,
        value,
    }
}

/// `[n]` markers in order, including `[1, 2]` and `[1][2]`.
pub fn citation_numbers(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for group in citation_groups(text) {
        out.extend(group.numbers);
    }
    out
}

struct CitationGroup {
    start: usize,
    end: usize,
    numbers: Vec<usize>,
}

fn citation_groups(text: &str) -> Vec<CitationGroup> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            let mut j = i + 1;
            let mut numbers = Vec::new();
            let mut current = String::new();
            let mut ok = false;
            while j < bytes.len() {
                let b = bytes[j];
                if b.is_ascii_digit() {
                    current.push(b as char);
                } else if b == b',' || b == b' ' {
                    if !current.is_empty() {
                        numbers.push(current.parse().unwrap_or(0));
                        current.clear();
                    }
                } else if b == b']' {
                    if !current.is_empty() {
                        numbers.push(current.parse().unwrap_or(0));
                    }
                    ok = !numbers.is_empty();
                    break;
                } else {
                    break;
                }
                j += 1;
            }
            if ok {
                out.push(CitationGroup {
                    start: i,
                    end: j + 1,
                    numbers,
                });
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Text with every citation group removed (so `[2]` is never read as a number).
fn without_citations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for group in citation_groups(text) {
        out.push_str(&text[last..group.start]);
        out.push(' ');
        last = group.end;
    }
    out.push_str(&text[last..]);
    out
}

pub fn check_citations(answer: &str, source_count: usize) -> Vec<AnswerBadge> {
    check_citations_in(answer, source_count, Lang::En)
}

/// [`check_citations`] with the badge text in the answer's language.
pub fn check_citations_in(answer: &str, source_count: usize, lang: Lang) -> Vec<AnswerBadge> {
    let mut badges = Vec::new();
    let mut seen = Vec::new();
    for n in citation_numbers(answer) {
        if !(1..=source_count).contains(&n) && !seen.contains(&n) {
            seen.push(n);
            let detail = match lang {
                Lang::En => format!("[{n}] is not one of the quoted passages below."),
                Lang::El => format!("Το [{n}] δεν είναι ένα από τα αποσπάσματα παρακάτω."),
            };
            badges.push(badge("missing_source", detail, Some(n.to_string())));
        }
    }
    badges
}

/// Valid cited source numbers in order of first use.
pub fn cited_sources(answer: &str, source_count: usize) -> Vec<u32> {
    let mut out = Vec::new();
    for n in citation_numbers(answer) {
        if (1..=source_count).contains(&n) && !out.contains(&(n as u32)) {
            out.push(n as u32);
        }
    }
    out
}

/// A number as written plus the values it can stand for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberToken {
    pub raw: String,
    pub forms: Vec<String>,
}

fn trim_int(int: &str) -> String {
    let trimmed = int.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.into()
    }
}

fn decimal(int: &str, frac: &str) -> String {
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() {
        trim_int(int)
    } else {
        format!("{}.{}", trim_int(int), frac)
    }
}

fn number_forms(body: &str) -> Vec<String> {
    if body.contains(':') {
        let parts: Vec<&str> = body.split(':').collect();
        let mut joined = vec![trim_int(parts[0])];
        joined.extend(parts[1..].iter().map(|p| p.to_string()));
        return vec![format!("t{}", joined.join(":"))];
    }
    let mut groups = Vec::new();
    let mut seps = Vec::new();
    let mut current = String::new();
    for ch in body.chars() {
        if ch == '.' || ch == ',' {
            groups.push(std::mem::take(&mut current));
            seps.push(ch);
        } else {
            current.push(ch);
        }
    }
    groups.push(current);
    if seps.is_empty() {
        return vec![trim_int(&groups[0])];
    }
    let last = *seps.last().unwrap_or(&'.');
    let mixed = seps.iter().any(|s| *s != last);
    if mixed {
        // `1,234.5` or `1.234,5`: the last separator is the decimal mark.
        let int: String = groups[..groups.len() - 1].concat();
        return vec![decimal(&int, &groups[groups.len() - 1])];
    }
    if seps.len() == 1 {
        let (int, frac) = (&groups[0], &groups[1]);
        if frac.len() == 3 {
            // `1,000` / `1.000`: grouping or a 3-digit decimal, depending on the language.
            return vec![
                trim_int(&format!("{int}{frac}")),
                format!("{}.{}", trim_int(int), frac),
            ];
        }
        return vec![decimal(int, frac)];
    }
    if groups[1..].iter().all(|g| g.len() == 3) {
        return vec![trim_int(&groups.concat())];
    }
    vec![body.to_string()]
}

/// Numbers in a text. Citation markers, list markers ("1. ") and digits inside words
/// (model names such as "Qwen3.5", "MP3") are skipped.
pub fn numbers_in(text: &str) -> Vec<NumberToken> {
    let cleaned = without_citations(text);
    let chars: Vec<char> = cleaned.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let mut j = i;
        while j < chars.len() {
            let ch = chars[j];
            let separator = matches!(ch, '.' | ',' | ':')
                && j + 1 < chars.len()
                && chars[j + 1].is_ascii_digit();
            if ch.is_ascii_digit() || separator {
                j += 1;
            } else {
                break;
            }
        }
        let preceded_by_letter = start > 0 && chars[start - 1].is_alphabetic();
        let body: String = chars[start..j].iter().collect();
        let line_start = chars[..start]
            .iter()
            .rev()
            .take_while(|ch| **ch != '\n')
            .all(|ch| ch.is_whitespace());
        let list_marker = line_start
            && j < chars.len()
            && matches!(chars[j], '.' | ')')
            && chars.get(j + 1).is_none_or(|ch| ch.is_whitespace())
            && body.chars().all(|ch| ch.is_ascii_digit());
        if !preceded_by_letter && !list_marker {
            let mut raw = body.clone();
            if chars.get(j) == Some(&'%') {
                raw.push('%');
            }
            out.push(NumberToken {
                forms: number_forms(&body),
                raw,
            });
        }
        i = j.max(i + 1);
    }
    out
}

fn source_text(source: &AnswerSource) -> String {
    format!("{}\n{}", source_header(source), source.text)
}

fn forms_of(texts: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for text in texts {
        for token in numbers_in(text) {
            for form in token.forms {
                if !out.contains(&form) {
                    out.push(form);
                }
            }
        }
    }
    out
}

/// Split into sentences; citation groups that open a sentence belong to the one before.
pub fn sentences(answer: &str) -> Vec<String> {
    let chars: Vec<char> = answer.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        current.push(ch);
        let next_is_space = chars.get(i + 1).is_none_or(|c| c.is_whitespace());
        if ch == '\n' || (matches!(ch, '.' | '!' | '?' | ';' | '…') && next_is_space) {
            if !current.trim().is_empty() {
                out.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
        i += 1;
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    let mut merged: Vec<String> = Vec::new();
    for sentence in out {
        let trimmed = sentence.trim_start();
        let groups = citation_groups(trimmed);
        if let (Some(first), Some(prev)) = (groups.first(), merged.last_mut()) {
            if first.start == 0 {
                let mut end = first.end;
                for group in groups.iter().skip(1) {
                    if trimmed[end..group.start].trim().is_empty() {
                        end = group.end;
                    } else {
                        break;
                    }
                }
                prev.push(' ');
                prev.push_str(&trimmed[..end]);
                let rest = trimmed[end..].trim_start_matches(['.', ' ']);
                if !rest.trim().is_empty() {
                    merged.push(rest.to_string());
                }
                continue;
            }
        }
        merged.push(sentence);
    }
    merged
}

/// Every number in the answer must appear in the sources its sentence cites, else in some source.
pub fn check_numbers_against(
    answer: &str,
    sources: &[AnswerSource],
    lang: Lang,
) -> Vec<AnswerBadge> {
    let all: Vec<String> = sources.iter().map(source_text).collect();
    let all_forms = forms_of(&all);
    let mut badges: Vec<AnswerBadge> = Vec::new();
    for sentence in sentences(answer) {
        let cited: Vec<String> = citation_numbers(&sentence)
            .into_iter()
            .filter_map(|n| sources.iter().find(|s| s.n as usize == n))
            .map(source_text)
            .collect();
        let cited_forms = forms_of(&cited);
        for token in numbers_in(&sentence) {
            let in_cited = token.forms.iter().any(|f| cited_forms.contains(f));
            let anywhere = in_cited || token.forms.iter().any(|f| all_forms.contains(f));
            if !anywhere
                && !badges
                    .iter()
                    .any(|b| b.value.as_deref() == Some(token.raw.as_str()))
            {
                let detail = match lang {
                    Lang::En => format!(
                        "Number not found in your transcripts: {}. Check the quoted lines.",
                        token.raw
                    ),
                    Lang::El => format!(
                        "Ο αριθμός δεν βρέθηκε στις απομαγνητοφωνήσεις σου: {}. Έλεγξε τις γραμμές που παρατίθενται.",
                        token.raw
                    ),
                };
                badges.push(badge("number_not_found", detail, Some(token.raw.clone())));
            }
        }
    }
    badges
}

/// Phase 1 helper: numbers in `answer` that are missing from `sources`.
pub fn check_numbers(answer: &str, sources: &str) -> Vec<AnswerBadge> {
    let source = AnswerSource {
        n: 1,
        text: sources.to_string(),
        ..AnswerSource::default()
    };
    check_numbers_against(answer, &[source], Lang::En)
}

fn fold(text: &str) -> String {
    without_citations(text)
        .replace(['’', '‘'], "'")
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// True when the model answered with the refusal string (either language).
pub fn is_refusal(answer: &str) -> bool {
    let folded = fold(answer);
    let folded = folded.trim().trim_matches(['"', '«', '»', ' ']);
    [REFUSAL_EN, REFUSAL_EL].iter().any(|refusal| {
        let r = fold(refusal);
        folded == r || (folded.starts_with(&r) && folded.len() < r.len() + 40)
    })
}

/// All checks for a finished answer.
pub fn verify_answer(answer: &str, sources: &[AnswerSource], expected: Lang) -> Vec<AnswerBadge> {
    let mut badges = check_citations_in(answer, sources.len(), expected);
    if is_refusal(answer) || answer.trim().is_empty() {
        return badges;
    }
    badges.extend(check_numbers_against(answer, sources, expected));
    if cited_sources(answer, sources.len()).is_empty() {
        let detail = match expected {
            Lang::En => "Not supported by a cited passage; check the lines below.",
            Lang::El => "Δεν στηρίζεται σε απόσπασμα με παραπομπή· έλεγξε τις γραμμές παρακάτω.",
        };
        badges.push(badge("unsupported", detail.into(), None));
    }
    if lang::judgeable(&without_citations(answer)) {
        let got = lang::detect(&without_citations(answer));
        if got != expected {
            let detail = match expected {
                Lang::En => "This answer is not in English. Re-answer in English.",
                Lang::El => "Αυτή η απάντηση δεν είναι στα ελληνικά. Απάντησε ξανά στα ελληνικά.",
            };
            badges.push(badge(
                "language_mismatch",
                detail.into(),
                Some(expected.code().into()),
            ));
        }
    }
    badges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(n: u32, text: &str) -> AnswerSource {
        AnswerSource {
            n,
            transcript_id: "t".into(),
            title: "Pricing talk".into(),
            timestamp: "[12:34]".into(),
            end_timestamp: "[13:10]".into(),
            start_ms: Some(754_000),
            speakers: vec!["Speaker 1".into()],
            text: text.into(),
            ..AnswerSource::default()
        }
    }

    #[test]
    fn flags_unknown_citation_and_changed_number() {
        let badges = check_citations("See [3].", 2);
        assert_eq!(badges[0].kind, "missing_source");
        assert_eq!(
            badges[0].detail,
            "[3] is not one of the quoted passages below."
        );
        let greek = check_citations_in("Δες [3].", 2, Lang::El);
        assert_eq!(
            greek[0].detail,
            "Το [3] δεν είναι ένα από τα αποσπάσματα παρακάτω."
        );
        assert_eq!(greek[0].value.as_deref(), Some("3"));
        let nums = check_numbers("The cost is 35%.", "The cost is 3.5%.");
        assert_eq!(nums.len(), 1);
        assert_eq!(nums[0].value.as_deref(), Some("35%"));
    }

    #[test]
    fn decimal_comma_and_grouping_are_the_same_number() {
        assert!(check_numbers("Το κόστος είναι 3,5%.", "The cost is 3.5%.").is_empty());
        assert!(check_numbers("They sold 1,000 copies.", "πούλησαν 1.000 αντίτυπα").is_empty());
        assert!(check_numbers("They sold 1000 copies.", "they sold 1,000 copies").is_empty());
        assert!(check_numbers("Price 1,234.50 euro.", "τιμή 1.234,5 ευρώ").is_empty());
        assert_eq!(
            check_numbers("They sold 1,000 copies.", "Speaker 1 sold copies").len(),
            1
        );
        assert_eq!(
            check_numbers("It grew 2.5 times.", "It grew 25 times.").len(),
            1
        );
    }

    #[test]
    fn citations_list_markers_and_model_names_are_not_numbers() {
        let tokens = numbers_in("1. First point [2].\n2) Second [1, 3] from Qwen3.5 at 12:34.");
        let raws: Vec<&str> = tokens.iter().map(|t| t.raw.as_str()).collect();
        assert_eq!(raws, vec!["12:34"]);
        assert_eq!(tokens[0].forms, vec!["t12:34"]);
    }

    #[test]
    fn numbers_are_checked_against_the_cited_passage_first_then_any_passage() {
        let sources = vec![src(1, "We charge 20 euros."), src(2, "Buyers were 300.")];
        assert!(check_numbers_against(
            "We charge 20 euros [1]. There were 300 buyers [1].",
            &sources,
            Lang::En
        )
        .is_empty());
        let badges = check_numbers_against("We charge 25 euros [1].", &sources, Lang::En);
        assert_eq!(badges[0].kind, "number_not_found");
        // Timestamps from the source header count as written in the source.
        assert!(
            check_numbers_against("Speaker 1 said it at 12:34 [1].", &sources, Lang::En).is_empty()
        );
    }

    #[test]
    fn sentences_keep_trailing_citations() {
        let parts = sentences("Prices rose 5%. [1] Then they fell. [2][3]\nDone.");
        assert_eq!(parts.len(), 3);
        assert!(parts[0].contains("[1]"));
        assert!(parts[1].contains("[2][3]"));
        assert_eq!(citation_numbers(&parts[1]), vec![2, 3]);
    }

    #[test]
    fn refusals_unsupported_and_language_mismatch() {
        let sources = vec![src(1, "We charge 20 euros.")];
        assert!(is_refusal("Your transcripts don’t cover this."));
        assert!(is_refusal(
            "Οι απομαγνητοφωνήσεις σου δεν καλύπτουν αυτό το θέμα."
        ));
        assert!(verify_answer(REFUSAL_EN, &sources, Lang::En).is_empty());
        let badges = verify_answer("They charge twenty euros per seat.", &sources, Lang::En);
        assert!(badges.iter().any(|b| b.kind == "unsupported"));
        let badges = verify_answer("They charge 20 euros per seat [1].", &sources, Lang::El);
        assert!(badges.iter().any(|b| b.kind == "language_mismatch"));
        let ok = verify_answer("Χρεώνουν 20 ευρώ ανά θέση [1].", &sources, Lang::El);
        assert!(ok.is_empty(), "{ok:?}");
        assert_eq!(cited_sources("A [1]. B [1][4]. C [2].", 2), vec![1, 2]);
    }
}
