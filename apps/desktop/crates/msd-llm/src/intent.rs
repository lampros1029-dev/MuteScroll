//! Question intents. D34 override: whole-transcript summaries ARE in v1, so a summary request
//! runs map-reduce over the whole transcript instead of top-k passages.
//! Also: which transcript a question names (§3.11), and the follow-up retrieval rule (§3.14).

use msd_normalize::noise::{is_stopword, refers_back};
use msd_normalize::{normalize_text, tokens};

use crate::lang::{self, Lang};

/// Folded (lower case, Greek accents dropped, final sigma as σ) markers.
const SUMMARY_MARKERS: &[&str] = &[
    "summarize",
    "summarise",
    "summary",
    "sum up",
    "overview",
    "recap",
    "main points",
    "key points",
    "tl;dr",
    "list all",
    "list every",
    "what topics",
    "περιληψη",
    "συνοψη",
    "συνοψισε",
    "συνοψιζε",
    "ανακεφαλαιωση",
    "κυρια σημεια",
    "βασικα σημεια",
    "ολα τα θεματα",
    "ποια θεματα",
];

/// The same in Spanish, Portuguese, German and French. Read only at the start of a word, and
/// not in an English or Greek question: "when did they resume the project" asks for no summary.
const OTHER_SUMMARY_MARKERS: &[&str] = &[
    // Spanish and Portuguese
    "resumen",
    "resume el",
    "resume la",
    "resume este",
    "resume esta",
    "resume los",
    "resume las",
    "resume lo",
    "resumir",
    "resumeme",
    "resumelo",
    "resumela",
    "resuma",
    "resumo",
    "sintesis",
    "sintese",
    "puntos principales",
    "puntos clave",
    "ideas principales",
    "que temas",
    "todos los temas",
    "pontos principais",
    "principais pontos",
    "pontos chave",
    "pontos-chave",
    "ideias principais",
    "quais temas",
    "quais assuntos",
    "que assuntos",
    "todos os temas",
    "todos os assuntos",
    // German
    "zusammenfass",
    "fasse das",
    "fasse die",
    "fasse den",
    "fasse mir",
    "fasse bitte",
    "fasse es",
    "fass das",
    "fass die",
    "fass den",
    "fass mir",
    "fass bitte",
    "fass es",
    "fassen sie",
    "uberblick",
    "hauptpunkte",
    "kernpunkte",
    "wichtigsten punkte",
    "kernaussagen",
    "welche themen",
    "alle themen",
    // French
    "resumer",
    "resumez",
    "un resume",
    "le resume",
    "resume le",
    "resume l'",
    "resume ce",
    "resume moi",
    "resume-moi",
    "resume de",
    "resume du",
    "synthese",
    "points principaux",
    "principaux points",
    "points cles",
    "points essentiels",
    "idees principales",
    "quels sujets",
    "quels themes",
    "tous les sujets",
    "tous les themes",
    "vue d'ensemble",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskIntent {
    Question,
    Summary,
}

/// Lower case, Greek tonos and dialytika dropped, final sigma folded, Latin accents dropped,
/// `ß` as `ss`, one kind of apostrophe.
pub fn fold(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|ch| match ch {
            'ά' => 'α',
            'έ' => 'ε',
            'ή' => 'η',
            'ί' | 'ϊ' | 'ΐ' => 'ι',
            'ό' => 'ο',
            'ύ' | 'ϋ' | 'ΰ' => 'υ',
            'ώ' => 'ω',
            'ς' => 'σ',
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            '\u{2019}' => '\'',
            other => other,
        })
        .collect::<String>()
        .replace('ß', "ss")
        .replace('œ', "oe")
}

pub fn is_summary_intent(question: &str) -> bool {
    classify_intent(question) == AskIntent::Summary
}

/// The language a summary request is in: what its words say, else English for "Recap" or
/// "Summary", else `None`.
pub fn summary_language(question: &str) -> Option<Lang> {
    let folded = fold(question);
    lang::detect_known(question).or_else(|| {
        SUMMARY_MARKERS
            .iter()
            .any(|marker| folded.contains(marker))
            .then_some(Lang::En)
    })
}

