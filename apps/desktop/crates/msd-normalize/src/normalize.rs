//! NORMALIZER_V = 1. Index and query text only. Display text is never altered.
//! Numbers keep their digit sequence; only grouping separators and percent signs change.

use std::borrow::Cow;

use unicode_normalization::char::{canonical_combining_class, compose};
use unicode_normalization::UnicodeNormalization;

use crate::noise::strip_noise;

/// Full Unicode NFKC → strip → case fold → drop Mn → acronyms → numbers → collapse.
pub fn normalize_text(text: &str, language: Option<&str>) -> String {
    let grouped = join_spaced_groups(text, language);
    let nfkc: String = grouped.nfkc().collect();
    let stripped = strip_invisibles(&nfkc);
    let folded = case_fold(&stripped);
    let unmarked = drop_marks(&folded);
    let denoised = strip_noise(&unmarked);
    let acronyms = join_dotted_acronyms(&denoised);
    let numbered = normalize_numbers(&acronyms, language);
    collapse_punct(&numbered)
}

/// `10 000` is one number in French, and with a narrow or no-break space in Spanish, German and
/// Portuguese too. English and Greek do not write it so, and their index stays as it was.
fn join_spaced_groups<'a>(text: &'a str, language: Option<&str>) -> Cow<'a, str> {
    let plain = language == Some("fr");
    let groups =
        |ch: char| matches!(ch, '\u{a0}' | '\u{202f}' | '\u{2009}') || (plain && ch == ' ');
    if !matches!(language, Some("es" | "de" | "fr" | "pt")) || !text.contains(groups) {
        return Cow::Borrowed(text);
    }
    let chars: Vec<char> = text.chars().collect();
    let digit = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
    let mut out = String::with_capacity(text.len());
    let mut run = 0;
    for (i, ch) in chars.iter().enumerate() {
        // One to three digits before the space and exactly three after it.
        if groups(*ch) && (1..=3).contains(&run) && (1..=3).all(|k| digit(i + k)) && !digit(i + 4) {
            run = 0;
            continue;
        }
        run = if ch.is_ascii_digit() { run + 1 } else { 0 };
        out.push(*ch);
    }
    Cow::Owned(out)
}

fn strip_invisibles(text: &str) -> String {
    text.chars()
        .filter(|ch| {
            let c = *ch as u32;
            if matches!(c, 0x202A..=0x202E | 0x2066..=0x2069) {
                return false;
            }
            if matches!(
                c,
                0x200B | 0x200C | 0x200D | 0x2060 | 0xFEFF | 0x00AD | 0x180E
            ) {
                return false;
            }
            if ch.is_control() && *ch != '\n' && *ch != '\t' && *ch != '\r' {
                return false;
            }
            true
        })
        .collect()
}

fn case_fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'ς' | 'Σ' => out.push('σ'),
            'ß' => out.push_str("ss"),
            'œ' | 'Œ' => out.push_str("oe"),
            'æ' | 'Æ' => out.push_str("ae"),
            'İ' => out.push('i'),
            _ => {
                for lower in ch.to_lowercase() {
                    if lower == 'ς' {
                        out.push('σ');
                    } else {
                        out.push(lower);
                    }
                }
            }
        }
    }
    out
}

fn drop_marks(text: &str) -> String {
    let nfd: String = text.nfd().collect();
    let mut filtered = String::with_capacity(nfd.len());
    for ch in nfd.chars() {
        if canonical_combining_class(ch) == 0 {
            filtered.push(ch);
        }
    }
    compose_nfc(&filtered)
}

fn compose_nfc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.nfc() {
        out.push(ch);
    }
    // `compose` is imported so a future pairwise pass can use it; NFC iterator is enough here.
    let _ = compose;
    out
}

