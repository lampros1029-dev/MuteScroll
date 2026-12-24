//! Deterministic answer checks (ULTRAPLAN §4.7). They add badges and never rewrite the answer.
//!
//! - Every `[n]` must exist.
//! - Every number in a sentence, in digits or in words, must appear in the passages that
//!   sentence cites, else in some passage (`3,5` ≡ `3.5`, `1.000` ≡ `1,000` ≡ `1000`,
//!   `18` ≡ `eighteen` ≡ `δεκαοκτώ`).
//! - A unit or a bound the answer puts next to a number (`degrees Celsius`, `%`, `€`, `more
//!   than`, `minus`, `πάνω από`) must be next to that number in a passage in the same language
//!   ("eighteen degrees Celsius" when the passage says "eighteen degrees" is flagged).
//! - No citation and no refusal → "not supported"; a cited sentence that shares almost no
//!   content words with the passages it cites (same language) is "not supported" too.
//! - Language mismatch.

use msd_types::api::{AnswerBadge, AnswerSource};

use crate::lang::{self, Lang};
use crate::numbers::{self, number_forms, Mention};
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

/// One passage, read once for every sentence of the answer.
struct Passage {
    n: u32,
    lang: Lang,
    text: String,
    mentions: Vec<Mention>,
}

impl Passage {
    fn new(source: &AnswerSource) -> Self {
        let text = without_citations(&source_text(source));
        let lang = source
            .language
            .as_deref()
            .and_then(Lang::from_code)
            .unwrap_or_else(|| lang::detect(&source.text));
        Self {
            n: source.n,
            lang,
            mentions: numbers::mentions(&text),
            text,
        }
    }

    fn has(&self, number: &Mention) -> bool {
        self.mentions.iter().any(|m| m.shares_value(number))
    }
}

/// Whitespace collapsed, at most 80 characters.
fn squash(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= 80 {
        joined
    } else {
        let cut: String = joined.chars().take(79).collect();
        format!("{}…", cut.trim_end())
    }
}

/// `(what the answer says, what the closest passage says)` when the answer puts a unit or a
/// bound next to `number` that no passage in its language has next to that number.
fn wording_change(
    text: &str,
    number: &Mention,
    pool: &[&Passage],
    lang: Lang,
) -> Option<(String, String)> {
    let (units, units_start, units_end) = numbers::units_next_to(number);
    let added = numbers::qualifier(number, false);
    if units.is_empty() && added.is_none() {
        return None;
    }
    let mut best: Option<(usize, &Passage, &Mention)> = None;
    for passage in pool.iter().filter(|p| p.lang == lang) {
        for other in passage.mentions.iter().filter(|m| m.shares_value(number)) {
            let around = numbers::context_stems(other);
            let mut missing = units.iter().filter(|u| !around.contains(u)).count();
            if let Some((kind, _)) = added {
                if numbers::qualifier(other, true).map(|q| q.0) != Some(kind) {
                    missing += 1;
                }
            }
            if missing == 0 {
                return None;
            }
            if best.is_none_or(|(fewest, _, _)| missing < fewest) {
                best = Some((missing, passage, other));
            }
        }
    }
    let (_, passage, other) = best?;
    let start = added.map_or(units_start, |(_, at)| at.min(units_start));
    let said = squash(&text[start..units_end]);
    let (_, other_start, _) = numbers::units_next_to(other);
    let other_start =
        numbers::qualifier(other, true).map_or(other_start, |(_, at)| at.min(other_start));
    Some((said, squash(&passage.text[other_start..other.phrase_end])))
}

