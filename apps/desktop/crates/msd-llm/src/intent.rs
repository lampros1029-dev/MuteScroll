//! Detect summary and whole-library intents. D34 override: whole-transcript summaries ARE in v1.

const SUMMARY_MARKERS: &[&str] = &[
    "summarize",
    "summary",
    "overview",
    "list all",
    "list every",
    "what topics",
    "περίληψη",
    "περιληψη",
    "σύνοψη",
    "συνοψη",
    "συνόψισε",
    "συνοψισε",
    "όλα τα θέματα",
    "ολα τα θεματα",
    "ποια θέματα",
    "ποια θεματα",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskIntent {
    Question,
    Summary,
}

pub fn is_summary_intent(question: &str) -> bool {
    classify_intent(question) == AskIntent::Summary
}

pub fn classify_intent(question: &str) -> AskIntent {
    let lowered = question.to_lowercase();
    if SUMMARY_MARKERS
        .iter()
        .any(|marker| lowered.contains(marker))
    {
        AskIntent::Summary
    } else {
        AskIntent::Question
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_english_and_greek_summaries() {
        assert!(is_summary_intent("Please summarize this transcript"));
        assert!(is_summary_intent("Κάνε μια περίληψη"));
        assert!(!is_summary_intent("Where did they mention pricing?"));
        assert_eq!(classify_intent("Give me an overview"), AskIntent::Summary);
        assert_eq!(
            classify_intent("Where did they mention pricing?"),
            AskIntent::Question
        );
    }
}
