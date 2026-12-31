//! Numbers written as digits or as words, with the words around them, for the number checks in
//! [`crate::verify`] (ULTRAPLAN §4.7, review R3-M6). The words here are English and Greek; the
//! other languages of the app are in [`crate::number_words`].
//!
//! - `eighteen`, `18` and `δεκαοκτώ` are one value. `three hundred seventy-five`, `εκατόν
//!   είκοσι`, `2.5 million` and `δύο χιλιάδες` are composed. A lone `one`, `ένα` or `μία` is an
//!   article or a pronoun, not a number.
//! - Each number keeps the words right after it (units such as `degrees`, `%`, `°C`, `ευρώ`)
//!   and right before it (`more than`, `minus`, `πάνω από`), so the verifier can flag an answer
//!   that adds a unit or a qualifier the passage does not have ("eighteen degrees Celsius" when
//!   the passage says "eighteen degrees").

use std::sync::OnceLock;

use msd_normalize::noise::is_stopword;
use msd_normalize::{normalize_text, stem_token};

use crate::lang::Lang;
use crate::number_words;

pub(crate) fn trim_int(int: &str) -> String {
    let trimmed = int.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.into()
    }
}

pub(crate) fn decimal(int: &str, frac: &str) -> String {
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() {
        trim_int(int)
    } else {
        format!("{}.{}", trim_int(int), frac)
    }
}

