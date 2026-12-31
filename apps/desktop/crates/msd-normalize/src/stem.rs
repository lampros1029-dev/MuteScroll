//! Stem column: Greek-script tokens → Snowball-like Greek; Latin → Porter2 English when the
//! transcript language is `en` or unknown, a light stemmer for Spanish, German, French and
//! Portuguese. Other tokens stay unchanged.

use crate::lang::is_greek_script_token;
use crate::stem_latin;

pub fn stem_token(token: &str, language: Option<&str>) -> String {
    if token.is_empty() {
        return String::new();
    }
    if token.chars().all(|ch| ch.is_ascii_digit() || ch == 'p') {
        return token.to_string();
    }
    if is_greek_script_token(token) {
        return stem_greek(token);
    }
    if !token.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return token.to_string();
    }
    match language {
        None | Some("en" | "und") => porter2(token),
        Some("es") => stem_latin::spanish(token),
        Some("de") => stem_latin::german(token),
        Some("fr") => stem_latin::french(token),
        Some("pt") => stem_latin::portuguese(token),
        Some(_) => token.to_string(),
    }
}

pub fn stem_all(tokens: &[String], language: Option<&str>) -> Vec<String> {
    tokens
        .iter()
        .map(|token| stem_token(token, language))
        .collect()
}

/// Compact Greek suffix stripper aligned with Snowball Greek after accent folding.
/// `οικονομια` / `οικονομιας` both become `οικονομ`.
fn stem_greek(word: &str) -> String {
    let mut chars: Vec<char> = word.chars().collect();
    if chars.len() < 3 {
        return word.to_string();
    }
    const SUFFIXES: &[&str] = &[
        "ομαστε",
        "ιομαστε",
        "εστε",
        "ουσατε",
        "ουσαν",
        "ουνται",
        "ουνταν",
        "ηθηκαν",
        "ηθηκε",
        "ωντας",
        "οντας",
        "ουν",
        "ουνε",
        "αμε",
        "ατε",
        "ανε",
        "ηκα",
        "ηκε",
        "ηκαν",
        "οτητα",
        "οτητεσ",
        "οτητων",
        "οτητεσ",
        "ικοσ",
        "ικη",
        "ικο",
        "ικου",
        "ικησ",
        "ικων",
        "ικουσ",
        "ικεσ",
        "ικα",
        "ισμοσ",
        "ισμου",
        "ισμο",
        "ισμοι",
        "ισμων",
        "ωση",
        "ωσεισ",
        "ωσεωσ",
        "ωσεων",
        "ια",
        "ιασ",
        "ιων",
        "ιεσ",
        "εισ",
        "εωσ",
        "εων",
        "ουσ",
        "ου",
        "ων",
        "οσ",
        "ησ",
        "ασ",
        "εσ",
        "οι",
        "αισ",
        "ουσ",
        "α",
        "ο",
        "η",
        "ι",
        "ε",
        "ω",
        "υ",
    ];
    for suffix in SUFFIXES {
        let suf: Vec<char> = suffix.chars().collect();
        if chars.len() > suf.len() + 2 && chars.ends_with(&suf) {
            chars.truncate(chars.len() - suf.len());
            break;
        }
    }
    chars.into_iter().collect()
}

/// Porter2 English stemmer (Snowball English). ASCII letters only.
fn porter2(word: &str) -> String {
    let mut w = word.to_ascii_lowercase();
    if w.len() <= 2 {
        return w;
    }
    if let Some(stripped) = w.strip_prefix('\'') {
        w = stripped.to_string();
    }
    w = step0(&w);
    w = step1a(&w);
    w = step1b(&w);
    w = step1c(&w);
    w = step2(&w);
    w = step3(&w);
    w = step4(&w);
    step5(&w)
}

fn step0(w: &str) -> String {
    for suffix in ["'s'", "'s", "'"] {
        if let Some(stem) = w.strip_suffix(suffix) {
            return stem.to_string();
        }
    }
    w.to_string()
}

