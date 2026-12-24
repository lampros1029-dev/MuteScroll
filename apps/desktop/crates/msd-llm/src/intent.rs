//! Question intents. D34 override: whole-transcript summaries ARE in v1, so a summary request
//! runs map-reduce over the whole transcript instead of top-k passages.
//! Also: which transcript a question names (§3.11), and the follow-up retrieval rule (§3.14).

use msd_normalize::noise::is_stopword;
use msd_normalize::{normalize_text, tokens};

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

const DEICTIC: &[&str] = &[
    "it",
    "that",
    "this",
    "those",
    "these",
    "they",
    "them",
    "he",
    "she",
    "αυτο",
    "αυτα",
    "εκεινο",
    "εκεινοσ",
    "εκεινη",
    "το ιδιο",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskIntent {
    Question,
    Summary,
}

/// Lower case, Greek tonos and dialytika dropped, final sigma folded.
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
            other => other,
        })
        .collect()
}

pub fn is_summary_intent(question: &str) -> bool {
    classify_intent(question) == AskIntent::Summary
}

pub fn classify_intent(question: &str) -> AskIntent {
    let folded = fold(question);
    if SUMMARY_MARKERS.iter().any(|marker| folded.contains(marker)) {
        AskIntent::Summary
    } else {
        AskIntent::Question
    }
}

fn content_tokens(text: &str) -> Vec<String> {
    tokens(&normalize_text(text, None))
        .into_iter()
        .filter(|token| !is_stopword(token, None))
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
        for (open, close) in [("«", "»"), ("\"", "\""), ("“", "”")] {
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
    let folded = fold(question);
    let words: Vec<String> = folded
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let deictic = DEICTIC.iter().any(|marker| {
        if marker.contains(' ') {
            folded.contains(marker)
        } else {
            words.iter().any(|w| w == marker)
        }
    });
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
