//! Language of a transcript, a question or an answer.
//!
//! Greek is known by its letters. The languages that share the Latin alphabet are told apart by
//! their function words and accents: each word counts for the languages that use it, less when
//! several do (`de` is Spanish, French, Portuguese and Dutch; `cuánto` is only Spanish). A text
//! without such words ("OKR 2026") has no language of its own: [`detect_latin`] says `None` and
//! the caller uses the language of the library or of the app.

use std::collections::HashMap;
use std::sync::OnceLock;

use unicode_normalization::char::canonical_combining_class;
use unicode_normalization::UnicodeNormalization;

use crate::noise::STOPWORDS_EN;
use crate::words;

/// Words read from a long text: enough to be sure, whatever its length.
const MAX_WORDS: usize = 3_000;
/// The evidence a text needs: one word that only this language has, or two it shares.
const MIN_SCORE: f64 = 0.94;
/// The winner must have this much more than the next language.
const MIN_LEAD: f64 = 1.15;
/// The weight of a word that English has too ([`words::ALSO_ENGLISH`]): `car` in "car insurance"
/// is no French word. English gets the rest.
const ALSO_ENGLISH_WEIGHT: f64 = 0.65;
/// In a longer text at least this share of the words must speak for the language, or it is one
/// this list does not know.
const MIN_SHARE: f64 = 0.10;
const LONG_TEXT: usize = 40;

/// Languages in the vote, in a fixed order.
const VOTERS: [&str; 7] = ["en", "es", "de", "fr", "pt", "it", "nl"];

type Votes = [f64; VOTERS.len()];