fn push_once(badges: &mut Vec<AnswerBadge>, kind: &str, detail: String, value: String) {
    if !badges
        .iter()
        .any(|b| b.kind == kind && b.value.as_deref() == Some(value.as_str()))
    {
        badges.push(badge(kind, detail, Some(value)));
    }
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

/// Every number in the answer must appear in the sources its sentence cites, else in some
/// source; a unit or bound next to it must be next to it there too.
pub fn check_numbers_against(
    answer: &str,
    sources: &[AnswerSource],
    lang: Lang,
) -> Vec<AnswerBadge> {
    let passages: Vec<Passage> = sources.iter().map(Passage::new).collect();
    let mut badges: Vec<AnswerBadge> = Vec::new();
    for sentence in sentences(answer) {
        let cited_numbers = citation_numbers(&sentence);
        let cited: Vec<&Passage> = passages
            .iter()
            .filter(|p| cited_numbers.contains(&(p.n as usize)))
            .collect();
        let clean = without_citations(&sentence);
        let sentence_lang = if lang::judgeable(&clean) {
            lang::detect(&clean)
        } else {
            lang
        };
        for number in numbers::mentions(&clean) {
            let in_cited = cited.iter().any(|p| p.has(&number));
            if !in_cited && !passages.iter().any(|p| p.has(&number)) {
                let detail = match lang {
                    Lang::En => format!(
                        "Number not found in your transcripts: {}. Check the quoted lines.",
                        number.raw
                    ),
                    Lang::El => format!(
                        "Ο αριθμός δεν βρέθηκε στις απομαγνητοφωνήσεις σου: {}. Έλεγξε τις γραμμές που παρατίθενται.",
                        number.raw
                    ),
                };
                push_once(&mut badges, "number_not_found", detail, number.raw.clone());
                continue;
            }
            let pool: Vec<&Passage> = if in_cited {
                cited.clone()
            } else {
                passages.iter().collect()
            };
            if let Some((said, passage_says)) =
                wording_change(&clean, &number, &pool, sentence_lang)
            {
                let detail = match lang {
                    Lang::En => format!(
                        "The answer says \"{said}\", but the quoted lines say \"{passage_says}\". Check the wording next to the number."
                    ),
                    Lang::El => format!(
                        "Η απάντηση λέει «{said}», αλλά οι γραμμές που παρατίθενται λένε «{passage_says}». Έλεγξε τη διατύπωση δίπλα στον αριθμό."
                    ),
                };
                push_once(&mut badges, "number_wording", detail, said);
            }
        }
    }
    badges
}

/// A passage's language: its own tag, else what its text looks like.
fn passage_lang(source: &AnswerSource) -> Lang {
    source
        .language
        .as_deref()
        .and_then(Lang::from_code)
        .unwrap_or_else(|| lang::detect(&source.text))
}

/// A cited sentence with at least 6 content words, under a quarter of which appear in the
/// passages it cites (in its own language), is flagged `unsupported`. The 2B model sometimes
/// writes a fluent sentence the passage does not contain and still cites it (answer eval,
/// 24 Dec: an all-caps Greek question about legumes got a sentence about EU law, cited [1]).
pub fn check_support(answer: &str, sources: &[AnswerSource], lang: Lang) -> Vec<AnswerBadge> {
    let mut badges: Vec<AnswerBadge> = Vec::new();
    for sentence in sentences(answer) {
        let numbers = citation_numbers(&sentence);
        let clean = without_citations(&sentence);
        let sentence_lang = if lang::judgeable(&clean) {
            lang::detect(&clean)
        } else {
            lang
        };
        let cited: Vec<&AnswerSource> = sources
            .iter()
            .filter(|s| numbers.contains(&(s.n as usize)) && passage_lang(s) == sentence_lang)
            .collect();
        if cited.is_empty() {
            continue;
        }
        let code = Some(sentence_lang.code());
        let mut wanted = crate::focus::words(&clean, code);
        wanted.sort();
        wanted.dedup();
        if wanted.len() < 6 {
            continue;
        }
        let have: Vec<String> = cited
            .iter()
            .flat_map(|s| crate::focus::words(&source_text(s), code))
            .collect();
        let found = wanted.iter().filter(|w| have.contains(w)).count();
        if found * 4 < wanted.len() {
            let quoted = squash(clean.trim_end().trim_end_matches('.'));
            let detail = match lang {
                Lang::En => format!(
                    "This sentence is not in the passage it cites: \"{quoted}\". Check the quoted lines."
                ),
                Lang::El => format!(
                    "Αυτή η πρόταση δεν υπάρχει στο απόσπασμα που αναφέρει: «{quoted}». Έλεγξε τις γραμμές που παρατίθενται."
                ),
            };
            push_once(&mut badges, "unsupported", detail, quoted);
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
    badges.extend(check_support(answer, sources, expected));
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

    fn lang_src(n: u32, language: &str, text: &str) -> AnswerSource {
        AnswerSource {
            language: Some(language.into()),
            ..src(n, text)
        }
    }

    fn kinds(badges: &[AnswerBadge]) -> Vec<&str> {
        badges.iter().map(|b| b.kind.as_str()).collect()
    }

    #[test]
    fn a_unit_added_next_to_a_number_is_flagged() {
        // Review R3-M6: the native summary wrote "eighteen degrees Celsius".
        let sources = vec![lang_src(
            1,
            "en",
            "Keep the dough at eighteen degrees overnight.",
        )];
        let badges = verify_answer(
            "Keep the dough at eighteen degrees Celsius overnight [1].",
            &sources,
            Lang::En,
        );
        assert_eq!(kinds(&badges), vec!["number_wording"], "{badges:?}");
        assert_eq!(
            badges[0].detail,
            "The answer says \"eighteen degrees Celsius\", but the quoted lines say \"eighteen degrees overnight\". Check the wording next to the number."
        );
        assert_eq!(badges[0].value.as_deref(), Some("eighteen degrees Celsius"));
        for added in [
            "Keep the dough at 18 °C overnight [1].",
            "Keep the dough at 18℃ overnight [1].",
            "Keep the dough at 18 minutes [1].",
        ] {
            let badges = verify_answer(added, &sources, Lang::En);
            assert_eq!(
                kinds(&badges),
                vec!["number_wording"],
                "{added}: {badges:?}"
            );
        }
        // The same wording, digits for words, or no unit at all: nothing to flag.
        for same in [
            "Keep the dough at eighteen degrees [1].",
            "Keep the dough at 18 degrees overnight [1].",
            "The dough stays at 18 [1].",
            "Eighteen degrees is the target [1].",
        ] {
            let badges = verify_answer(same, &sources, Lang::En);
            assert!(badges.is_empty(), "{same}: {badges:?}");
        }
    }

    #[test]
    fn the_badge_quotes_the_passage_past_the_next_number() {
        // Answer eval 24 Dec (en-pr-acr): the passage names the value in a comparison.
        let sources = vec![lang_src(
            1,
            "en",
            "One test compared twelve and fifteen dollars, so we stayed at twelve.",
        )];
        let badges = verify_answer("It is twelve dollars per month [1].", &sources, Lang::En);
        assert_eq!(kinds(&badges), vec!["number_wording"], "{badges:?}");
        assert_eq!(
            badges[0].detail,
            "The answer says \"twelve dollars per month\", but the quoted lines say \"twelve and fifteen dollars\". Check the wording next to the number."
        );
    }

    #[test]
    fn number_words_and_digits_are_the_same_value() {
        let sources = vec![lang_src(
            1,
            "en",
            "Use five hundred grams of flour and three hundred seventy-five grams of water. That is 75% hydration, rested for forty-five minutes.",
        )];
        let ok = verify_answer(
            "Use 500 grams of flour and 375 g of water [1]. It is seventy-five percent hydration, rested 45 minutes [1].",
            &sources,
            Lang::En,
        );
        assert!(ok.is_empty(), "{ok:?}");
        let changed = verify_answer("Use six hundred grams of flour [1].", &sources, Lang::En);
        assert_eq!(kinds(&changed), vec!["number_not_found"]);
        assert_eq!(changed[0].value.as_deref(), Some("six hundred"));
    }

    #[test]
    fn greek_units_and_number_words() {
        let sources = vec![lang_src(
            1,
            "el",
            "Η θερμοκρασία ήταν δεκαοχτώ βαθμούς όλη τη νύχτα.",
        )];
        let ok = verify_answer(
            "Η θερμοκρασία ήταν 18 βαθμούς όλη τη νύχτα [1].",
            &sources,
            Lang::El,
        );
        assert!(ok.is_empty(), "{ok:?}");
        let badges = verify_answer(
            "Η θερμοκρασία ήταν δεκαοκτώ βαθμούς Κελσίου [1].",
            &sources,
            Lang::El,
        );
        assert_eq!(kinds(&badges), vec!["number_wording"], "{badges:?}");
        assert!(badges[0]
            .detail
            .starts_with("Η απάντηση λέει «δεκαοκτώ βαθμούς Κελσίου», αλλά οι γραμμές που παρατίθενται λένε «δεκαοχτώ βαθμούς όλη τη»"));
        // A Greek answer over an English passage: units are not compared across languages,
        // and the value still matches.
        let english = vec![lang_src(1, "en", "It was eighteen degrees all night.")];
        let across = verify_answer(
            "Η θερμοκρασία ήταν 18 βαθμούς Κελσίου όλη τη νύχτα [1].",
            &english,
            Lang::El,
        );
        assert!(across.is_empty(), "{across:?}");
        let percent = vec![lang_src(
            1,
            "el",
            "Τα έσοδα αυξήθηκαν τρία κόμμα πέντε τοις εκατό.",
        )];
        let ok = verify_answer("Τα έσοδα αυξήθηκαν 3,5% [1].", &percent, Lang::El);
        assert!(ok.is_empty(), "{ok:?}");
    }

    #[test]
    fn a_bound_or_sign_added_before_a_number_is_flagged() {
        let sources = vec![
            lang_src(
                1,
                "en",
                "There were 300 buyers. Teams with over 10 people get 15% off.",
            ),
            lang_src(2, "el", "Οι ομάδες με 10 άτομα παίρνουν έκπτωση."),
        ];
        let badges = verify_answer("There were more than 300 buyers [1].", &sources, Lang::En);
        assert_eq!(kinds(&badges), vec!["number_wording"], "{badges:?}");
        assert_eq!(badges[0].value.as_deref(), Some("more than 300"));
        // "more than" for the passage's "over" is the same bound.
        let ok = verify_answer(
            "Teams with more than 10 people get 15% off [1].",
            &sources,
            Lang::En,
        );
        assert!(ok.is_empty(), "{ok:?}");
        let greek = verify_answer(
            "Οι ομάδες με πάνω από 10 άτομα παίρνουν έκπτωση [2].",
            &sources,
            Lang::El,
        );
        assert_eq!(kinds(&greek), vec!["number_wording"], "{greek:?}");
        let sign = verify_answer("It was -300 at the end [1].", &sources, Lang::En);
        assert_eq!(kinds(&sign), vec!["number_wording"], "{sign:?}");
    }

    #[test]
    fn a_cited_sentence_the_passage_does_not_contain_is_flagged() {
        let diet = vec![lang_src(
            1,
            "el",
            "[00:41] Speaker 1: Τέσσερις κουταλιές ελαιόλαδο την ημέρα είναι λογική ποσότητα.\n[00:54] Speaker 1: Τα όσπρια καλό είναι να τρώγονται δύο με τρεις φορές την εβδομάδα.",
        )];
        // Answer eval 24 Dec (el-di-var): fluent, cited, and not in the passage.
        let made_up = verify_answer(
            "Το πρόγραμμα του διαδρόμου είναι ένα μοναδικό και ανεξάρτητο σύστημα που λειτουργεί με βάση την ελεύθερη αγορά και την ευρωπαϊκή νομοθεσία [1].",
            &diet,
            Lang::El,
        );
        assert_eq!(kinds(&made_up), vec!["unsupported"], "{made_up:?}");
        assert!(made_up[0]
            .detail
            .starts_with("Αυτή η πρόταση δεν υπάρχει στο απόσπασμα που αναφέρει: «Το πρόγραμμα"));
        // A paraphrase of the passage, a short sentence, or an answer in another language is
        // not flagged.
        for fine in [
            "Τα όσπρια καλό είναι να μπαίνουν στο τραπέζι δύο με τρεις φορές κάθε εβδομάδα [1].",
            "Αυτό ισχύει [1].",
        ] {
            let badges = verify_answer(fine, &diet, Lang::El);
            assert!(badges.is_empty(), "{fine}: {badges:?}");
        }
        let english = verify_answer(
            "Legumes are best eaten two to three times a week, according to the speaker [1].",
            &diet,
            Lang::En,
        );
        assert!(english.is_empty(), "{english:?}");
        let sources = vec![lang_src(
            1,
            "en",
            "We charge 20 euros per seat for small teams.",
        )];
        let invented = verify_answer(
            "The company plans an office in Berlin and hires twelve engineers next spring [1].",
            &sources,
            Lang::En,
        );
        assert_eq!(
            kinds(&invented),
            vec!["number_not_found", "unsupported"],
            "{invented:?}"
        );
    }

    #[test]
    fn ordinary_words_after_numbers_are_not_units() {
        let sources = vec![lang_src(
            1,
            "en",
            "Speaker 1: The price is 20 euros a seat for small teams. Buyers were 300.",
        )];
        for answer in [
            "Speaker 1 says the price is 20 euros per seat [1].",
            "There were 300 buyers in total [1].",
            "The price is €20 per seat [1].",
            "Speaker 1 explained it [1].",
        ] {
            let badges = verify_answer(answer, &sources, Lang::En);
            assert!(badges.is_empty(), "{answer}: {badges:?}");
        }
    }
}