pub fn classify_intent(question: &str) -> AskIntent {
    let folded = fold(question);
    let starts_a_word = |marker: &str| {
        folded.match_indices(marker).any(|(at, _)| {
            !folded[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        })
    };
    let language = lang::detect_known(question);
    // "Résumé" alone, or in a question that is French, is a summary; "resume tips" is about a CV.
    let resume = || {
        folded.trim_matches(|ch: char| !ch.is_alphanumeric()) == "resume"
            || (language == Some(Lang::Fr) && starts_a_word("resume"))
    };
    if SUMMARY_MARKERS.iter().any(|marker| folded.contains(marker))
        || (!matches!(language, Some(Lang::En | Lang::El))
            && (OTHER_SUMMARY_MARKERS.iter().any(|m| starts_a_word(m)) || resume()))
    {
        AskIntent::Summary
    } else {
        AskIntent::Question
    }
}

/// The language of a text when it is one with its own word lists: neither English nor Greek.
fn other_language(text: &str) -> Option<&'static str> {
    lang::detect_known(text)
        .filter(|lang| !matches!(lang, Lang::En | Lang::El))
        .map(Lang::code)
}

/// The words of a text that carry its meaning. English and Greek function words are read
/// together, as people mix the two.
fn content_tokens(text: &str) -> Vec<String> {
    let own = other_language(text);
    tokens(&normalize_text(text, own))
        .into_iter()
        .filter(|token| !is_stopword(token, own))
        .collect()
}