/// The values a digit sequence can stand for: `3,5` ≡ `3.5`, `1.000` ≡ `1,000` ≡ `1000` (a
/// three-digit group may also be a decimal), `12:34` is the time `t12:34`.
pub(crate) fn number_forms(body: &str) -> Vec<String> {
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

/// `form` times 10^`zeros` (`2.5` × 10^6 → `2500000`). Times are never scaled.
fn scaled(form: &str, zeros: usize) -> Option<String> {
    if form.starts_with('t') {
        return None;
    }
    let (int, frac) = form.split_once('.').unwrap_or((form, ""));
    if frac.len() <= zeros {
        let digits = format!("{int}{frac}{}", "0".repeat(zeros - frac.len()));
        Some(trim_int(&digits))
    } else {
        Some(decimal(&format!("{int}{}", &frac[..zeros]), &frac[zeros..]))
    }
}

/// Lowercase, accents dropped, final sigma folded (as the index does).
fn fold_word(word: &str) -> String {
    normalize_text(word, None)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("")
}

#[derive(Debug, Clone, PartialEq)]
enum Lex {
    /// A folded word, or a unit sign (`%`, `°`, `°c`, `°f`, `€`, `$`, `£`).
    Word(String),
    /// Digits with `.`, `,` or `:` between them; `percent` when `%` follows at once.
    Digits {
        body: String,
        percent: bool,
        negative: bool,
    },
    /// Sentence or clause punctuation, a line break or a list marker.
    Break,
}

struct Span {
    lex: Lex,
    start: usize,
    end: usize,
}

/// `10 000` in French: a space of any width before each group of three digits.
fn is_group(
    chars: &[(usize, char)],
    space: usize,
    digits_before: usize,
    lang: Option<Lang>,
) -> bool {
    let narrow = matches!(chars[space].1, '\u{a0}' | '\u{202f}' | '\u{2009}');
    if !(narrow || (chars[space].1 == ' ' && lang == Some(Lang::Fr))) {
        return false;
    }
    let digit = |i: usize| chars.get(i).is_some_and(|c| c.1.is_ascii_digit());
    (1..=3).contains(&digits_before) && (1..=3).all(|k| digit(space + k)) && !digit(space + 4)
}

fn lex(text: &str, lang: Option<Lang>) -> Vec<Span> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let n = chars.len();
    let byte_at = |i: usize| if i < n { chars[i].0 } else { text.len() };
    let ch = |i: usize| chars.get(i).map(|c| c.1);
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let c = chars[i].1;
        if c.is_ascii_digit() {
            let start = i;
            let mut j = i;
            let mut run = 0;
            while j < n {
                let cj = chars[j].1;
                let separator =
                    matches!(cj, '.' | ',' | ':') && ch(j + 1).is_some_and(|d| d.is_ascii_digit());
                if cj.is_ascii_digit() {
                    run += 1;
                } else if separator || is_group(&chars, j, run, lang) {
                    run = 0;
                } else {
                    break;
                }
                j += 1;
            }
            let body: String = chars[start..j]
                .iter()
                .map(|c| c.1)
                .filter(|c| !c.is_whitespace())
                .collect();
            let line_start = chars[..start]
                .iter()
                .rev()
                .take_while(|c| c.1 != '\n')
                .all(|c| c.1.is_whitespace());
            let list_marker = line_start
                && ch(j).is_some_and(|d| matches!(d, '.' | ')'))
                && ch(j + 1).is_none_or(char::is_whitespace)
                && body.chars().all(|d| d.is_ascii_digit());
            if list_marker {
                out.push(Span {
                    lex: Lex::Break,
                    start: byte_at(start),
                    end: byte_at(j + 1),
                });
                i = j + 1;
                continue;
            }
            let negative = start > 0
                && matches!(chars[start - 1].1, '-' | '\u{2212}')
                && (start < 2 || chars[start - 2].1.is_whitespace() || chars[start - 2].1 == '(');
            out.push(Span {
                lex: Lex::Digits {
                    body,
                    percent: ch(j) == Some('%'),
                    negative,
                },
                start: byte_at(if negative { start - 1 } else { start }),
                end: byte_at(j),
            });
            i = j;
            continue;
        }
        if c.is_alphabetic() {
            // Letters and digits glued together ("Qwen3.5", "MP3") are one word, not a number.
            let start = i;
            let mut j = i;
            while j < n {
                let cj = chars[j].1;
                let apostrophe = matches!(cj, '\'' | '\u{2019}')
                    && j > start
                    && ch(j + 1).is_some_and(char::is_alphabetic);
                let decimal = matches!(cj, '.' | ',')
                    && j > start
                    && chars[j - 1].1.is_ascii_digit()
                    && ch(j + 1).is_some_and(|d| d.is_ascii_digit());
                if cj.is_alphanumeric() || apostrophe || decimal {
                    j += 1;
                } else {
                    break;
                }
            }
            let mut raw: String = chars[start..j].iter().map(|c| c.1).collect();
            if raw == "R" && ch(j) == Some('$') {
                // "R$ 10" are reais, not dollars.
                raw.push('$');
                j += 1;
            }
            out.push(Span {
                lex: Lex::Word(fold_word(&raw)),
                start: byte_at(start),
                end: byte_at(j),
            });
            i = j;
            continue;
        }
        let next_is_letter = |k: usize| ch(k).is_some_and(char::is_alphabetic);
        let (lex, len) = match c {
            '%' => (Some(Lex::Word("%".into())), 1),
            '\u{2103}' => (Some(Lex::Word("°c".into())), 1),
            '\u{2109}' => (Some(Lex::Word("°f".into())), 1),
            '°' => match ch(i + 1) {
                Some('C' | 'c') if !next_is_letter(i + 2) => (Some(Lex::Word("°c".into())), 2),
                Some('F' | 'f') if !next_is_letter(i + 2) => (Some(Lex::Word("°f".into())), 2),
                _ => (Some(Lex::Word("°".into())), 1),
            },
            '€' => (Some(Lex::Word("€".into())), 1),
            '$' => (Some(Lex::Word("$".into())), 1),
            '£' => (Some(Lex::Word("£".into())), 1),
            '.' | '!' | '?' | ';' | ':' | ',' | '(' | ')' | '\n' | '–' | '—' | '…' | '·' => {
                (Some(Lex::Break), 1)
            }
            _ => (None, 1),
        };
        if let Some(lex) = lex {
            out.push(Span {
                lex,
                start: byte_at(i),
                end: byte_at(i + len),
            });
        }
        i += len;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Word {
    /// 0–9.
    Unit(u64),
    /// 10–19.
    Teen(u64),
    /// 20, 30, … 90.
    Tens(u64),
    /// English `hundred` (multiplies what came before).
    Hundred,
    /// Greek 100–900 (`εκατό`, `διακόσια`, …), added like a value.
    Hundreds(u64),
    /// Greek `χίλια`: 1000 on its own.
    OneThousand,
    /// thousand, million, billion and their Greek forms (multiply what came before).
    Scale(u64),
}

const UNITS_EN: &[(&str, u64)] = &[
    ("zero", 0),
    ("one", 1),
    ("two", 2),
    ("three", 3),
    ("four", 4),
    ("five", 5),
    ("six", 6),
    ("seven", 7),
    ("eight", 8),
    ("nine", 9),
];

const TEENS_EN: &[(&str, u64)] = &[
    ("ten", 10),
    ("eleven", 11),
    ("twelve", 12),
    ("thirteen", 13),
    ("fourteen", 14),
    ("fifteen", 15),
    ("sixteen", 16),
    ("seventeen", 17),
    ("eighteen", 18),
    ("nineteen", 19),
];

const TENS_EN: &[(&str, u64)] = &[
    ("twenty", 20),
    ("thirty", 30),
    ("forty", 40),
    ("fourty", 40),
    ("fifty", 50),
    ("sixty", 60),
    ("seventy", 70),
    ("eighty", 80),
    ("ninety", 90),
];

// Greek words are folded: no accents, final sigma as σ.
const UNITS_EL: &[(&str, u64)] = &[
    ("μηδεν", 0),
    ("ενα", 1),
    ("ενασ", 1),
    ("εναν", 1),
    ("ενοσ", 1),
    ("μια", 1),
    ("μιασ", 1),
    ("δυο", 2),
    ("τρια", 3),
    ("τρεισ", 3),
    ("τριων", 3),
    ("τεσσερα", 4),
    ("τεσσερισ", 4),
    ("τεσσαρων", 4),
    ("πεντε", 5),
    ("εξι", 6),
    ("επτα", 7),
    ("εφτα", 7),
    ("οκτω", 8),
    ("οχτω", 8),
    ("εννεα", 9),
    ("εννια", 9),
];

const TEENS_EL: &[(&str, u64)] = &[
    ("δεκα", 10),
    ("εντεκα", 11),
    ("ενδεκα", 11),
    ("δωδεκα", 12),
    ("δεκατρια", 13),
    ("δεκατρεισ", 13),
    ("δεκατεσσερα", 14),
    ("δεκατεσσερισ", 14),
    ("δεκαπεντε", 15),
    ("δεκαεξι", 16),
    ("δεκαξι", 16),
    ("δεκαεπτα", 17),
    ("δεκαεφτα", 17),
    ("δεκαοκτω", 18),
    ("δεκαοχτω", 18),
    ("δεκαεννεα", 19),
    ("δεκαεννια", 19),
];

const TENS_EL: &[(&str, u64)] = &[
    ("εικοσι", 20),
    ("τριαντα", 30),
    ("σαραντα", 40),
    ("πενηντα", 50),
    ("εξηντα", 60),
    ("εβδομηντα", 70),
    ("ογδοντα", 80),
    ("ενενηντα", 90),
];

/// Greek hundreds by stem; each takes `α`, `οι`, `εσ` or `ων`.
const HUNDREDS_EL: &[(&str, u64)] = &[
    ("διακοσι", 200),
    ("τριακοσι", 300),
    ("τετρακοσι", 400),
    ("πεντακοσι", 500),
    ("εξακοσι", 600),
    ("επτακοσι", 700),
    ("εφτακοσι", 700),
    ("οκτακοσι", 800),
    ("οχτακοσι", 800),
    ("εννιακοσι", 900),
    ("εννεακοσι", 900),
];

fn lookup(table: &[(&str, u64)], word: &str) -> Option<u64> {
    table.iter().find(|(w, _)| *w == word).map(|(_, v)| *v)
}

fn scale_of(word: &str) -> Option<u64> {
    match word {
        "thousand" | "χιλιαδεσ" | "χιλιαδων" | "χιλιαδα" => Some(1_000),
        "million"
        | "εκατομμυριο"
        | "εκατομμυρια"
        | "εκατομμυριων"
        | "εκατομυριο"
        | "εκατομυρια" => Some(1_000_000),
        "billion" | "δισεκατομμυριο" | "δισεκατομμυρια" | "δισεκατομμυριων" => {
            Some(1_000_000_000)
        }
        _ => None,
    }
}

fn number_word(word: &str) -> Option<Word> {
    if let Some(v) = lookup(UNITS_EN, word).or_else(|| lookup(UNITS_EL, word)) {
        return Some(Word::Unit(v));
    }
    if let Some(v) = lookup(TEENS_EN, word).or_else(|| lookup(TEENS_EL, word)) {
        return Some(Word::Teen(v));
    }
    if let Some(v) = lookup(TENS_EN, word).or_else(|| lookup(TENS_EL, word)) {
        return Some(Word::Tens(v));
    }
    if word == "hundred" {
        return Some(Word::Hundred);
    }
    if matches!(word, "εκατο" | "εκατον") {
        return Some(Word::Hundreds(100));
    }
    for (stem, value) in HUNDREDS_EL {
        if let Some(ending) = word.strip_prefix(stem) {
            if matches!(ending, "α" | "οι" | "εσ" | "ων") {
                return Some(Word::Hundreds(*value));
            }
        }
    }
    if matches!(word, "χιλια" | "χιλιοι" | "χιλιεσ" | "χιλιων") {
        return Some(Word::OneThousand);
    }
    scale_of(word).map(Word::Scale)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Last {
    Unit,
    Teen,
    Tens,
    Hundred,
    Scale,
    Year,
}

/// Composes number words left to right ("three hundred seventy-five", "δύο χιλιάδες").
#[derive(Debug, Default)]
struct Compose {
    total: u64,
    current: u64,
    last: Option<Last>,
    last_scale: Option<u64>,
    words: usize,
}

impl Compose {
    fn value(&self) -> u64 {
        self.total.saturating_add(self.current)
    }

    /// Adds one word; false when it starts a new number instead.
    fn add(&mut self, word: Word) -> bool {
        let fresh = self.current == 0;
        let next = match word {
            Word::Unit(v) => match self.last {
                None | Some(Last::Scale) if fresh => {
                    self.current = v;
                    Last::Unit
                }
                Some(Last::Tens) | Some(Last::Year) if self.current.is_multiple_of(10) => {
                    self.current += v;
                    Last::Unit
                }
                Some(Last::Hundred) if self.current.is_multiple_of(100) => {
                    self.current += v;
                    Last::Unit
                }
                _ => return false,
            },
            Word::Teen(v) | Word::Tens(v) => {
                let kind = if matches!(word, Word::Teen(_)) {
                    Last::Teen
                } else {
                    Last::Tens
                };
                match self.last {
                    None | Some(Last::Scale) if fresh => {
                        self.current = v;
                        kind
                    }
                    Some(Last::Hundred) if self.current.is_multiple_of(100) => {
                        self.current += v;
                        kind
                    }
                    // "nineteen ninety-five", "twenty twenty-four" (years).
                    Some(Last::Teen) | Some(Last::Tens) | Some(Last::Unit)
                        if self.total == 0
                            && (10..=99).contains(&self.current)
                            && matches!(word, Word::Tens(_)) =>
                    {
                        self.current = self.current * 100 + v;
                        Last::Year
                    }
                    _ => return false,
                }
            }
            Word::Hundred => match self.last {
                None if fresh => {
                    self.current = 100;
                    Last::Hundred
                }
                Some(Last::Unit) | Some(Last::Teen) | Some(Last::Tens)
                    if (1..100).contains(&self.current) =>
                {
                    self.current *= 100;
                    Last::Hundred
                }
                _ => return false,
            },
            Word::Hundreds(v) => match self.last {
                None | Some(Last::Scale) if fresh => {
                    self.current = v;
                    Last::Hundred
                }
                _ => return false,
            },
            Word::OneThousand => {
                if self.last_scale.is_some_and(|s| s <= 1_000) {
                    return false;
                }
                self.total = self
                    .total
                    .saturating_add(self.current.max(1).saturating_mul(1_000));
                self.current = 0;
                self.last_scale = Some(1_000);
                Last::Scale
            }
            // "dos mil millones", "dois mil e quinhentos milhões": a thousand times a million.
            Word::Scale(s)
                if s > 1_000 && self.last_scale == Some(1_000) && self.total < 1_000_000 =>
            {
                self.total = self.value().saturating_mul(s);
                self.current = 0;
                self.last_scale = Some(s);
                Last::Scale
            }
            Word::Scale(s) => {
                if self.current == 0 || self.last_scale.is_some_and(|last| last <= s) {
                    return false;
                }
                self.total = self.total.saturating_add(self.current.saturating_mul(s));
                self.current = 0;
                self.last_scale = Some(s);
                Last::Scale
            }
        };
        self.last = Some(next);
        self.words += 1;
        true
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Word(String),
    Number {
        raw: String,
        forms: Vec<String>,
        words: bool,
        negative: bool,
    },
    Break,
}

#[derive(Debug, Clone, PartialEq)]
struct Tok {
    kind: Kind,
    start: usize,
    end: usize,
}

fn word_at(spans: &[Span], i: usize) -> Option<&str> {
    match spans.get(i).map(|s| &s.lex) {
        Some(Lex::Word(w)) => Some(w.as_str()),
        _ => None,
    }
}

/// The number word at span `i` and how many spans it takes.
fn number_at(spans: &[Span], i: usize, lang: Option<Lang>) -> Option<(Word, usize)> {
    match lang.filter(|lang| number_words::speaks(*lang)) {
        Some(lang) => {
            let words: Vec<&str> = (i..i + 5).map_while(|k| word_at(spans, k)).collect();
            number_words::word_at(lang, &words)
        }
        None => word_at(spans, i).and_then(number_word).map(|w| (w, 1)),
    }
}

/// The word that joins the parts of a number: "one hundred and five".
fn is_and(word: &str, lang: Option<Lang>) -> bool {
    match lang.filter(|lang| number_words::speaks(*lang)) {
        Some(lang) => number_words::joins(lang, word),
        None => word == "and",
    }
}

/// The value of the number behind each "and", at the span it starts at; 0 elsewhere. Read from
/// the end of the text, so that every number finds the ones behind it already read: a long row
/// of "… million and … thousand and …" takes one pass and no nesting.
fn values_after_and(spans: &[Span], lang: Option<Lang>) -> Vec<u64> {
    let mut ahead = vec![0; spans.len()];
    for i in (1..spans.len()).rev() {
        if word_at(spans, i - 1).is_some_and(|word| is_and(word, lang)) {
            ahead[i] = compose(spans, i, lang, &ahead).0.value();
        }
    }
    ahead
}

/// The number at span `i`, after an "and", is one of its own and not the rest of `acc`:
/// "between two hundred and three hundred", "entre cinco mil e dez mil". `ahead` has the values
/// of [`values_after_and`].
fn starts_another(
    spans: &[Span],
    i: usize,
    lang: Option<Lang>,
    acc: &Compose,
    ahead: &[u64],
) -> bool {
    match (acc.last, acc.last_scale) {
        (Some(Last::Hundred), _) => number_at(spans, i, lang)
            .and_then(|(_, used)| number_at(spans, i + used, lang))
            .is_some_and(|(next, _)| next == Word::Hundred),
        (Some(Last::Scale), Some(scale)) => ahead.get(i).is_some_and(|value| *value >= scale),
        _ => false,
    }
}

/// The number words from span `i` on, added up, and how many spans they take.
fn compose(spans: &[Span], i: usize, lang: Option<Lang>, ahead: &[u64]) -> (Compose, usize) {
    let mut acc = Compose::default();
    let mut j = i;
    let mut used = 0;
    while let Some(word) = word_at(spans, j) {
        if is_and(word, lang) && matches!(acc.last, Some(Last::Hundred) | Some(Last::Scale)) {
            // "one hundred and five", "dois mil e duzentos"
            let joins = number_at(spans, j + 1, lang).is_some_and(|(w, _)| match lang {
                // Only "mille et un"; "deux cents et trois cents" are two numbers.
                Some(Lang::Fr) => matches!(w, Word::Unit(1)) && acc.last == Some(Last::Scale),
                Some(Lang::Pt) if matches!(w, Word::Hundreds(_)) => true,
                _ => matches!(w, Word::Unit(_) | Word::Teen(_) | Word::Tens(_)),
            });
            if joins && !starts_another(spans, j + 1, lang, &acc, ahead) {
                j += 1;
                continue;
            }
            break;
        }
        let Some((number, words)) = number_at(spans, j, lang) else {
            break;
        };
        if !acc.add(number) {
            break;
        }
        j += words;
        used = j - i;
    }
    (acc, used)
}

/// Number words starting at `i`: the token and how many spans it used.
fn compose_at(
    text: &str,
    spans: &[Span],
    i: usize,
    lang: Option<Lang>,
    ahead: &[u64],
) -> Option<(Tok, usize)> {
    let (acc, mut used) = compose(spans, i, lang, ahead);
    if acc.words == 0 || (acc.words == 1 && acc.value() == 1) {
        return None;
    }
    let mut form = acc.value().to_string();
    // "three point five", "τρία κόμμα πέντε"
    let mark = word_at(spans, i + used).is_some_and(|word| {
        match lang.filter(|lang| number_words::speaks(*lang)) {
            Some(lang) => number_words::is_decimal_mark(lang, word),
            None => matches!(word, "point" | "κομμα"),
        }
    });
    if mark {
        let mut digits = String::new();
        let mut k = i + used + 1;
        while let Some((Word::Unit(d), 1)) = number_at(spans, k, lang) {
            digits.push_str(&d.to_string());
            k += 1;
        }
        if !digits.is_empty() {
            form = decimal(&form, &digits);
            used = k - i;
        }
    }
    let start = spans[i].start;
    let end = spans[i + used - 1].end;
    Some((
        Tok {
            kind: Kind::Number {
                raw: text[start..end].to_string(),
                forms: vec![form],
                words: true,
                negative: false,
            },
            start,
            end,
        },
        used,
    ))
}

/// thousand, million and their like after digits.
fn scale_after(word: &str, lang: Option<Lang>) -> Option<u64> {
    match lang.filter(|lang| number_words::speaks(*lang)) {
        Some(lang) => number_words::scale_of(lang, word),
        None => scale_of(word),
    }
}

fn tokens(text: &str, lang: Option<Lang>) -> Vec<Tok> {
    let spans = lex(text, lang);
    let ahead = values_after_and(&spans, lang);
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < spans.len() {
        let span = &spans[i];
        match &span.lex {
            Lex::Break => {
                out.push(Tok {
                    kind: Kind::Break,
                    start: span.start,
                    end: span.end,
                });
                i += 1;
            }
            Lex::Digits {
                body,
                percent,
                negative,
            } => {
                let mut forms = number_forms(body);
                let mut raw = text[span.start..span.end].to_string();
                let mut end = span.end;
                let mut used = 1;
                if *percent {
                    raw.push('%');
                } else {
                    // "2.5 million", "3 χιλιάδες", and "200 mil millones", which has two.
                    let mut last = None;
                    while let Some(scale) =
                        word_at(&spans, i + used).and_then(|word| scale_after(word, lang))
                    {
                        if last.is_some_and(|last| last != 1_000 || scale <= last) {
                            break;
                        }
                        let zeros = scale.to_string().len() - 1;
                        let multiplied: Vec<String> =
                            forms.iter().filter_map(|f| scaled(f, zeros)).collect();
                        if multiplied.is_empty() {
                            break;
                        }
                        forms = multiplied;
                        end = spans[i + used].end;
                        raw = text[span.start..end].to_string();
                        used += 1;
                        last = Some(scale);
                    }
                }
                out.push(Tok {
                    kind: Kind::Number {
                        raw,
                        forms,
                        words: false,
                        negative: *negative,
                    },
                    start: span.start,
                    end,
                });
                i += used;
            }
            Lex::Word(word) => {
                let next = word_at(&spans, i + 1);
                let percent = (word == "per" && next == Some("cent"))
                    || (word == "τοισ" && matches!(next, Some("εκατο" | "εκατον")))
                    || lang.is_some_and(|lang| {
                        number_words::is_percent(lang, word, next.unwrap_or_default())
                    });
                if percent {
                    out.push(Tok {
                        kind: Kind::Word("percent".into()),
                        start: span.start,
                        end: spans[i + 1].end,
                    });
                    i += 2;
                    continue;
                }
                if let Some((tok, used)) = compose_at(text, &spans, i, lang, &ahead) {
                    out.push(tok);
                    i += used;
                    continue;
                }
                out.push(Tok {
                    kind: Kind::Word(word.clone()),
                    start: span.start,
                    end: span.end,
                });
                i += 1;
            }
        }
    }
    out
}

/// One number in a text, with its neighbours.
#[derive(Debug, Clone, PartialEq)]
pub struct Mention {
    /// As written: `35%`, `eighteen`, `2.5 million`.
    pub raw: String,
    /// Values it can stand for (see [`number_forms`]); number words give one value.
    pub forms: Vec<String>,
    /// Written in words.
    pub words: bool,
    /// A minus sign directly before the digits.
    pub negative: bool,
    /// Byte range of the number in the text.
    pub start: usize,
    pub end: usize,
    /// Folded words right after it (up to 4, up to the next break or number) with their byte
    /// ranges.
    pub after: Vec<(String, usize, usize)>,
    /// Folded words right before it (up to 3, back to the previous break or number), in text
    /// order.
    pub before: Vec<(String, usize, usize)>,
    /// End of the next 3 words or numbers after it, up to the next break (for quoting it).
    pub phrase_end: usize,
    /// Language the words were read in (`None`: English and Greek together).
    pub lang: Option<Lang>,
    pub speaker: Speaker,
}

/// Whether a number is a speaker's ("Speaker 2"), which says who and not how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    No,
    /// The words next to it allow both: "Speaker 1 and 2 agree", "Speaker 1 and 20 people".
    Maybe,
    Yes,
}

/// "Speaker" in the words an answer may use for one: the number right after it is a speaker's.
const SPEAKER_WORDS: &[&str] = &[
    "speaker",
    "ομιλητησ",
    "ομιλητη",
    "ομιλητρια",
    "ομιλητριασ",
    "hablante",
    "orador",
    "oradora",
    "locutor",
    "locutora",
    "sprecher",
    "sprechers",
    "sprecherin",
    "locuteur",
    "locutrice",
    "falante",
];

/// Words after which a number may also count something: ordinary nouns that the importer reads as
/// speakers too (`msd-ingest`, `merge.rs`; "a cada participante 20 euros"), and several speakers
/// ("of the speakers 20 agreed").
const PEOPLE_WORDS: &[&str] = &[
    "participante",
    "participantes",
    "interlocutor",
    "interlocutora",
    "interlocutores",
    "interlocutoras",
    "intervenant",
    "intervenante",
    "intervenants",
    "intervenantes",
    "orateur",
    "oratrice",
    "orateurs",
    "oratrices",
    "speakers",
    "ομιλητεσ",
    "ομιλητων",
    "ομιλητριεσ",
    "ομιλητριων",
    "hablantes",
    "oradores",
    "oradoras",
    "locutores",
    "locutoras",
    "sprechern",
    "sprecherinnen",
    "locuteurs",
    "locutrices",
    "falantes",
];

/// "and" and "or" between the numbers of speakers.
const JOINTS: &[&str] = &[
    "and", "or", "και", "κι", "η", "y", "e", "o", "u", "und", "oder", "et", "ou",
];

/// What stands before a token, for [`speakers`].
#[derive(Clone, Copy, PartialEq)]
enum After {
    SpeakerWord,
    PeopleWord,
    /// The number of a speaker, and what joins the next one to it.
    SpeakerNumber,
    Else,
}

/// For each token, whether it is the number of a speaker: the one after a speaker word, and those
/// joined to it ("speakers 1 and 2", "Speaker 1, 2").
fn speakers(text: &str, toks: &[Tok], lang: Option<Lang>) -> Vec<Speaker> {
    let mut out = vec![Speaker::No; toks.len()];
    let mut after = After::Else;
    for (i, tok) in toks.iter().enumerate() {
        if let Kind::Word(word) = &tok.kind {
            // "l'orateur 2", "d'intervenants": folded into one word.
            let bare = (lang == Some(Lang::Fr)).then(|| word.strip_prefix(['l', 'd']));
            let any = [Some(word.as_str()), bare.flatten()];
            let is_in = |list: &[&str]| any.iter().flatten().any(|w| list.contains(w));
            if is_in(SPEAKER_WORDS) {
                after = After::SpeakerWord;
                continue;
            }
            if is_in(PEOPLE_WORDS) {
                after = After::PeopleWord;
                continue;
            }
        }
        if after == After::Else {
            continue;
        }
        let joined = after == After::SpeakerNumber;
        let goes_on = match &tok.kind {
            // "speakers one and two": a lone "one" is read as a word.
            Kind::Word(word) => is_one(word, lang) || (joined && is_joint(toks, i)),
            Kind::Break => joined && matches!(&text[tok.start..tok.end], "," | "–"),
            Kind::Number { .. } => {
                out[i] = speaker_number(text, toks, i, lang, after == After::SpeakerWord);
                out[i] != Speaker::No
            }
        };
        after = if goes_on {
            After::SpeakerNumber
        } else {
            After::Else
        };
    }
    out
}

fn is_joint(toks: &[Tok], i: usize) -> bool {
    let kind = toks.get(i).map(|tok| &tok.kind);
    matches!(kind, Some(Kind::Word(word)) if JOINTS.contains(&word.as_str()))
}

/// Whether the number at token `i` is a speaker's: `named` right after a speaker word, else after
/// one of [`PEOPLE_WORDS`] or joined to the number of a speaker.
fn speaker_number(text: &str, toks: &[Tok], i: usize, lang: Option<Lang>, named: bool) -> Speaker {
    let short = |f: &String| f.len() <= 3 && f.chars().all(|c| c.is_ascii_digit());
    match &toks[i].kind {
        Kind::Number {
            raw,
            forms,
            negative: false,
            ..
        } if !raw.ends_with('%') && forms.iter().all(short) => {}
        _ => return Speaker::No,
    }
    let after_comma = i > 0 && &text[toks[i - 1].start..toks[i - 1].end] == ",";
    let counts = match toks.get(i + 1).map(|next| &next.kind) {
        // "20 euros"; after a comma any word goes on with the sentence: "According to Speaker 1,
        // 2 people came". A list would have an "and" there, or end: "(Speaker 1, 2)".
        Some(Kind::Word(word)) => {
            canon_in(word, lang).iter().any(|stem| is_unit(stem))
                || (after_comma && !is_joint(toks, i + 1))
        }
        _ => false,
    };
    match (named, counts) {
        (true, false) => Speaker::Yes,
        (false, true) => Speaker::No,
        // "Each speaker 10 minutes", but also "Speaker 2 seconds that".
        (true, true) | (false, false) => Speaker::Maybe,
    }
}

/// "one" on its own, which is no [`Mention`].
fn is_one(word: &str, lang: Option<Lang>) -> bool {
    let read = match lang.filter(|lang| number_words::speaks(*lang)) {
        Some(lang) => number_words::word_at(lang, &[word]).map(|(word, _)| word),
        None => number_word(word),
    };
    read == Some(Word::Unit(1))
}

impl Mention {
    /// The number of a speaker label, which says who and not how many.
    pub fn names_a_speaker(&self) -> bool {
        self.speaker == Speaker::Yes
    }

    /// Both name a speaker or neither does, as far as their texts tell.
    pub fn same_use(&self, other: &Mention) -> bool {
        self.speaker == other.speaker
            || self.speaker == Speaker::Maybe
            || other.speaker == Speaker::Maybe
    }

    pub fn shares_value(&self, other: &Mention) -> bool {
        self.forms.iter().any(|f| other.forms.contains(f))
    }
}

/// Every number in a text (digits and number words). Strip citation markers first.
pub fn mentions(text: &str) -> Vec<Mention> {
    mentions_in(text, None)
}

/// [`mentions`] of a text in a known language.
pub fn mentions_in(text: &str, lang: Option<Lang>) -> Vec<Mention> {
    let toks = tokens(text, lang);
    let speakers = speakers(text, &toks, lang);
    let mut out = Vec::new();
    for (i, tok) in toks.iter().enumerate() {
        let Kind::Number {
            raw,
            forms,
            words,
            negative,
        } = &tok.kind
        else {
            continue;
        };
        let mut after = Vec::new();
        for next in toks.iter().skip(i + 1) {
            match &next.kind {
                Kind::Word(w) if after.len() < 4 => after.push((w.clone(), next.start, next.end)),
                _ => break,
            }
        }
        let mut before = Vec::new();
        for prev in toks[..i].iter().rev() {
            match &prev.kind {
                Kind::Word(w) if before.len() < 3 => before.push((w.clone(), prev.start, prev.end)),
                _ => break,
            }
        }
        before.reverse();
        let phrase_end = toks
            .iter()
            .skip(i + 1)
            .take_while(|next| next.kind != Kind::Break)
            .take(3)
            .last()
            .map_or(tok.end, |last| last.end);
        out.push(Mention {
            raw: raw.clone(),
            forms: forms.clone(),
            words: *words,
            negative: *negative,
            start: tok.start,
            end: tok.end,
            after,
            before,
            phrase_end,
            lang,
            speaker: speakers[i],
        });
    }
    out
}

/// Canonical stems of one folded word: `°c` → degree + celsius, `€` / `ευρώ` → euro.
pub fn canon(word: &str) -> Vec<String> {
    canon_in(word, None)
}

/// [`canon`] of a word in a known language: `Grad` and `grados` are degrees too.
fn canon_in(word: &str, lang: Option<Lang>) -> Vec<String> {
    let own = lang.filter(|lang| number_words::speaks(*lang));
    if let Some(unit) = own.and_then(|lang| number_words::unit(lang, word)) {
        return vec![stem_token(unit, None)];
    }
    let words: &[&str] = match word {
        "%" | "percent" | "pct" => &["percent"],
        "°c" | "κελσιου" => &["degree", "celsius"],
        "°f" | "φαρεναιτ" => &["degree", "fahrenheit"],
        "°" => &["degree"],
        "€" | "eur" | "euro" | "euros" | "ευρω" => &["euro"],
        "$" | "usd" | "dollar" | "dollars" | "δολαριο" | "δολαρια" | "δολαριων" => {
            &["dollar"]
        }
        "£" | "gbp" => &["pound"],
        "r$" | "brl" | "reais" => &["brl"],
        "kg" | "kgs" | "kilo" | "kilos" | "kilogram" | "kilograms" | "kilogramme"
        | "kilogrammes" => &["kilogram"],
        "g" | "gr" | "gram" | "grams" | "gramme" | "grammes" => &["gram"],
        "km" | "kilometre" | "kilometres" | "kilometer" | "kilometers" => &["kilometer"],
        "cm" | "centimetre" | "centimetres" | "centimeter" | "centimeters" => &["centimeter"],
        "mm" | "millimetre" | "millimetres" | "millimeter" | "millimeters" => &["millimeter"],
        "metre" | "metres" | "meter" | "meters" => &["meter"],
        "l" | "litre" | "litres" | "liter" | "liters" => &["liter"],
        "ml" | "millilitre" | "millilitres" | "milliliter" | "milliliters" => &["milliliter"],
        "min" | "mins" => &["minute"],
        "h" | "hr" | "hrs" => &["hour"],
        "sec" | "secs" => &["second"],
        _ => &[],
    };
    if words.is_empty() {
        let stem_as = own.filter(|_| !SAME_EVERYWHERE.contains(&word));
        vec![stem_token(word, stem_as.map(Lang::code))]
    } else {
        words.iter().map(|w| stem_token(w, None)).collect()
    }
}

/// Units written alike in every language: no language's endings are taken off them.
const SAME_EVERYWHERE: &[&str] = &[
    "celsius",
    "fahrenheit",
    "kelvin",
    "kcal",
    "watt",
    "watts",
    "volt",
    "volts",
    "byte",
    "bytes",
    "kilobyte",
    "kilobytes",
    "megabyte",
    "megabytes",
    "gigabyte",
    "gigabytes",
    "terabyte",
    "terabytes",
];

/// Units and measures (folded) whose addition next to a number changes what it says.
const UNIT_WORDS: &[&str] = &[
    "degree",
    "degrees",
    "celsius",
    "fahrenheit",
    "kelvin",
    "percent",
    "minute",
    "minutes",
    "hour",
    "hours",
    "second",
    "seconds",
    "day",
    "days",
    "week",
    "weeks",
    "month",
    "months",
    "year",
    "years",
    "decade",
    "decades",
    "century",
    "centuries",
    "gram",
    "kilogram",
    "milligram",
    "milligrams",
    "mg",
    "pound",
    "pounds",
    "lb",
    "lbs",
    "ounce",
    "ounces",
    "oz",
    "ton",
    "tons",
    "tonne",
    "tonnes",
    "liter",
    "milliliter",
    "cup",
    "cups",
    "tablespoon",
    "tablespoons",
    "teaspoon",
    "teaspoons",
    "meter",
    "kilometer",
    "centimeter",
    "millimeter",
    "mile",
    "miles",
    "foot",
    "feet",
    "inch",
    "inches",
    "euro",
    "dollar",
    "brl",
    "cent",
    "cents",
    "calorie",
    "calories",
    "kcal",
    "watt",
    "watts",
    "kilowatt",
    "kilowatts",
    "volt",
    "volts",
    "byte",
    "bytes",
    "kilobyte",
    "kilobytes",
    "megabyte",
    "megabytes",
    "gigabyte",
    "gigabytes",
    "terabyte",
    "terabytes",
    "kb",
    "mb",
    "gb",
    "tb",
    "mph",
    "βαθμοσ",
    "βαθμοι",
    "βαθμουσ",
    "βαθμο",
    "βαθμων",
    "λεπτο",
    "λεπτα",
    "λεπτων",
    "ωρα",
    "ωρεσ",
    "ωρων",
    "δευτερολεπτο",
    "δευτερολεπτα",
    "δευτερολεπτων",
    "μερα",
    "μερεσ",
    "ημερα",
    "ημερεσ",
    "ημερων",
    "εβδομαδα",
    "εβδομαδεσ",
    "εβδομαδων",
    "μηνασ",
    "μηνα",
    "μηνεσ",
    "μηνων",
    "χρονο",
    "χρονια",
    "χρονων",
    "ετοσ",
    "ετη",
    "ετων",
    "γραμμαριο",
    "γραμμαρια",
    "γραμμαριων",
    "κιλο",
    "κιλα",
    "κιλων",
    "λιτρο",
    "λιτρα",
    "λιτρων",
    "μετρο",
    "μετρα",
    "μετρων",
    "χιλιομετρο",
    "χιλιομετρα",
    "χιλιομετρων",
    "εκατοστο",
    "εκατοστα",
    "εκατοστων",
    "θερμιδα",
    "θερμιδεσ",
    "θερμιδων",
    "φλιτζανι",
    "φλιτζανια",
    "κουταλια",
    "κουταλιεσ",
    "κουταλακι",
    "κουταλακια",
    "λιρα",
    "λιρεσ",
];

fn unit_stems() -> &'static Vec<String> {
    static STEMS: OnceLock<Vec<String>> = OnceLock::new();
    STEMS.get_or_init(|| {
        let mut out: Vec<String> = Vec::new();
        for word in UNIT_WORDS {
            for stem in canon(word) {
                if !out.contains(&stem) {
                    out.push(stem);
                }
            }
        }
        out
    })
}

pub fn is_unit(stem: &str) -> bool {
    unit_stems().iter().any(|s| s == stem)
}

/// What a word before a number says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Qualifier {
    /// minus, `μείον`, `-18`.
    Negative,
    /// more than, at least, `πάνω από`, `τουλάχιστον`.
    More,
    /// less than, up to, `κάτω από`, `μέχρι`.
    Less,
}