fn step1a(w: &str) -> String {
    if let Some(stem) = w.strip_suffix("sses") {
        return format!("{stem}ss");
    }
    if let Some(stem) = w.strip_suffix("ied").or_else(|| w.strip_suffix("ies")) {
        return if stem.len() > 1 {
            format!("{stem}i")
        } else {
            format!("{stem}ie")
        };
    }
    if w.ends_with("ss") || w.ends_with("us") {
        return w.to_string();
    }
    if let Some(stem) = w.strip_suffix('s') {
        if stem.chars().any(|ch| is_vowel(ch, false)) {
            return stem.to_string();
        }
    }
    w.to_string()
}

fn step1b(w: &str) -> String {
    for suffix in ["eedly", "eed"] {
        if let Some(stem) = w.strip_suffix(suffix) {
            if region1(stem).is_empty() {
                return w.to_string();
            }
            return format!("{stem}ee");
        }
    }
    for suffix in ["ingly", "edly", "ing", "ed"] {
        if let Some(stem) = w.strip_suffix(suffix) {
            if !contains_vowel(stem) {
                continue;
            }
            let mut next = stem.to_string();
            if next.ends_with("at") || next.ends_with("bl") || next.ends_with("iz") {
                next.push('e');
                return next;
            }
            if ends_double(&next) && !matches!(next.chars().last(), Some('l' | 's' | 'z')) {
                next.pop();
                return next;
            }
            if is_short_word(&next) {
                next.push('e');
            }
            return next;
        }
    }
    w.to_string()
}

fn step1c(w: &str) -> String {
    if w.len() > 2 && (w.ends_with('y') || w.ends_with('Y')) {
        let mut chars: Vec<char> = w.chars().collect();
        let prev = chars[chars.len() - 2];
        if !is_vowel(prev, false) {
            chars.pop();
            chars.push('i');
            return chars.into_iter().collect();
        }
    }
    w.to_string()
}

fn step2(w: &str) -> String {
    const PAIRS: &[(&str, &str)] = &[
        ("ization", "ize"),
        ("ational", "ate"),
        ("fulness", "ful"),
        ("ousness", "ous"),
        ("iveness", "ive"),
        ("tional", "tion"),
        ("biliti", "ble"),
        ("lessli", "less"),
        ("entli", "ent"),
        ("ation", "ate"),
        ("alism", "al"),
        ("aliti", "al"),
        ("ousli", "ous"),
        ("iviti", "ive"),
        ("fulli", "ful"),
        ("enci", "ence"),
        ("anci", "ance"),
        ("abli", "able"),
        ("izer", "ize"),
        ("ator", "ate"),
        ("alli", "al"),
        ("bli", "ble"),
        ("ogi", "og"),
        ("li", ""),
    ];
    replace_r1(w, PAIRS)
}

fn step3(w: &str) -> String {
    const PAIRS: &[(&str, &str)] = &[
        ("ational", "ate"),
        ("tional", "tion"),
        ("alize", "al"),
        ("icate", "ic"),
        ("iciti", "ic"),
        ("ical", "ic"),
        ("ful", ""),
        ("ness", ""),
    ];
    let mut next = replace_r1(w, PAIRS);
    if let Some(stem) = next.strip_suffix("ative") {
        if r2_contains(w, "ative") {
            next = stem.to_string();
        }
    }
    next
}

fn step4(w: &str) -> String {
    const SUFFIXES: &[&str] = &[
        "ement", "ance", "ence", "able", "ible", "ment", "ant", "ent", "ism", "ate", "iti", "ous",
        "ive", "ize", "ion", "al", "er", "ic",
    ];
    for suffix in SUFFIXES {
        if let Some(stem) = w.strip_suffix(suffix) {
            if *suffix == "ion" && !(stem.ends_with('s') || stem.ends_with('t')) {
                continue;
            }
            if r2_of(w).len() + suffix.len() <= w.len()
                && w.len() - suffix.len() >= w.len() - r2_of(w).len()
            {
                if in_r2(w, suffix.len()) {
                    return stem.to_string();
                }
            } else if in_r2(w, suffix.len()) {
                return stem.to_string();
            }
        }
    }
    w.to_string()
}