fn lexicon() -> &'static HashMap<&'static str, Votes> {
    static LEXICON: OnceLock<HashMap<&'static str, Votes>> = OnceLock::new();
    LEXICON.get_or_init(|| {
        let lists: [&[&[&'static str]]; VOTERS.len()] = [
            &[
                STOPWORDS_EN,
                &[
                    "say", "said", "says", "don't", "it's", "that's", "per", "via",
                ],
            ],
            &[words::STOPWORDS_ES, words::ASKED_ES],
            &[words::STOPWORDS_DE, words::ASKED_DE],
            &[words::STOPWORDS_FR, words::ASKED_FR],
            &[words::STOPWORDS_PT, words::ASKED_PT],
            &[words::ONLY_IT],
            &[words::ONLY_NL],
        ];
        let mut out: HashMap<&'static str, Votes> = HashMap::new();
        for (voter, lists) in lists.iter().enumerate() {
            for word in lists.iter().copied().flatten() {
                out.entry(word).or_default()[voter] = 1.0;
            }
        }
        for (word, votes) in out.iter_mut() {
            let shared: f64 = votes.iter().sum();
            let weight = if words::ALSO_ENGLISH.contains(word) {
                ALSO_ENGLISH_WEIGHT
            } else {
                1.0
            };
            for vote in votes.iter_mut() {
                *vote *= weight / shared;
            }
            votes[0] += 1.0 - weight;
        }
        out
    })
}

/// Letters that stand for a whole word before an apostrophe only: `l'équipe`, `d'abord`. Alone
/// ("vitamin c") they say nothing.
const ELIDED: &str = "cdjlmnst";

/// What follows an apostrophe in English: `company's`, `didn't`, `they're`.
fn english_ending(before: &str, after: &str) -> f64 {
    if before.chars().count() < 2 {
        return 0.0;
    }
    match after {
        "t" | "re" | "ll" | "ve" => 1.0,
        // German has "geht's" too.
        "s" | "d" | "m" => 0.5,
        _ => 0.0,
    }
}

/// Words with their accents settle what the folded word leaves open (`está`, `für`, `où`).
fn marked() -> &'static HashMap<&'static str, Votes> {
    static MARKED: OnceLock<HashMap<&'static str, Votes>> = OnceLock::new();
    MARKED.get_or_init(|| {
        let lists: [&[&'static str]; VOTERS.len()] = [
            &[],
            words::MARKED_ES,
            words::MARKED_DE,
            words::MARKED_FR,
            words::MARKED_PT,
            &["è", "più", "perché", "già", "così"],
            &[],
        ];
        let mut out: HashMap<&'static str, Votes> = HashMap::new();
        for (voter, list) in lists.iter().enumerate() {
            for word in *list {
                out.entry(word).or_default()[voter] = 1.0;
            }
        }
        for votes in out.values_mut() {
            let shared: f64 = votes.iter().sum();
            for vote in votes.iter_mut() {
                *vote /= shared;
            }
        }
        out
    })
}

/// Letters that belong to few languages: `¿ñ` Spanish, `ß` German, `ãõ` Portuguese, `œ` French.
fn letter_votes(ch: char) -> Option<(usize, f64)> {
    Some(match ch {
        '¿' | '¡' => (1, 1.0),
        'ñ' => (1, 0.6),
        'ß' => (2, 1.0),
        'ä' | 'ö' | 'ü' => (2, 0.3),
        'œ' | 'ù' => (3, 0.6),
        'è' | 'ê' | 'û' | 'î' => (3, 0.2),
        'ã' | 'õ' => (4, 0.6),
        'ç' => (4, 0.2),
        _ => return None,
    })
}

/// Past tenses that only one language ends this way: `subiram` is Portuguese, `subieron` Spanish.
fn ending_vote(word: &str) -> Option<(usize, f64)> {
    if word.len() < 6 {
        return None;
    }
    if ["aram", "eram", "iram"]
        .iter()
        .any(|end| word.ends_with(end))
    {
        Some((4, 0.5))
    } else if ["aron", "ieron"].iter().any(|end| word.ends_with(end)) {
        Some((1, 0.5))
    } else {
        None
    }
}

fn fold(word: &str) -> String {
    word.nfd()
        .filter(|ch| canonical_combining_class(*ch) == 0)
        .collect::<String>()
        .replace('ß', "ss")
}

/// Words of a text, without the capitalised ones in the middle of a sentence: those are names
/// (or German nouns), and "São Paulo" does not make an English question Portuguese. Nor does an
/// acronym say anything ("AI" is not the French "ai"), unless the whole text is in capitals.
fn plain_words(text: &str) -> impl Iterator<Item = String> + '_ {
    let shouted = !text.chars().any(char::is_lowercase);
    let mut starts = true;
    let mut rest = text;
    std::iter::from_fn(move || loop {
        let begin = rest.find(char::is_alphabetic)?;
        starts = starts || rest[..begin].contains(['.', '!', '?', '¿', '¡', ':', '\n', '"', '«']);
        let tail = &rest[begin..];
        let end = tail
            .find(|ch: char| !(ch.is_alphabetic() || matches!(ch, '\'' | '\u{2019}' | '\u{02bc}')))
            .unwrap_or(tail.len());
        let word = &tail[..end];
        rest = &tail[end..];
        let name = !starts
            && word.starts_with(char::is_uppercase)
            && word.chars().skip(1).any(char::is_lowercase);
        let acronym = !shouted && word.chars().count() > 1 && !word.contains(char::is_lowercase);
        starts = false;
        if !name && !acronym {
            return Some(word.to_lowercase().replace(['\u{2019}', '\u{02bc}'], "'"));
        }
    })
}

/// What the words of a text say about its language.
struct Tally {
    score: Votes,
    /// The part of `score` from words that English does not have.
    own: Votes,
    words: usize,
}

fn tally(text: &str) -> Tally {
    let mut score = Votes::default();
    // Letters support a verdict; "Müller" alone does not make one.
    let mut letters = Votes::default();
    let mut own = Votes::default();
    let mut count = 0usize;
    let mut vote = |votes: &Votes, word: &str| {
        for (total, vote) in score.iter_mut().zip(votes) {
            *total += vote;
        }
        if !words::ALSO_ENGLISH.contains(&word) {
            for (total, vote) in own.iter_mut().zip(votes) {
                *total += vote;
            }
        }
    };
    for ch in text.chars().filter(|ch| matches!(ch, '¿' | '¡')).take(1) {
        if let Some((voter, weight)) = letter_votes(ch) {
            letters[voter] += weight;
        }
    }
    for word in plain_words(text).take(MAX_WORDS) {
        count += 1;
        let signs = word.chars().filter_map(letter_votes);
        for (voter, weight) in signs.chain(ending_vote(&word)) {
            letters[voter] = (letters[voter] + weight).min(1.0);
        }
        if word.len() > 1 {
            if let Some(votes) = lexicon().get(word.as_str()) {
                // "don't", "it's"
                vote(votes, &word);
                continue;
            }
        }
        // "l'équipe" is two words; so is "qu'on".
        let mut parts = word.split('\'').filter(|part| !part.is_empty()).peekable();
        let mut before = "";
        while let Some(part) = parts.next() {
            let english = english_ending(before, part);
            before = part;
            if english > 0.0 {
                let mut votes = Votes::default();
                votes[0] = english;
                vote(&votes, "");
                continue;
            }
            if ELIDED.contains(part) && part.len() == 1 && parts.peek().is_none() {
                continue;
            }
            if let Some(votes) = marked().get(part) {
                vote(votes, "");
            } else {
                let folded = fold(part);
                if let Some(votes) = lexicon().get(folded.as_str()) {
                    vote(votes, &folded);
                }
            }
        }
    }
    for ((total, own), support) in score.iter_mut().zip(&mut own).zip(letters) {
        *total += support;
        *own += support;
    }
    Tally {
        score,
        own,
        words: count,
    }
}

/// Language of a text in the Latin alphabet: `en`, `es`, `de`, `fr`, `pt`, `it` or `nl`, or
/// `None` when its words do not tell.
pub fn detect_latin(text: &str) -> Option<&'static str> {
    let Tally { score, own, words } = tally(text);
    let mut order: Vec<usize> = (0..VOTERS.len()).collect();
    order.sort_by(|a, b| score[*b].total_cmp(&score[*a]));
    let (best, next) = (score[order[0]], score[order[1]]);
    let known = words < LONG_TEXT || best / words as f64 >= MIN_SHARE;
    let certain = order[0] == 0 || own[order[0]] > 0.0;
    (best >= MIN_SCORE && best >= next * MIN_LEAD && known && certain).then(|| VOTERS[order[0]])
}

/// True when a text that does not settle its language can well be in `language`: some of its
/// words are, more than in English and no fewer than in any other language. "budget de départ"
/// leans to French, Spanish and Portuguese alike.
pub fn leans_to(text: &str, language: &str) -> bool {
    let own = tally(text).own;
    VOTERS
        .iter()
        .position(|voter| *voter == language)
        .is_some_and(|at| own[at] > own[0] && own.iter().all(|other| own[at] >= *other))
}

/// Language of a question: Greek by its letters, the others by their words, `None` when they do
/// not tell.
pub fn detect_question(text: &str) -> Option<&'static str> {
    if greek_letter_ratio(text) > 0.30 {
        return Some("el");
    }
    detect_latin(text)
}