/// Strong qualifiers (flagged when the answer adds them).
const STRONG: &[(&str, Qualifier)] = &[
    ("no more than", Qualifier::Less),
    ("not more than", Qualifier::Less),
    ("more than", Qualifier::More),
    ("greater than", Qualifier::More),
    ("at least", Qualifier::More),
    ("upwards of", Qualifier::More),
    ("less than", Qualifier::Less),
    ("fewer than", Qualifier::Less),
    ("at most", Qualifier::Less),
    ("up to", Qualifier::Less),
    ("minus", Qualifier::Negative),
    ("πανω απο", Qualifier::More),
    ("περισσοτερα απο", Qualifier::More),
    ("περισσοτεροι απο", Qualifier::More),
    ("περισσοτερεσ απο", Qualifier::More),
    ("περισσοτερο απο", Qualifier::More),
    ("τουλαχιστον", Qualifier::More),
    ("ανω των", Qualifier::More),
    ("ανω απο", Qualifier::More),
    ("κατω απο", Qualifier::Less),
    ("λιγοτερα απο", Qualifier::Less),
    ("λιγοτεροι απο", Qualifier::Less),
    ("λιγοτερεσ απο", Qualifier::Less),
    ("λιγοτερο απο", Qualifier::Less),
    ("το πολυ", Qualifier::Less),
    ("μεχρι", Qualifier::Less),
    ("εωσ", Qualifier::Less),
    ("μειον", Qualifier::Negative),
    ("μειων", Qualifier::Negative),
];

