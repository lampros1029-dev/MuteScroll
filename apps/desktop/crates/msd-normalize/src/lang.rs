//! Transcript language: export `language`, else Greek-letter ratio > 30% → `el`, else English.

/// Detect ISO 639-1 language for a transcript body.
pub fn detect_language(export_language: Option<&str>, text: &str) -> String {
    if let Some(code) = export_language {
        let trimmed = code.trim().to_ascii_lowercase();
        if trimmed.len() >= 2 {
            return trimmed.chars().take(2).collect();
        }
    }
    if greek_letter_ratio(text) > 0.30 {
        "el".to_string()
    } else {
        "en".to_string()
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