/// The transcript a question names: a «quoted» or "quoted" title, else the title whose content
/// words mostly (≥ 60%) appear in the question. Longest match wins.
pub fn match_title<'a>(question: &str, titles: &'a [(String, String)]) -> Option<&'a str> {
    let folded_question = fold(question);
    let mut quoted: Option<(&'a str, usize)> = None;
    for (id, title) in titles {
        let folded_title = fold(title.trim());
        if folded_title.chars().count() < 3 {
            continue;
        }
        for (open, close) in [
            ("«", "»"),
            ("« ", " »"),
            ("«\u{a0}", "\u{a0}»"),
            ("«\u{202f}", "\u{202f}»"),
            ("\"", "\""),
            ("“", "”"),
            ("„", "“"),
            ("‚", "‘"),
        ] {
            let needle = format!("{open}{folded_title}{close}");
            if folded_question.contains(&needle)
                && quoted.is_none_or(|(_, len)| folded_title.len() > len)
            {
                quoted = Some((id.as_str(), folded_title.len()));
            }
        }
    }
    if let Some((id, _)) = quoted {
        return Some(id);
    }
    let question_tokens = content_tokens(question);
    let mut best: Option<(&'a str, f64, usize)> = None;
    for (id, title) in titles {
        let title_tokens = content_tokens(title);
        if title_tokens.is_empty() {
            continue;
        }
        let found = title_tokens
            .iter()
            .filter(|token| question_tokens.contains(token))
            .count();
        let share = found as f64 / title_tokens.len() as f64;
        if share >= 0.6
            && best.is_none_or(|(_, s, n)| share > s || (share == s && title_tokens.len() > n))
        {
            best = Some((id.as_str(), share, title_tokens.len()));
        }
    }
    best.map(|(id, _, _)| id)
}

/// Chat follow-ups (§3.14): a short question, or one with "it"/"that"/"αυτό", is retrieved
/// together with the previous user question. No model rewriting in v1.
pub fn retrieval_query(question: &str, previous: Option<&str>) -> String {
    let Some(previous) = previous.map(str::trim).filter(|p| !p.is_empty()) else {
        return question.to_string();
    };
    let own = other_language(question);
    let deictic = tokens(&normalize_text(question, own))
        .iter()
        .any(|word| refers_back(word, own));
    if content_tokens(question).len() <= 6 || deictic {
        format!("{previous} {question}")
    } else {
        question.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_summaries_in_the_other_languages() {
        for question in [
            "Hazme un resumen de la charla",
            "¿Cuáles son los puntos principales de «Precios»?",
            "Resume esta transcripción",
            "Fasse das Gespräch zusammen",
            "Kannst du das Transkript zusammenfassen?",
            "Was sind die wichtigsten Punkte?",
            "Résume la réunion",
            "Quels sont les points clés de « Réunion » ?",
            "Fais un résumé de cette transcription",
            "Faça um resumo da conversa",
            "Resume los puntos de la charla",
            "Résumé ?",
            "Résume-moi la vidéo",
            "Quais são os pontos principais?",
        ] {
            assert!(is_summary_intent(question), "{question}");
        }
        for question in [
            "When did they resume the project after the delay?",
            "Presumably the price went up, but when?",
            "resume tips",
            "Best resume format for designers",
            "Πώς γράφω ένα καλό resume;",
            "Wer ist der Verfasser des Buches?",
            "¿Cuánto cuesta el plan anual?",
            "Combien coûte l'abonnement annuel ?",
            "Quanto custa o plano anual?",
        ] {
            assert!(!is_summary_intent(question), "{question}");
        }
    }

    #[test]
    fn follow_ups_are_seen_in_the_other_languages() {
        let previous = Some("¿Qué dijeron del servidor nuevo?");
        let long = "¿Y por qué decidió el equipo técnico comprar eso durante la reunión semanal de marzo pasado?";
        assert!(retrieval_query(long, previous).starts_with("¿Qué dijeron"));
        let unrelated = "¿Por qué decidió el equipo técnico comprar servidores durante la reunión semanal de marzo pasado?";
        assert_eq!(retrieval_query(unrelated, previous), unrelated);
    }

    #[test]
    fn titles_in_german_and_french_quotes_are_found() {
        let titles = vec![
            ("a".to_string(), "Réunion budget".to_string()),
            ("b".to_string(), "Preise für Größen".to_string()),
        ];
        assert_eq!(match_title("Résume « Réunion budget »", &titles), Some("a"));
        assert_eq!(
            match_title("Fasse „Preise für Größen“ zusammen", &titles),
            Some("b")
        );
    }

    #[test]
    fn detects_english_and_greek_summaries() {
        assert!(is_summary_intent("Please summarize this transcript"));
        assert!(is_summary_intent("Κάνε μια περίληψη"));
        assert!(is_summary_intent("ΣΥΝΌΨΙΣΕ το βίντεο"));
        assert!(is_summary_intent(
            "What are the main points of «Pricing talk»?"
        ));
        assert!(!is_summary_intent("Where did they mention pricing?"));
        assert_eq!(classify_intent("Give me an overview"), AskIntent::Summary);
        assert_eq!(
            classify_intent("Where did they mention pricing?"),
            AskIntent::Question
        );
    }

    #[test]
    fn finds_the_named_transcript() {
        let titles = vec![
            ("t1".to_string(), "Pricing talk".to_string()),
            ("t2".to_string(), "Μάθημα οικονομίας".to_string()),
            ("t3".to_string(), "Pricing talk, part two".to_string()),
        ];
        assert_eq!(match_title("Summarize «Pricing talk»", &titles), Some("t1"));
        assert_eq!(
            match_title("Summarize the pricing talk part two", &titles),
            Some("t3")
        );
        assert_eq!(
            match_title("Περίληψη του μαθήματος οικονομίας", &titles),
            None
        );
        assert_eq!(
            match_title("Περίληψη: «Μάθημα οικονομίας»", &titles),
            Some("t2")
        );
        assert_eq!(match_title("Summarize everything", &titles), None);
    }

    #[test]
    fn follow_ups_carry_the_previous_question() {
        assert_eq!(
            retrieval_query("And the price?", Some("What did they say about seats?")),
            "What did they say about seats? And the price?"
        );
        assert_eq!(retrieval_query("And the price?", None), "And the price?");
        let long =
            "Which speaker explained the new yearly plan for small teams in Athens and Patras";
        assert_eq!(retrieval_query(long, Some("Earlier")), long);
        assert!(retrieval_query(
            "Τι είπαν για αυτό το ίδιο θέμα στην αρχή της ομιλίας σήμερα το πρωί",
            Some("Τιμές")
        )
        .starts_with("Τιμές"));
    }
}
