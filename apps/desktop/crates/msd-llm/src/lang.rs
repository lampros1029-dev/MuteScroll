//! Answer language: the chatbot setting, or the question's language when the setting is `auto`.
//! v1 answers in English or Greek, so a Greek-letter ratio is enough (no language model needed).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    El,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::El => "el",
        }
    }

    /// Name used inside the (English) system prompt.
    pub fn prompt_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::El => "Greek",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim().to_ascii_lowercase().get(..2) {
            Some("en") => Some(Self::En),
            Some("el") => Some(Self::El),
            _ => None,
        }
    }
}

fn is_greek_letter(ch: char) -> bool {
    matches!(ch, '\u{0370}'..='\u{03FF}' | '\u{1F00}'..='\u{1FFF}')
}

/// Share of letters that are Greek (0.0 when the text has no letters).
pub fn greek_ratio(text: &str) -> f64 {
    let mut letters = 0usize;
    let mut greek = 0usize;
    for ch in text.chars().filter(|ch| ch.is_alphabetic()) {
        letters += 1;
        if is_greek_letter(ch) {
            greek += 1;
        }
    }
    if letters == 0 {
        0.0
    } else {
        greek as f64 / letters as f64
    }
}

/// Language of a question or an answer. Citations, numbers and model names do not count.
pub fn detect(text: &str) -> Lang {
    if greek_ratio(text) > 0.3 {
        Lang::El
    } else {
        Lang::En
    }
}

/// Resolve a chatbot `answer_language` setting (`auto`, `en`, `el`) for one question.
pub fn resolve(setting: &str, question: &str) -> Lang {
    Lang::from_code(setting).unwrap_or_else(|| detect(question))
}

/// True when a text has enough letters to judge its language.
pub fn judgeable(text: &str) -> bool {
    text.chars().filter(|ch| ch.is_alphabetic()).count() >= 12
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_greek_and_english() {
        assert_eq!(detect("Τι είπαν για την τιμή;"), Lang::El);
        assert_eq!(detect("What did they say about pricing?"), Lang::En);
        assert_eq!(detect("Τι είπε ο Speaker 1 για το MuteScroll;"), Lang::El);
    }

    #[test]
    fn auto_follows_the_question_and_fixed_settings_win() {
        assert_eq!(resolve("auto", "Πού το είπαν;"), Lang::El);
        assert_eq!(resolve("auto", "Where was it said?"), Lang::En);
        assert_eq!(resolve("en", "Πού το είπαν;"), Lang::En);
        assert_eq!(resolve("el", "Where was it said?"), Lang::El);
        assert_eq!(resolve("", "Where?"), Lang::En);
    }
}