/// Looser words a passage may use for the same bound ("over 10" for "more than 10").
const LOOSE: &[(&str, Qualifier)] = &[
    ("over", Qualifier::More),
    ("above", Qualifier::More),
    ("exceeding", Qualifier::More),
    ("under", Qualifier::Less),
    ("below", Qualifier::Less),
    ("negative", Qualifier::Negative),
];

/// The qualifier the words before a number end with, and the byte offset where it starts.
/// `loose` also accepts the looser words a passage may use.
pub fn qualifier(mention: &Mention, loose: bool) -> Option<(Qualifier, usize)> {
    if mention.negative {
        return Some((Qualifier::Negative, mention.start));
    }
    let words: Vec<&str> = mention.before.iter().map(|(w, _, _)| w.as_str()).collect();
    let own = mention.lang.filter(|lang| number_words::speaks(*lang));
    let mut table: Vec<&(&str, Qualifier)> = match own {
        Some(lang) => number_words::bounds(lang, loose),
        None if loose => STRONG.iter().chain(LOOSE).collect(),
        None => STRONG.iter().collect(),
    };
    // Longest phrase first, so "no more than" wins over "more than".
    table.sort_by_key(|(phrase, _)| std::cmp::Reverse(phrase.split(' ').count()));
    for (phrase, kind) in table {
        let parts: Vec<&str> = phrase.split(' ').collect();
        if parts.len() <= words.len() && words[words.len() - parts.len()..] == parts[..] {
            let start = mention.before[mention.before.len() - parts.len()].1;
            return Some((*kind, start));
        }
    }
    None
}

