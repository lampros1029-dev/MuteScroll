//! Deterministic answer checks. They add badges and never rewrite the answer.

use msd_normalize::{normalize_text, tokens};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyBadge {
    pub kind: String,
    pub detail: String,
}

pub fn check_citations(answer: &str, source_count: usize) -> Vec<VerifyBadge> {
    let mut badges = Vec::new();
    for cap in citation_numbers(answer) {
        if cap == 0 || cap > source_count {
            badges.push(VerifyBadge {
                kind: "missing_source".into(),
                detail: format!("no such source: [{cap}]"),
            });
        }
    }
    badges
}

pub fn check_numbers(answer: &str, sources: &str) -> Vec<VerifyBadge> {
    let answer_nums = number_tokens(answer);
    let source_nums = number_tokens(sources);
    answer_nums
        .into_iter()
        .filter(|num| !source_nums.iter().any(|item| item == num))
        .map(|num| VerifyBadge {
            kind: "number_missing".into(),
            detail: format!("Number not found in your transcripts: {num}. Check the quoted lines."),
        })
        .collect()
}

fn citation_numbers(answer: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let chars: Vec<char> = answer.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            let mut j = i + 1;
            let mut raw = String::new();
            while j < chars.len() && chars[j].is_ascii_digit() {
                raw.push(chars[j]);
                j += 1;
            }
            if j < chars.len() && chars[j] == ']' && !raw.is_empty() {
                if let Ok(n) = raw.parse() {
                    out.push(n);
                }
            }
        }
        i += 1;
    }
    out
}

fn number_tokens(text: &str) -> Vec<String> {
    tokens(&normalize_text(text, None))
        .into_iter()
        .filter(|token| token.chars().any(|ch| ch.is_ascii_digit()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_unknown_citation_and_changed_number() {
        let badges = check_citations("See [3].", 2);
        assert_eq!(badges[0].kind, "missing_source");
        let nums = check_numbers("The cost is 35%.", "The cost is 3.5%.");
        assert!(!nums.is_empty());
    }
}
