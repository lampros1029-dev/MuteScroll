//! Caption noise stripped from index text only. Display text is never altered.

/// Language-tagged noise tokens from plan section 3.3.
pub const NOISE_TOKENS: &[&str] = &[
    "[music]",
    "[applause]",
    "[laughter]",
    "[μουσικη]",
    "[χειροκροτηματα]",
    "[γελια]",
    "♪",
    "♫",
    ">>",
    "(inaudible)",
    "(μη ακουστο)",
];

/// English stopwords (~function words). Used only when ≥ 3 content tokens remain.
pub const STOPWORDS_EN: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "if", "then", "else", "when", "at", "by", "for", "with",
    "about", "against", "between", "into", "through", "during", "before", "after", "above",
    "below", "to", "from", "up", "down", "in", "out", "on", "off", "over", "under", "again",
    "further", "once", "here", "there", "all", "any", "both", "each", "few", "more", "most",
    "other", "some", "such", "no", "nor", "not", "only", "own", "same", "so", "than", "too",
    "very", "can", "will", "just", "don", "should", "now", "of", "is", "are", "was", "were", "be",
    "been", "being", "have", "has", "had", "do", "does", "did", "doing", "would", "could", "ought",
    "i", "me", "my", "we", "our", "you", "your", "he", "him", "his", "she", "her", "it", "its",
    "they", "them", "their", "this", "that", "these", "those", "am", "as", "until", "while",
    "because", "how", "what", "which", "who", "whom", "why", "where",
];

/// Greek stopwords after accent folding.
pub const STOPWORDS_EL: &[&str] = &[
    "ο",
    "η",
    "το",
    "οι",
    "τα",
    "του",
    "της",
    "των",
    "τον",
    "την",
    "τους",
    "τις",
    "ενα",
    "μια",
    "ενας",
    "και",
    "η",
    "αλλα",
    "αν",
    "οταν",
    "για",
    "με",
    "σε",
    "απο",
    "προς",
    "κατα",
    "μετα",
    "πριν",
    "πανω",
    "κατω",
    "μεσα",
    "εξω",
    "παλι",
    "εδω",
    "εκει",
    "ολοι",
    "ολες",
    "ολα",
    "καθε",
    "αλλος",
    "αλλη",
    "αλλο",
    "καποιος",
    "καποια",
    "καποιο",
    "τιποτα",
    "κατι",
    "οχι",
    "ναι",
    "μην",
    "δεν",
    "θα",
    "να",
    "ας",
    "ειμαι",
    "εισαι",
    "ειναι",
    "ειμαστε",
    "ειστε",
    "ημουν",
    "ηταν",
    "εχω",
    "εχεις",
    "εχει",
    "εχουμε",
    "εχετε",
    "εχουν",
    "αυτος",
    "αυτη",
    "αυτο",
    "αυτοι",
    "αυτες",
    "αυτα",
    "αυτου",
    "αυτης",
    "αυτων",
    "μου",
    "σου",
    "μας",
    "σας",
    "εγω",
    "εσυ",
    "εμεις",
    "εσεις",
    "τι",
    "ποιος",
    "ποια",
    "ποιο",
    "πως",
    "που",
    "γιατι",
    "ποτε",
    "οπως",
    "οτι",
    "πως",
    "δηλαδη",
    "ακομα",
    "ακομη",
    "ηδη",
    "μονο",
    "πολυ",
    "πιο",
    "λιγο",
    "επισης",
    "ομως",
    "λοιπον",
    "αρα",
    "ενω",
    "ειτε",
    "ουτε",
    "μητε",
    "χωρις",
    "μεταξυ",
    "ανα",
    "δια",
    "περι",
    "υπερ",
    "υπο",
];

pub fn is_stopword(token: &str, language: Option<&str>) -> bool {
    match language {
        Some("el") => STOPWORDS_EL.iter().any(|word| *word == token),
        Some("en") => STOPWORDS_EN.iter().any(|word| *word == token),
        _ => {
            STOPWORDS_EN.iter().any(|word| *word == token)
                || STOPWORDS_EL.iter().any(|word| *word == token)
        }
    }
}

/// Remove caption-noise markers from already-normalized index text.
pub fn strip_noise(normalized: &str) -> String {
    let mut out = normalized.to_string();
    for token in NOISE_TOKENS {
        out = replace_ci(&out, token);
    }
    collapse_ws(&out)
}

fn replace_ci(haystack: &str, needle: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let lower = haystack.to_lowercase();
    let needle_lower = needle.to_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut rest = haystack;
    let mut rest_lower = lower.as_str();
    while let Some(at) = rest_lower.find(&needle_lower) {
        out.push_str(&rest[..at]);
        out.push(' ');
        let skip = needle_lower.len();
        rest = &rest[at + skip..];
        rest_lower = &rest_lower[at + skip..];
    }
    out.push_str(rest);
    out
}

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
