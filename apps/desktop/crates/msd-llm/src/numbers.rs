//! Numbers written as digits or as words (English and Greek), with the words around them, for
//! the number checks in [`crate::verify`] (ULTRAPLAN §4.7, review R3-M6).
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

fn lex(text: &str) -> Vec<Span> {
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
            while j < n {
                let cj = chars[j].1;
                let separator =
                    matches!(cj, '.' | ',' | ':') && ch(j + 1).is_some_and(|d| d.is_ascii_digit());
                if cj.is_ascii_digit() || separator {
                    j += 1;
                } else {
                    break;
                }
            }
            let body: String = chars[start..j].iter().map(|c| c.1).collect();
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
            let raw: String = chars[start..j].iter().map(|c| c.1).collect();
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
enum Word {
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

/// Number words starting at `i`: the token and how many spans it used.
fn compose_at(text: &str, spans: &[Span], i: usize) -> Option<(Tok, usize)> {
    let mut acc = Compose::default();
    let mut j = i;
    let mut used = 0;
    while let Some(word) = word_at(spans, j) {
        if word == "and" && matches!(acc.last, Some(Last::Hundred) | Some(Last::Scale)) {
            // "one hundred and five"
            let joins = word_at(spans, j + 1)
                .and_then(number_word)
                .is_some_and(|w| matches!(w, Word::Unit(_) | Word::Teen(_) | Word::Tens(_)));
            if joins {
                j += 1;
                continue;
            }
            break;
        }
        let Some(number) = number_word(word) else {
            break;
        };
        if !acc.add(number) {
            break;
        }
        j += 1;
        used = j - i;
    }
    if acc.words == 0 || (acc.words == 1 && acc.value() == 1) {
        return None;
    }
    let mut form = acc.value().to_string();
    // "three point five", "τρία κόμμα πέντε"
    if matches!(word_at(spans, i + used), Some("point" | "κομμα")) {
        let mut digits = String::new();
        let mut k = i + used + 1;
        while let Some(Word::Unit(d)) = word_at(spans, k).and_then(number_word) {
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

fn tokens(text: &str) -> Vec<Tok> {
    let spans = lex(text);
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
                } else if let Some(scale) = word_at(&spans, i + 1).and_then(scale_of) {
                    // "2.5 million", "3 χιλιάδες"
                    let zeros = scale.to_string().len() - 1;
                    let multiplied: Vec<String> =
                        forms.iter().filter_map(|f| scaled(f, zeros)).collect();
                    if !multiplied.is_empty() {
                        forms = multiplied;
                        end = spans[i + 1].end;
                        raw = text[span.start..end].to_string();
                        used = 2;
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
                    || (word == "τοισ" && matches!(next, Some("εκατο" | "εκατον")));
                if percent {
                    out.push(Tok {
                        kind: Kind::Word("percent".into()),
                        start: span.start,
                        end: spans[i + 1].end,
                    });
                    i += 2;
                    continue;
                }
                if let Some((tok, used)) = compose_at(text, &spans, i) {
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
}

impl Mention {
    pub fn shares_value(&self, other: &Mention) -> bool {
        self.forms.iter().any(|f| other.forms.contains(f))
    }
}

/// Every number in a text (digits and number words). Strip citation markers first.
pub fn mentions(text: &str) -> Vec<Mention> {
    let toks = tokens(text);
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
        });
    }
    out
}

/// Canonical stems of one folded word: `°c` → degree + celsius, `€` / `ευρώ` → euro.
pub fn canon(word: &str) -> Vec<String> {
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
        vec![stem_token(word, None)]
    } else {
        words.iter().map(|w| stem_token(w, None)).collect()
    }
}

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
    let mut table: Vec<&(&str, Qualifier)> = STRONG.iter().collect();
    if loose {
        table.extend(LOOSE.iter());
    }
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
        if matches!(sign.as_str(), "€" | "$" | "£") {
            out.extend(canon(sign));
            start = *sign_start;
        }
    }
    for (word, _, word_end) in mention.after.iter().take(3) {
        if is_stopword(word, None) {
            break;
        }
        for stem in canon(word) {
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
        for stem in canon(word) {
            if !out.contains(&stem) {
                out.push(stem);
            }
        }
    }
    out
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