/// ISO 639-1 language of a transcript: the export's own `language`, else Greek letters, else the
/// words, else English.
pub fn detect_language(export_language: Option<&str>, text: &str) -> String {
    if let Some(code) = export_language {
        let trimmed = code.trim().to_ascii_lowercase();
        if trimmed.len() >= 2 {
            return trimmed.chars().take(2).collect();
        }
    }
    if greek_letter_ratio(text) > 0.30 {
        return "el".to_string();
    }
    detect_latin(text).unwrap_or("en").to_string()
}

/// The language of a talk that this or an older version stored. Version 0.1.0 knew English and
/// Greek only and called every other talk English, so `en` is checked against the words again.
pub fn language_of_stored(stored: Option<&str>, text: &str) -> String {
    match stored {
        Some(code) if code != "en" => code.to_string(),
        _ => detect_language(None, text),
    }
}

pub fn greek_letter_ratio(text: &str) -> f64 {
    let mut letters = 0usize;
    let mut greek = 0usize;
    for ch in text.chars() {
        if ch.is_alphabetic() {
            letters += 1;
            if is_greek_letter(ch) {
                greek += 1;
            }
        }
    }
    if letters == 0 {
        0.0
    } else {
        greek as f64 / letters as f64
    }
}

pub fn is_greek_letter(ch: char) -> bool {
    matches!(ch, '\u{0370}'..='\u{03FF}' | '\u{1F00}'..='\u{1FFF}')
}

pub fn is_greek_script_token(token: &str) -> bool {
    let mut letters = 0usize;
    let mut greek = 0usize;
    for ch in token.chars() {
        if ch.is_alphabetic() {
            letters += 1;
            if is_greek_letter(ch) {
                greek += 1;
            }
        }
    }
    letters > 0 && greek * 2 >= letters
}