/// Unit stems the text puts right next to the number: a currency sign right before it, and
/// the content words right after it (up to the first function word). With the byte range of
/// that wording, number included.
pub fn units_next_to(mention: &Mention) -> (Vec<String>, usize, usize) {
    let mut out = Vec::new();
    let mut start = mention.start;
    let mut end = mention.end;
    if let Some((sign, sign_start, _)) = mention.before.last() {
        if matches!(sign.as_str(), "€" | "$" | "£" | "r$") {
            out.extend(canon_in(sign, mention.lang));
            start = *sign_start;
        }
    }
    for (word, _, word_end) in mention.after.iter().take(3) {
        let own = mention.lang.filter(|lang| number_words::speaks(*lang));
        if is_stopword(word, own.map(Lang::code)) {
            break;
        }
        for stem in canon_in(word, mention.lang) {
            if is_unit(&stem) && !out.contains(&stem) {
                out.push(stem);
                end = *word_end;
            }
        }
    }
    (out, start, end)
}

/// Every stem a passage has around one of its numbers (2 words before, 4 after).
pub fn context_stems(mention: &Mention) -> Vec<String> {
    let mut out = Vec::new();
    let before = mention.before.iter().rev().take(2);
    for (word, _, _) in mention.after.iter().chain(before) {
        for stem in canon_in(word, mention.lang) {
            if !out.contains(&stem) {
                out.push(stem);
            }
        }
    }
    out
}

