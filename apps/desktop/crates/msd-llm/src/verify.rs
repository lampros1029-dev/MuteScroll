//! Deterministic answer checks (ULTRAPLAN §4.7). They add badges and never rewrite the answer
//! (a source number that names the wrong passage is corrected before them, see [`crate::cite`]).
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

use std::collections::HashSet;

use msd_types::api::{AnswerBadge, AnswerSource};
use msd_types::texts::{fill, texts};

use crate::lang::{self, Lang};
use crate::numbers::{self, number_forms, Mention, Qualifier};
use crate::prompt::{refusal, source_header};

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

pub(crate) struct CitationGroup {
    pub start: usize,
    pub end: usize,
    pub numbers: Vec<usize>,
}

pub(crate) fn citation_groups(text: &str) -> Vec<CitationGroup> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        match citation_group_at(text, i) {
            Some(group) => {
                i = group.end;
                out.push(group);
            }
            None => i += 1,
        }
    }
    out
}

/// The citation group that starts at byte `i`.
pub(crate) fn citation_group_at(text: &str, i: usize) -> Option<CitationGroup> {
    let bytes = text.as_bytes();
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    let mut j = i + 1;
    let mut numbers = Vec::new();
    let mut current = String::new();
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
            return (!numbers.is_empty()).then_some(CitationGroup {
                start: i,
                end: j + 1,
                numbers,
            });
        } else {
            return None;
        }
        j += 1;
    }
    None
}