fn step5(w: &str) -> String {
    if let Some(stem) = w.strip_suffix('e') {
        if in_r2(w, 1) || (in_r1(w, 1) && !ends_short_syllable(stem)) {
            return stem.to_string();
        }
    }
    if w.ends_with("ll") && in_r2(w, 1) {
        return w[..w.len() - 1].to_string();
    }
    w.to_string()
}

fn replace_r1(w: &str, pairs: &[(&str, &str)]) -> String {
    for (suffix, repl) in pairs {
        if let Some(stem) = w.strip_suffix(suffix) {
            if in_r1(w, suffix.len()) {
                if *suffix == "ogi" && !stem.ends_with('l') {
                    continue;
                }
                if *suffix == "li" {
                    let valid = matches!(
                        stem.chars().last(),
                        Some('c' | 'd' | 'e' | 'g' | 'h' | 'k' | 'm' | 'n' | 'r' | 't')
                    );
                    if !valid {
                        continue;
                    }
                }
                return format!("{stem}{repl}");
            }
        }
    }
    w.to_string()
}

fn is_vowel(ch: char, prev_vowel: bool) -> bool {
    matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u') || (ch == 'y' && !prev_vowel)
}

fn contains_vowel(w: &str) -> bool {
    let mut prev = false;
    for ch in w.chars() {
        if is_vowel(ch, prev) {
            return true;
        }
        prev = matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u');
    }
    false
}

fn region1(w: &str) -> &str {
    let bytes = w.as_bytes();
    let mut i = 0;
    let mut prev_v = false;
    while i < bytes.len() {
        let v = is_vowel(bytes[i] as char, prev_v);
        if prev_v && !v {
            return &w[i + 1..];
        }
        prev_v = v;
        i += 1;
    }
    ""
}

fn r1_of(w: &str) -> &str {
    if w.starts_with("gener") || w.starts_with("commun") || w.starts_with("arsen") {
        // Porter2 exceptions: R1 starts after "gener", "commun" or "arsen".
        let skip = if w.starts_with("commun") { 6 } else { 5 };
        if w.len() > skip {
            return &w[skip..];
        }
    }
    region1(w)
}

fn r2_of(w: &str) -> &str {
    region1(r1_of(w))
}

fn in_r1(w: &str, suffix_len: usize) -> bool {
    w.len().saturating_sub(suffix_len) >= w.len() - r1_of(w).len()
}

fn in_r2(w: &str, suffix_len: usize) -> bool {
    w.len().saturating_sub(suffix_len) >= w.len() - r2_of(w).len()
}

fn r2_contains(w: &str, suffix: &str) -> bool {
    in_r2(w, suffix.len())
}

fn ends_double(w: &str) -> bool {
    let chars: Vec<char> = w.chars().collect();
    chars.len() >= 2 && chars[chars.len() - 1] == chars[chars.len() - 2]
}

fn is_short_word(w: &str) -> bool {
    r1_of(w).is_empty() && ends_short_syllable(w)
}

fn ends_short_syllable(w: &str) -> bool {
    let chars: Vec<char> = w.chars().collect();
    if chars.len() < 2 {
        return chars.len() == 1 && is_vowel(chars[0], false);
    }
    if chars.len() == 2 {
        return is_vowel(chars[0], false) && !is_vowel(chars[1], true);
    }
    let n = chars.len();
    !is_vowel(chars[n - 1], false)
        && is_vowel(chars[n - 2], false)
        && !is_vowel(chars[n - 3], false)
        && !matches!(chars[n - 1], 'w' | 'x' | 'y')
}