fn join_dotted_acronyms(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some((joined, next)) = take_acronym(&chars, i) {
            out.push_str(&joined);
            i = next;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn take_acronym(chars: &[char], start: usize) -> Option<(String, usize)> {
    if start > 0 && chars[start - 1].is_alphanumeric() {
        return None;
    }
    let mut i = start;
    let mut letters = String::new();
    let mut pairs = 0usize;
    while i + 1 < chars.len() && chars[i].is_alphabetic() && chars[i + 1] == '.' {
        letters.push(chars[i]);
        i += 2;
        pairs += 1;
    }
    if pairs >= 2 {
        if i < chars.len() && chars[i].is_alphanumeric() {
            return None;
        }
        Some((letters, i))
    } else {
        None
    }
}

fn normalize_numbers(text: &str, language: Option<&str>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let (token, next) = take_number(&chars, i, language);
            out.push_str(&token);
            i = next;
        } else if chars[i] == '%' {
            i += 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn take_number(chars: &[char], start: usize, language: Option<&str>) -> (String, usize) {
    let mut i = start;
    let mut raw = String::new();
    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == ',') {
        raw.push(chars[i]);
        i += 1;
    }
    while raw.ends_with('.') || raw.ends_with(',') {
        raw.pop();
        i -= 1;
    }
    (rewrite_number(&raw, language), i)
}

fn rewrite_number(raw: &str, language: Option<&str>) -> String {
    let has_dot = raw.contains('.');
    let has_comma = raw.contains(',');
    if has_dot && has_comma {
        return mixed_separators(raw);
    }
    if !has_dot && !has_comma {
        return raw.to_string();
    }
    let sep = if has_dot { '.' } else { ',' };
    let parts: Vec<&str> = raw.split(sep).collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()))
    {
        return raw.replace(['.', ','], "");
    }
    if parts.len() >= 3 && parts[1..].iter().all(|part| part.len() == 3) {
        return parts.concat();
    }
    if parts.len() == 2 {
        let left = parts[0];
        let right = parts[1];
        if right.len() == 3 && left.len() <= 3 {
            if is_decimal_ambiguous(sep, language) {
                return format!("{left}p{right}");
            }
            return format!("{left}{right}");
        }
        return format!("{left}p{right}");
    }
    parts.concat()
}

fn mixed_separators(raw: &str) -> String {
    let last_dot = raw.rfind('.');
    let last_comma = raw.rfind(',');
    match (last_dot, last_comma) {
        (Some(dot), Some(comma)) if dot > comma => {
            let (head, tail) = raw.split_at(dot);
            format!("{}p{}", head.replace(['.', ','], ""), &tail[1..])
        }
        (Some(dot), Some(comma)) if comma > dot => {
            let (head, tail) = raw.split_at(comma);
            format!("{}p{}", head.replace(['.', ','], ""), &tail[1..])
        }
        _ => raw.replace(['.', ','], ""),
    }
}

/// A single separator followed by exactly three digits (`1.000`, `1,000`) is ambiguous.
/// English transcripts read `1.000` as a decimal. Greek transcripts read both `1.000` and
/// `1,000` as one thousand: speech services often write Greek numbers with English grouping,
/// and a Greek decimal with exactly three places is rare in speech. Golden rows pin this.
fn is_decimal_ambiguous(sep: char, language: Option<&str>) -> bool {
    matches!((sep, language), ('.', Some("en")))
}

fn collapse_punct(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_space = true;
    for ch in text.chars() {
        let mapped = unify_punct(ch);
        if mapped.is_whitespace() || is_collapsed_punct(mapped) {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

fn unify_punct(ch: char) -> char {
    match ch {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{2032}' | '`' | '´' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{00AB}' | '\u{00BB}' | '\u{2033}' => '"',
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
        | '\u{2212}' => '-',
        '\u{037E}' => ';',
        _ => ch,
    }
}

fn is_collapsed_punct(ch: char) -> bool {
    matches!(
        ch,
        '.' | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | '"'
            | '\''
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '/'
            | '\\'
            | '|'
            | '…'
            | '·'
            | '•'
            | '—'
            | '–'
            | '«'
            | '»'
            | '“'
            | '”'
            | '‘'
            | '’'
    )
}

/// Split normalized text into tokens (already whitespace-separated).
pub fn tokens(normalized: &str) -> Vec<String> {
    normalized
        .split_whitespace()
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}