/// Text with every citation group removed (so `[2]` is never read as a number).
pub(crate) fn without_citations(text: &str) -> String {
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
            let detail = fill(texts(lang).check_missing_source, &[("n", &n.to_string())]);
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

/// How far away the unit may stand that a number leaves out (bytes).
const NEAR_BYTES: usize = 60;

/// One passage, read once for every sentence of the answer.
struct Passage {
    n: u32,
    lang: Lang,
    text: String,
    mentions: Vec<Mention>,
    /// What stands around each mention: a long answer asks for it again and again.
    wording: Vec<Wording>,
}

struct Wording {
    /// Stems next to the number, and the units near it that it leaves out.
    around: Vec<String>,
    bound: Option<Qualifier>,
}

impl Passage {
    fn new(source: &AnswerSource) -> Self {
        let text = without_citations(&source_text(source));
        let lang = passage_lang(source);
        let mentions = numbers::mentions_in(&text, Some(lang));
        let wording = mentions.iter().enumerate().map(|(i, mention)| {
            let mut around = numbers::context_stems(mention);
            around.extend(units_left_out(&mentions, i));
            Wording {
                around,
                bound: numbers::qualifier(mention, true).map(|q| q.0),
            }
        });
        Self {
            n: source.n,
            lang,
            wording: wording.collect(),
            mentions,
            text,
        }
    }

    /// "Speaker 2" is a label: it does not make "two hours" a number of this passage, and a
    /// "Speaker 2" of the answer needs the label.
    fn has(&self, number: &Mention) -> bool {
        self.mentions
            .iter()
            .any(|m| m.shares_value(number) && m.same_use(number))
    }
}

/// Units near the mention at `i` that it leaves out: "80 Kilometer, bei Frost nur 55",
/// "two to three hours".
fn units_left_out(mentions: &[Mention], i: usize) -> Vec<String> {
    let at = &mentions[i];
    if !numbers::units_next_to(at).0.is_empty() {
        return Vec::new();
    }
    let before = i.checked_sub(1).and_then(|k| mentions.get(k));
    let before = before.filter(|m| at.start.saturating_sub(m.end) <= NEAR_BYTES);
    let after = mentions.get(i + 1);
    let after = after.filter(|m| m.start.saturating_sub(at.end) <= NEAR_BYTES);
    let near = before.into_iter().chain(after);
    near.flat_map(|m| numbers::units_next_to(m).0).collect()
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
    // The number may come from a passage in another language, whose wording is not compared.
    if pool.iter().any(|p| p.lang != lang && p.has(number)) {
        return None;
    }
    let mut best: Option<(usize, &Passage, &Mention)> = None;
    for passage in pool.iter().filter(|p| p.lang == lang) {
        for (other, wording) in passage.mentions.iter().zip(&passage.wording) {
            if !other.shares_value(number) || other.names_a_speaker() {
                continue;
            }
            let mut missing = units.iter().filter(|u| !wording.around.contains(u)).count();
            if added.is_some_and(|(kind, _)| wording.bound != Some(kind)) {
                missing += 1;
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

/// The numbers the passages write with a space ("1 200"), each once.
fn spaced_numbers(passages: &[Passage]) -> Vec<&str> {
    let mut seen = HashSet::new();
    let grouped = passages.iter().flat_map(|p| &p.mentions);
    grouped
        .filter(|m| !m.words && m.raw.contains(' '))
        .map(|m| m.raw.as_str())
        .filter(|raw| seen.insert(*raw))
        .collect()
}

/// A German answer that copies "1 200" from a French passage means 1200, not 1 and 200: only
/// French groups its digits with a plain space, so the copy gets the narrow one here.
fn with_narrow_spaces(spaced: &[&str], mut sentence: String) -> String {
    for raw in spaced {
        if sentence.contains(raw) {
            sentence = sentence.replace(raw, &raw.replace(' ', "\u{202f}"));
        }
    }
    sentence
}

/// Every number in the answer must appear in the sources its sentence cites, else in some
/// source; a unit or bound next to it must be next to it there too.
pub fn check_numbers_against(
    answer: &str,
    sources: &[AnswerSource],
    lang: Lang,
) -> Vec<AnswerBadge> {
    let passages: Vec<Passage> = sources.iter().map(Passage::new).collect();
    let spaced = spaced_numbers(&passages);
    let mut badges: Vec<AnswerBadge> = Vec::new();
    for sentence in sentences(answer) {
        let cited_numbers = citation_numbers(&sentence);
        let cited: Vec<&Passage> = passages
            .iter()
            .filter(|p| cited_numbers.contains(&(p.n as usize)))
            .collect();
        let clean = with_narrow_spaces(&spaced, without_citations(&sentence));
        let sentence_lang = answer_language(&clean, lang);
        for number in numbers::mentions_in(&clean, Some(sentence_lang)) {
            let in_cited = cited.iter().any(|p| p.has(&number));
            if !in_cited && !passages.iter().any(|p| p.has(&number)) {
                let detail = fill(texts(lang).check_number, &[("number", &number.raw)]);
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
                let detail = fill(
                    texts(lang).check_number_wording,
                    &[("said", &said), ("quoted", &passage_says)],
                );
                push_once(&mut badges, "number_wording", detail, said);
            }
        }
    }
    badges
}

/// A passage's language: its own tag, else what its text looks like.
pub(crate) fn passage_lang(source: &AnswerSource) -> Lang {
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
        let sentence_lang = answer_language(&clean, lang);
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
            let detail = fill(texts(lang).check_sentence, &[("quoted", &quoted)]);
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

/// True when the model answered with the refusal string, in any language of the app.
pub fn is_refusal(answer: &str) -> bool {
    let folded = fold(answer);
    let folded = folded.trim().trim_matches(['"', '«', '»', ' ']);
    Lang::ALL.into_iter().any(|lang| {
        let r = fold(refusal(lang));
        folded == r || (folded.starts_with(&r) && folded.len() < r.len() + 40)
    })
}

/// Language a text of the answer is in: what its words say, else the language it was asked for.
/// Without a Greek letter a text is never Greek, whatever was asked for.
pub(crate) fn answer_language(text: &str, expected: Lang) -> Lang {
    if !lang::judgeable(text) {
        return expected;
    }
    lang::detect_known(text).unwrap_or(match expected {
        Lang::El => Lang::En,
        other => other,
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
        let detail = texts(expected).check_unsupported;
        badges.push(badge("unsupported", detail.into(), None));
    }
    if lang::judgeable(&without_citations(answer)) {
        let got = answer_language(&without_citations(answer), expected);
        if got != expected {
            let detail = texts(expected).check_language;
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
    fn a_unit_that_the_passage_says_once_belongs_to_both_numbers() {
        let german = AnswerSource {
            language: Some("de".into()),
            ..src(
                1,
                "Der Akku reicht im Sommer für 80 Kilometer, bei Frost nur noch für 55.",
            )
        };
        let answer = "Bei Frost reicht der Akku für 55 Kilometer [1].";
        let badges = check_numbers_against(answer, std::slice::from_ref(&german), Lang::De);
        assert!(badges.is_empty(), "{badges:?}");
        let hours = src(1, "Editing takes two to three hours.");
        assert!(check_numbers_against(
            "It takes two hours [1].",
            std::slice::from_ref(&hours),
            Lang::En
        )
        .is_empty());
        let wrong = check_numbers_against("It takes two weeks [1].", &[hours], Lang::En);
        assert_eq!(wrong.len(), 1, "{wrong:?}");
    }

    #[test]
    fn a_speaker_label_is_not_a_number_of_the_passage() {
        let talk = AnswerSource {
            speakers: vec!["Speaker 2".into()],
            ..src(1, "Speaker 2: I count three hours for one episode.")
        };
        let read =
            |answer: &str| check_numbers_against(answer, std::slice::from_ref(&talk), Lang::En);
        let invented = read("It takes two hours at the start [1].");
        assert_eq!(invented.len(), 1);
        assert_eq!(invented[0].kind, "number_not_found");
        assert!(read("Speaker 2 counts three hours [1].").is_empty());
        assert_eq!(read("Speaker 3 counts three hours [1].").len(), 1);
    }

    #[test]
    fn speakers_named_together_are_speakers_in_every_language() {
        let talk = |lang: Lang| AnswerSource {
            speakers: vec!["Speaker 1".into(), "Speaker 2".into()],
            language: Some(lang.code().into()),
            ..src(1, "Speaker 1: 20 %.\nSpeaker 2: 20 %.")
        };
        let read = |lang: Lang, said: &str| {
            let badges = check_numbers_against(&format!("{said} [1]."), &[talk(lang)], lang);
            let values = badges.into_iter().filter_map(|b| b.value);
            values.collect::<Vec<_>>()
        };
        // (language, sentences about speakers of the passage, one with a speaker it does not have)
        let cases: [(Lang, &[&str], &str); 6] = [
            (
                Lang::En,
                &[
                    "Speakers 1 and 2 agree that the price should rise",
                    "The price should rise, say speakers one and two",
                    "That is what they want (Speaker 1, 2)",
                    "Speaker 1 & 2 agree that the price should rise",
                ],
                "Speakers 1 and 3 agree that the price should rise",
            ),
            (
                Lang::El,
                &[
                    "Οι ομιλητές 1 και 2 συμφωνούν ότι η τιμή πρέπει να ανέβει",
                    "Αυτή είναι η άποψη των ομιλητών 1, 2",
                ],
                "Οι ομιλητές 1 και 3 συμφωνούν ότι η τιμή πρέπει να ανέβει",
            ),
            (
                Lang::Es,
                &[
                    "Los hablantes 1 y 2 creen que el precio debe subir",
                    "Según el Interlocutor 1 y la Participante 2, el precio debe subir",
                ],
                "Los hablantes 1 y 3 creen que el precio debe subir",
            ),
            (
                Lang::De,
                &[
                    "Die Sprecher 1 und 2 meinen, dass der Preis steigen soll",
                    "Das ist die Meinung der Sprecherinnen 1, 2",
                ],
                "Die Sprecher 1 und 3 meinen, dass der Preis steigen soll",
            ),
            (
                Lang::Fr,
                &[
                    "Les locuteurs 1 et 2 pensent que le prix doit monter",
                    "Selon l'orateur 2, le prix doit monter",
                ],
                "Les locuteurs 1 et 3 pensent que le prix doit monter",
            ),
            (
                Lang::Pt,
                &[
                    "Os falantes 1 e 2 acham que o preço deve subir",
                    "Na opinião dos participantes 1, 2 e do orador 1, o preço deve subir",
                ],
                "Os falantes 1 e 3 acham que o preço deve subir",
            ),
        ];
        for (lang, right, wrong) in cases {
            for said in right {
                assert!(
                    read(lang, said).is_empty(),
                    "{said}: {:?}",
                    read(lang, said)
                );
            }
            assert_eq!(read(lang, wrong), ["3"], "{wrong}");
        }
    }

    #[test]
    fn a_number_after_a_speaker_can_still_count_something() {
        let talk = AnswerSource {
            speakers: vec!["Speaker 1".into(), "Speaker 2".into()],
            ..src(
                1,
                "Speaker 1: I met 20 people in five hours.\nSpeaker 2: Three topics came up.",
            )
        };
        let read = |answer: &str| {
            let badges = check_numbers_against(answer, std::slice::from_ref(&talk), Lang::En);
            badges
                .into_iter()
                .filter_map(|b| b.value)
                .collect::<Vec<_>>()
        };
        for right in [
            "Speaker 1 and 20 people met [1].",
            "According to Speaker 1, 5 hours were enough [1].",
            "Between speakers 1 and 2, 3 topics came up [1].",
            "Of the speakers 20 agreed [1].",
        ] {
            assert!(read(right).is_empty(), "{right}: {:?}", read(right));
        }
        // "2" is only the number of a speaker in this passage.
        assert_eq!(
            read("According to Speaker 1, 2 hours were enough [1]."),
            ["2"]
        );
        assert_eq!(read("Speaker 1 and 30 people met [1]."), ["30"]);
    }

    /// The values of the badges for `said`, about a passage in which Speaker 1 and 2 speak.
    fn flagged(lang: Lang, passage: &str, said: &str) -> Vec<String> {
        let talk = AnswerSource {
            speakers: vec!["Speaker 1".into(), "Speaker 2".into()],
            language: Some(lang.code().into()),
            ..src(1, passage)
        };
        let badges = check_numbers_against(&format!("{said} [1]."), &[talk], lang);
        badges.into_iter().filter_map(|b| b.value).collect()
    }

    #[test]
    fn what_each_speaker_got_is_a_number_like_any_other() {
        for (lang, one, other) in [
            (
                Lang::Es,
                "Le dimos a cada participante 20 euros",
                "Dieron 20 euros a cada participante",
            ),
            (
                Lang::Es,
                "Hicimos a cada interlocutor 3 preguntas",
                "Hicieron 3 preguntas a cada interlocutor",
            ),
            (
                Lang::Pt,
                "Demos a cada participante 20 euros",
                "Deram 20 euros a cada participante",
            ),
            (
                Lang::Fr,
                "On a donné à chaque orateur 10 minutes",
                "Il y avait 10 minutes pour chaque orateur",
            ),
            (
                Lang::En,
                "We gave each speaker 10 minutes",
                "There were 10 minutes for each speaker",
            ),
            (
                Lang::De,
                "Wir gaben jedem Sprecher 10 Minuten",
                "Es gab 10 Minuten für jeden Sprecher",
            ),
            (
                Lang::El,
                "Δώσαμε σε κάθε ομιλητή 10 λεπτά",
                "Υπήρχαν 10 λεπτά για κάθε ομιλητή",
            ),
        ] {
            for (passage, said) in [(one, other), (other, one)] {
                let passage = format!("Speaker 2: {passage}.");
                assert!(
                    flagged(lang, &passage, said).is_empty(),
                    "{passage} / {said}"
                );
            }
        }
        // The label "Speaker 2" does not make it two euros.
        for said in [
            "Le dieron a cada participante 2 euros",
            "Dieron 2 euros a cada participante",
        ] {
            let passage = "Speaker 2: Le dimos a cada participante 20 euros.";
            assert_eq!(flagged(Lang::Es, passage, said), ["2"], "{said}");
        }
    }

    #[test]
    fn a_number_after_a_speaker_and_a_comma_is_read_by_what_follows_it() {
        // (language, a wrong number of people, the right numbers with the verb left out)
        for (lang, wrong, right) in [
            (
                Lang::En,
                "According to Speaker 1, 2 people came",
                "Speaker 1 sold 40 units and Speaker 2, 25",
            ),
            (
                Lang::El,
                "Σύμφωνα με τον Ομιλητή 1, 2 άτομα ήρθαν",
                "Ο Ομιλητής 1 πούλησε 40 τεμάχια και ο Ομιλητής 2, 25",
            ),
            (
                Lang::Es,
                "Según el Hablante 1, 2 personas vinieron",
                "El Hablante 1 vendió 40 unidades y el Hablante 2, 25",
            ),
            (
                Lang::De,
                "So war es laut Sprecher 1, 2 Leute kamen",
                "Sprecher 1 verkaufte 40 Stück und Sprecher 2 25",
            ),
            (
                Lang::Fr,
                "Selon le Locuteur 1, 2 personnes sont venues",
                "Le Locuteur 1 a vendu 40 unités et le Locuteur 2, 25",
            ),
            (
                Lang::Pt,
                "Segundo o Falante 1, 2 pessoas vieram",
                "O Falante 1 vendeu 40 unidades e o Falante 2, 25",
            ),
        ] {
            let passage = "Speaker 1: 40, 5.\nSpeaker 2: 25.";
            assert_eq!(flagged(lang, passage, wrong), ["2"], "{wrong}");
            assert!(flagged(lang, passage, right).is_empty(), "{right}");
            let changed = right.replace("25", "35");
            assert_eq!(flagged(lang, passage, &changed), ["35"], "{changed}");
        }
        let passage = "Speaker 1: Five people came.\nSpeaker 2: Really?";
        let said = "According to Speaker 1, 5 people came";
        assert!(flagged(Lang::En, passage, said).is_empty());
        // "seconds" is no unit here.
        assert!(flagged(Lang::En, passage, "Speaker 2 seconds that").is_empty());
    }

    #[test]
    fn a_number_from_a_passage_in_another_language_is_not_judged_by_its_words() {
        let french = AnswerSource {
            language: Some("fr".into()),
            ..src(1, "Une ruche donne entre quinze et vingt kilos par an.")
        };
        let english = src(2, "Let it rest for twenty minutes with the lid on.");
        let answer = "One hive gives between fifteen and twenty kilograms.";
        let badges = check_numbers_against(answer, &[french, english], Lang::En);
        assert!(badges.is_empty(), "{badges:?}");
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
    fn a_number_copied_with_the_spaces_of_a_french_passage_is_one_number() {
        let mut french = src(1, "[01:13] Speaker 2: Environ 1 200 par épisode.");
        french.language = Some("fr".into());
        let said = |n: &str| format!("Eine Folge wird von etwa {n} Personen gehört [1].");
        let check = |n: &str| {
            let badges = check_numbers_against(&said(n), std::slice::from_ref(&french), Lang::De);
            badges.into_iter().map(|b| b.kind).collect::<Vec<_>>()
        };
        assert!(check("1 200").is_empty(), "{:?}", check("1 200"));
        assert!(check("1.200").is_empty());
        assert_eq!(check("1.300"), ["number_not_found"]);
        assert!(!check("1 300").is_empty());
    }

    #[test]
    fn a_long_answer_over_a_crafted_passage_is_checked_in_time() {
        let badges = crate::numbers::in_time(|| {
            let same = [lang_src(1, "en", &"20 cats ".repeat(5_000))];
            let units = check_numbers_against(&"20 euros ".repeat(1_200), &same, Lang::En);
            let spaced = [lang_src(1, "fr", &"1 200, ".repeat(5_000))];
            let sentences = check_numbers_against(&"Oui. ".repeat(10_000), &spaced, Lang::Fr);
            (units.len(), sentences.len())
        });
        assert_eq!(badges, (1, 0));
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
        assert!(verify_answer(refusal(Lang::En), &sources, Lang::En).is_empty());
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
    fn numbers_are_checked_in_the_other_languages() {
        // (language, passage, a right answer, an answer with another number, with an added bound)
        let cases = [
            (
                Lang::Es,
                "es",
                "El horno va a dieciocho grados y el plan cuesta veinte euros al mes.",
                "El plan cuesta 20 euros al mes [1].",
                "El plan cuesta 25 euros al mes [1].",
                "El plan cuesta más de 20 euros al mes [1].",
            ),
            (
                Lang::De,
                "de",
                "Der Ofen steht auf achtzehn Grad, und der Tarif kostet zwanzig Euro im Monat.",
                "Der Tarif kostet 20 Euro im Monat [1].",
                "Der Tarif kostet 25 Euro im Monat [1].",
                "Der Tarif kostet mehr als 20 Euro im Monat [1].",
            ),
            (
                Lang::Fr,
                "fr",
                "Le four est à dix-huit degrés et l'abonnement coûte vingt euros par mois.",
                "L'abonnement coûte 20 euros par mois [1].",
                "L'abonnement coûte 25 euros par mois [1].",
                "L'abonnement coûte plus de 20 euros par mois [1].",
            ),
            (
                Lang::Pt,
                "pt",
                "O forno fica a dezoito graus e o plano custa vinte euros por mês.",
                "O plano custa 20 euros por mês [1].",
                "O plano custa 25 euros por mês [1].",
                "O plano custa mais de 20 euros por mês [1].",
            ),
        ];
        for (lang, code, passage, right, wrong, bound) in cases {
            let sources = vec![lang_src(1, code, passage)];
            let ok = verify_answer(right, &sources, lang);
            assert!(ok.is_empty(), "{right}: {ok:?}");
            let badges = verify_answer(wrong, &sources, lang);
            assert_eq!(kinds(&badges), vec!["number_not_found"], "{wrong}");
            let badges = verify_answer(bound, &sources, lang);
            assert_eq!(badges.len(), 1, "{bound}: {badges:?}");
        }
    }

    #[test]
    fn an_answer_in_a_neighbouring_language_is_flagged_and_a_short_one_is_not() {
        let sources = vec![lang_src(1, "es", "El plan cuesta veinte euros al mes.")];
        let badges = verify_answer("O plano custa 20 euros por mês [1].", &sources, Lang::Es);
        assert!(kinds(&badges).contains(&"language_mismatch"), "{badges:?}");
        let ok = verify_answer("20 euros al mes [1].", &sources, Lang::Es);
        assert!(!kinds(&ok).contains(&"language_mismatch"), "{ok:?}");
        for lang in Lang::ALL {
            assert!(is_refusal(refusal(lang)), "{lang:?}");
            let own = verify_answer(refusal(lang), &sources, lang);
            assert!(own.is_empty(), "{lang:?}: {own:?}");
        }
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