/// Does `work` on a thread of its own, so that work that would take for ever fails the test.
#[cfg(test)]
pub(crate) fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(work()));
    let limit = std::time::Duration::from_secs(30);
    wait.recv_timeout(limit).expect("not done in time")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(text: &str) -> Vec<String> {
        mentions(text)
            .into_iter()
            .map(|m| m.forms.join("|"))
            .collect()
    }

    #[test]
    fn english_number_words_compose() {
        assert_eq!(values("eighteen degrees"), vec!["18"]);
        assert_eq!(
            values("three hundred seventy-five grams of water"),
            vec!["375"]
        );
        assert_eq!(values("one hundred and five people"), vec!["105"]);
        assert_eq!(values("two thousand twenty-four"), vec!["2024"]);
        assert_eq!(values("in twenty twenty-four"), vec!["2024"]);
        assert_eq!(values("nineteen ninety-five"), vec!["1995"]);
        assert_eq!(values("three point five percent"), vec!["3.5"]);
        assert_eq!(values("a hundred grams"), vec!["100"]);
        assert_eq!(values("2.5 million users"), vec!["2500000"]);
        assert_eq!(values("3 thousand"), vec!["3000"]);
        assert_eq!(values("one part starter, five parts flour"), vec!["5"]);
        assert_eq!(values("two, three"), vec!["2", "3"]);
        // A lone "one" is a pronoun or an article.
        assert!(values("one of them said it").is_empty());
        assert_eq!(values("one hundred"), vec!["100"]);
        // The two ends of a range stay two numbers.
        assert_eq!(
            values("between two hundred and three hundred people"),
            vec!["200", "300"]
        );
        assert_eq!(
            values("between five thousand and ten thousand"),
            vec!["5000", "10000"]
        );
        assert_eq!(values("two thousand and three hundred"), vec!["2300"]);
    }

    #[test]
    fn greek_number_words_compose() {
        assert_eq!(values("δεκαοκτώ βαθμούς"), vec!["18"]);
        assert_eq!(values("δεκαοχτώ βαθμούς"), vec!["18"]);
        assert_eq!(values("εκατόν είκοσι κλίνες"), vec!["120"]);
        assert_eq!(values("διακόσιες πενήντα"), vec!["250"]);
        assert_eq!(values("δύο χιλιάδες τριακόσια"), vec!["2300"]);
        assert_eq!(values("χίλια πεντακόσια"), vec!["1500"]);
        assert_eq!(values("τρία εκατομμύρια"), vec!["3000000"]);
        assert_eq!(values("τρία κόμμα πέντε"), vec!["3.5"]);
        assert_eq!(values("1,5 εκατομμύρια"), vec!["1500000"]);
        // "ένα" and "μία" alone are articles.
        assert!(values("ένα σπίτι και μία φορά").is_empty());
        // "τοις εκατό" is a percent sign, not a hundred.
        let found = mentions("πέντε τοις εκατό");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].forms, vec!["5"]);
        assert_eq!(found[0].after[0].0, "percent");
    }

    #[test]
    fn number_words_compose_in_the_other_languages() {
        let cases: [(Lang, &[(&str, &str)]); 4] = [
            (
                Lang::Es,
                &[
                    ("dieciocho grados", "18"),
                    ("veintiún días", "21"),
                    ("trescientos setenta y cinco gramos", "375"),
                    ("ciento cinco personas", "105"),
                    ("cien euros", "100"),
                    ("dos mil veinticuatro", "2024"),
                    ("mil quinientos asistentes", "1500"),
                    ("tres millones", "3000000"),
                    ("2,5 millones", "2500000"),
                    ("tres coma cinco", "3.5"),
                ],
            ),
            (
                Lang::Pt,
                &[
                    ("dezoito graus", "18"),
                    ("vinte e um dias", "21"),
                    ("trezentos e setenta e cinco gramas", "375"),
                    ("cento e cinco pessoas", "105"),
                    ("dois mil e vinte e quatro", "2024"),
                    ("mil e quinhentos", "1500"),
                    ("três milhões", "3000000"),
                    ("três vírgula cinco", "3.5"),
                ],
            ),
            (
                Lang::Fr,
                &[
                    ("dix-huit degrés", "18"),
                    ("vingt et un jours", "21"),
                    ("trois cent soixante-quinze grammes", "375"),
                    ("soixante et onze", "71"),
                    ("quatre-vingts euros", "80"),
                    ("quatre-vingt-dix-sept", "97"),
                    ("deux mille vingt-quatre", "2024"),
                    ("mille cinq cents", "1500"),
                    ("deux cent mille", "200000"),
                    ("un million", "1000000"),
                    ("trois virgule cinq", "3.5"),
                    ("10 000 euros", "10000"),
                    ("10\u{202f}000 euros", "10000"),
                ],
            ),
            (
                Lang::De,
                &[
                    ("achtzehn Grad", "18"),
                    ("einundzwanzig Tage", "21"),
                    ("dreihundertfünfundsiebzig Gramm", "375"),
                    ("hundert Euro", "100"),
                    ("zweitausendvierundzwanzig", "2024"),
                    ("neunzehnhundertfünfundneunzig", "1995"),
                    ("eintausendfünfhundert", "1500"),
                    ("zwei Millionen", "2000000"),
                    ("2,5 Millionen", "2500000"),
                    ("drei Komma fünf", "3.5"),
                ],
            ),
        ];
        for (lang, rows) in cases {
            for (text, want) in rows {
                let found: Vec<String> = mentions_in(text, Some(lang))
                    .into_iter()
                    .map(|m| m.forms.join("|"))
                    .collect();
                assert_eq!(found, vec![want.to_string()], "{lang:?}: {text}");
            }
        }
    }

    #[test]
    fn thousands_of_millions_and_ranges_in_the_other_languages() {
        let read = |lang: Lang, text: &str| -> Vec<String> {
            mentions_in(text, Some(lang))
                .into_iter()
                .map(|m| m.forms.join("|"))
                .collect()
        };
        for (lang, text, want) in [
            (Lang::Es, "dos mil millones de euros", "2000000000"),
            (Lang::Es, "mil millones", "1000000000"),
            (
                Lang::Es,
                "doscientos cincuenta mil millones",
                "250000000000",
            ),
            (Lang::Es, "dos mil quinientos millones", "2500000000"),
            (Lang::Es, "200 mil millones", "200000000000"),
            (Lang::Es, "2 mil personas", "2000"),
            (Lang::Pt, "dois mil milhões", "2000000000"),
            (Lang::Pt, "um milhão e duzentos mil", "1200000"),
            (Lang::Pt, "cento e dez mil", "110000"),
            (Lang::Pt, "cinco mil e duzentos", "5200"),
            (Lang::Fr, "mille et une nuits", "1001"),
        ] {
            assert_eq!(read(lang, text), vec![want.to_string()], "{lang:?}: {text}");
        }
        for (lang, text, want) in [
            (Lang::Fr, "entre deux cents et trois cents", ["200", "300"]),
            (
                Lang::Fr,
                "entre deux mille et trois mille",
                ["2000", "3000"],
            ),
            (Lang::Fr, "entre cent et cent vingt", ["100", "120"]),
            (Lang::Pt, "entre cinco mil e dez mil", ["5000", "10000"]),
            (Lang::Pt, "entre duzentos e trezentos", ["200", "300"]),
            (Lang::Es, "entre dos mil y tres mil", ["2000", "3000"]),
            (
                Lang::De,
                "zwischen zweihundert und dreihundert",
                ["200", "300"],
            ),
        ] {
            assert_eq!(read(lang, text), want, "{lang:?}: {text}");
        }
    }

    fn values_in_time(text: String, lang: Option<Lang>) -> Vec<String> {
        in_time(move || {
            let found = mentions_in(&text, lang).into_iter();
            found.map(|m| m.forms.join("|")).collect()
        })
    }

    #[test]
    fn a_long_row_of_joined_number_words_is_read_in_one_pass() {
        let english = "one billion and one million and one thousand and ";
        let greek = "ένα δισεκατομμύριο and ένα εκατομμύριο and πέντε χιλιάδες and ";
        for (lang, row, want) in [
            (None, english, vec!["1001001000"]),
            (Some(Lang::En), english, vec!["1001001000"]),
            (Some(Lang::El), greek, vec!["1001005000"]),
            (
                Some(Lang::Es),
                "mil millones y un millón y dos mil y ",
                vec!["1000000000", "1000000", "2000"],
            ),
            (
                Some(Lang::De),
                "eine Milliarde und eine Million und zwei Tausend und ",
                vec!["1000000000", "1000000", "2000"],
            ),
            (
                Some(Lang::Fr),
                "un milliard et un million et un mille et ",
                vec!["1001001000"],
            ),
            (
                Some(Lang::Pt),
                "um bilhão e um milhão e cem mil e ",
                vec!["1001100000"],
            ),
        ] {
            for repeats in [24, 5_000] {
                let found = values_in_time(row.repeat(repeats), lang);
                assert_eq!(found, want.repeat(repeats), "{lang:?}, {repeats} times");
            }
        }
        // Every number starts another one: nothing is added up, and nothing nests.
        let ranges = values_in_time("five thousand and ".repeat(5_000), None);
        assert_eq!(ranges, vec!["5000"; 5_000]);
    }

    #[test]
    fn reais_are_not_dollars_and_celsius_is_celsius_in_every_language() {
        let units = |lang: Lang, text: &str| units_next_to(&mentions_in(text, Some(lang))[0]).0;
        assert_eq!(units(Lang::Pt, "custa R$ 10 por mês"), canon("r$"));
        assert_eq!(units(Lang::Pt, "custa 10 reais por mês"), canon("r$"));
        assert_ne!(units(Lang::Pt, "custa R$ 10"), canon("$"));
        assert_eq!(units(Lang::Pt, "custa $ 10"), canon("$"));
        for (lang, text) in [
            (Lang::Es, "18 grados Celsius"),
            (Lang::Pt, "18 graus Celsius"),
            (Lang::Fr, "18 degrés Celsius"),
            (Lang::De, "18 Grad Celsius"),
        ] {
            assert_eq!(units(lang, text), canon("°c"), "{text}");
        }
    }

    #[test]
    fn articles_and_percent_phrases_in_the_other_languages() {
        for (lang, text) in [
            (Lang::Es, "una vez más"),
            (Lang::Es, "uno de ellos"),
            (Lang::Pt, "uma vez e meia hora"),
            (Lang::Fr, "une fois"),
            (Lang::De, "eine Frage"),
        ] {
            assert!(mentions_in(text, Some(lang)).is_empty(), "{lang:?}: {text}");
        }
        for (lang, text) in [
            (Lang::Es, "cinco por ciento"),
            (Lang::Pt, "cinco por cento"),
            (Lang::Fr, "cinq pour cent"),
            (Lang::De, "fünf Prozent"),
        ] {
            let found = mentions_in(text, Some(lang));
            assert_eq!(found.len(), 1, "{lang:?}: {text}");
            assert_eq!(found[0].forms, vec!["5"], "{lang:?}");
            let (units, _, _) = units_next_to(&found[0]);
            assert_eq!(units, canon("percent"), "{lang:?}: {text}");
        }
    }

    #[test]
    fn digits_keep_their_forms_and_model_names_are_words() {
        assert_eq!(values("Price 1,234.50 euro"), vec!["1234.5"]);
        assert_eq!(values("τιμή 3,5%"), vec!["3.5"]);
        assert_eq!(values("Qwen3.5 and MP3 files at 12:34"), vec!["t12:34"]);
        assert!(values("1. First\n2) Second").is_empty());
        let found = mentions("It was -18 degrees, then 10-15.");
        assert!(found[0].negative);
        assert!(!found[1].negative && !found[2].negative);
        assert_eq!(mentions("Seats grew 35%")[0].raw, "35%");
    }

    #[test]
    fn the_words_next_to_a_number_tell_whether_it_is_a_speaker() {
        use Speaker::{Maybe, No, Yes};
        let cases: [(Lang, &str, &[Speaker]); 16] = [
            (Lang::En, "Speaker 2 said so", &[Yes]),
            (Lang::El, "ο ομιλητής 2 είπε", &[Yes]),
            (Lang::En, "Speaker 1, 2 people came", &[Yes, No]),
            (Lang::En, "Speaker 1, 1,200 people came", &[Yes, No]),
            (Lang::En, "Speaker 1 and 2 hours later", &[Yes, No]),
            (Lang::En, "the speaker, 2 days late", &[No]),
            (Lang::En, "per speaker 3.5 pages", &[No]),
            (Lang::Es, "a cada participante 20 euros", &[No]),
            // What stays open: the number matches a speaker's and any other.
            (Lang::En, "Speaker 1 and 20 people came", &[Yes, Maybe]),
            (Lang::En, "Speaker 1 and 2 agree", &[Yes, Maybe]),
            (Lang::En, "that is all (Speaker 1, 2)", &[Yes, Maybe]),
            (Lang::En, "speakers 1 and 2 agree", &[Maybe, Maybe]),
            (Lang::En, "speakers one and two agree", &[Maybe]),
            (Lang::En, "each speaker 10 minutes", &[Maybe]),
            (Lang::Es, "el participante 3 dijo", &[Maybe]),
            (Lang::Fr, "selon l'orateur 2", &[Maybe]),
        ];
        for (lang, text, want) in cases {
            let found = mentions_in(text, Some(lang));
            let found: Vec<Speaker> = found.iter().map(|m| m.speaker).collect();
            assert_eq!(found, want, "{text}");
        }
    }

    #[test]
    fn units_and_qualifiers_next_to_numbers() {
        let m = &mentions("It was 18 °C outside")[0];
        let (units, _, _) = units_next_to(m);
        assert_eq!(units, canon("°c"));
        let text = "eighteen degrees Celsius in the shade";
        let m = &mentions(text)[0];
        let (units, start, end) = units_next_to(m);
        assert_eq!(units.len(), 2);
        assert_eq!(&text[start..end], "eighteen degrees Celsius");
        let m = &mentions("They charge 20 euros per seat")[0];
        assert_eq!(units_next_to(m).0, canon("euro"));
        let m = &mentions("Speaker 1 said so")[0];
        assert!(units_next_to(m).0.is_empty());
        let text = "costs €20 a month";
        let m = &mentions(text)[0];
        let (units, start, end) = units_next_to(m);
        assert_eq!(units, canon("euro"));
        assert_eq!(&text[start..end], "€20");
        assert_eq!(canon(&fold_word("ευρώ")), canon("€"));
        assert_eq!(canon(&fold_word("Κελσίου")), canon("°c"));
        let m = &mentions("Teams with more than 10 people")[0];
        assert_eq!(qualifier(m, false).map(|q| q.0), Some(Qualifier::More));
        let m = &mentions("no more than 10 people")[0];
        assert_eq!(qualifier(m, false).map(|q| q.0), Some(Qualifier::Less));
        let m = &mentions("ομάδες με πάνω από 10 άτομα")[0];
        assert_eq!(qualifier(m, false).map(|q| q.0), Some(Qualifier::More));
        let m = &mentions("over 10 people")[0];
        assert_eq!(qualifier(m, false), None);
        assert_eq!(qualifier(m, true).map(|q| q.0), Some(Qualifier::More));
    }
}
