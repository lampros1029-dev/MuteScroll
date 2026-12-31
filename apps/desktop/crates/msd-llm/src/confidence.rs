//! Answerability before the model is called (ULTRAPLAN §3.10, in-app chat rules).
//! `none` → localized refusal without a model call. Strict chatbots refuse below `medium`;
//! balanced ones answer from `low` with a low-confidence banner.
//!
//! Until the engine exposes a calibrated floor, the engine's bucket is combined with a lexical
//! check: the share of the question's content terms (normalized, stemmed) found in the best
//! passage. Question filler such as "what did they say about" does not count as a term.

use msd_normalize::noise::is_stopword;
use msd_normalize::{normalize_text, stem_token, tokens};
use msd_types::api::AnswerSource;

use crate::lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    None,
    Low,
    Medium,
    High,
}

impl Confidence {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// Normalized question filler (accents dropped, final sigma folded, as `normalize_text` does).
const FILLER: &[&str] = &[
    "say",
    "said",
    "says",
    "saying",
    "talk",
    "talked",
    "talking",
    "talks",
    "mention",
    "mentioned",
    "mentions",
    "tell",
    "told",
    "discuss",
    "discussed",
    "discusses",
    "speak",
    "spoke",
    "explain",
    "explained",
    "describe",
    "described",
    "think",
    "thought",
    "where",
    "when",
    "what",
    "why",
    "how",
    "who",
    "which",
    "did",
    "does",
    "do",
    "about",
    "transcript",
    "transcripts",
    "video",
    "videos",
    "recording",
    "recordings",
    "anything",
    "something",
    "λεει",
    "λενε",
    "ειπε",
    "ειπαν",
    "ειπωθηκε",
    "αναφερει",
    "αναφερουν",
    "αναφερθηκε",
    "μιλαει",
    "μιλανε",
    "μιλησε",
    "μιλησαν",
    "συζητουν",
    "συζητησαν",
    "εξηγει",
    "εξηγησε",
    "βιντεο",
    "απομαγνητοφωνηση",
    "απομαγνητοφωνησεισ",
    "που",
    "ποτε",
    "τι",
    "γιατι",
    "πωσ",
    "ποιοσ",
    "ποια",
    "ποιο",
    "ποιεσ",
    "σχετικα",
    "για",
    "κατι",
];

/// The same in the other languages of the app, folded.
fn filler(language: Option<&str>) -> &'static [&'static str] {
    match language {
        Some("es") => &[
            "dice",
            "dicen",
            "dijo",
            "dijeron",
            "decir",
            "habla",
            "hablan",
            "hablo",
            "hablaron",
            "menciona",
            "mencionan",
            "menciono",
            "mencionaron",
            "explica",
            "explican",
            "explico",
            "cuenta",
            "conto",
            "piensa",
            "opina",
            "transcripcion",
            "transcripciones",
            "video",
            "videos",
            "grabacion",
            "grabaciones",
            "algo",
            "acerca",
            "charla",
        ],
        Some("de") => &[
            "sagt",
            "sagen",
            "sagte",
            "sagten",
            "gesagt",
            "spricht",
            "sprechen",
            "sprach",
            "gesprochen",
            "redet",
            "reden",
            "erwahnt",
            "erwahnen",
            "erwahnte",
            "erklart",
            "erklaren",
            "erzahlt",
            "erzahlen",
            "denkt",
            "meint",
            "meinte",
            "transkript",
            "transkripte",
            "transkripten",
            "video",
            "videos",
            "aufnahme",
            "aufnahmen",
            "irgendetwas",
        ],
        Some("fr") => &[
            "dit",
            "disent",
            "dire",
            "parle",
            "parlent",
            "parler",
            "mentionne",
            "mentionnent",
            "explique",
            "expliquent",
            "raconte",
            "racontent",
            "pense",
            "pensent",
            "transcription",
            "transcriptions",
            "video",
            "videos",
            "enregistrement",
            "enregistrements",
            "quelque",
            "chose",
            "propos",
            "sujet",
        ],
        Some("pt") => &[
            "diz",
            "dizem",
            "disse",
            "disseram",
            "dizer",
            "fala",
            "falam",
            "falou",
            "falaram",
            "falar",
            "menciona",
            "mencionam",
            "mencionou",
            "mencionaram",
            "explica",
            "explicam",
            "explicou",
            "conta",
            "contou",
            "pensa",
            "acha",
            "transcricao",
            "transcricoes",
            "video",
            "videos",
            "gravacao",
            "gravacoes",
            "algo",
            "respeito",
        ],
        _ => &[],
    }
}

fn content_stems(text: &str, language: Option<&str>) -> Vec<String> {
    let normalized = normalize_text(text, language);
    // English and Greek are read together; the other languages have their own function words.
    let own = language.filter(|code| !matches!(*code, "en" | "el"));
    let own_filler = filler(own);
    let mut out: Vec<String> = Vec::new();
    for token in tokens(&normalized) {
        if token.chars().count() < 2 && !token.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let word = token.as_str();
        if FILLER.contains(&word) || own_filler.contains(&word) || is_stopword(word, own) {
            continue;
        }
        let stem = stem_token(&token, language);
        if !stem.is_empty() && !out.contains(&stem) {
            out.push(stem);
        }
    }
    out
}

/// Content terms of a question (stems).
pub fn question_terms(question: &str) -> Vec<String> {
    let code = lang::detect(question).code();
    content_stems(question, Some(code))
}

/// Share of `terms` found in `text` (1.0 when there are no terms to check).
pub fn coverage(terms: &[String], text: &str, language: Option<&str>) -> f64 {
    if terms.is_empty() {
        return 1.0;
    }
    let language = language
        .map(str::to_string)
        .unwrap_or_else(|| lang::detect(text).code().to_string());
    let found = content_stems(text, Some(&language));
    let hits = terms.iter().filter(|term| found.contains(term)).count();
    hits as f64 / terms.len() as f64
}

fn lexical(question: &str, sources: &[AnswerSource]) -> Confidence {
    let terms = question_terms(question);
    if terms.is_empty() {
        return Confidence::Medium;
    }
    let best = sources
        .iter()
        .map(|source| {
            let text = format!("{} {}", source.title, source.text);
            coverage(&terms, &text, source.language.as_deref())
        })
        .fold(0.0_f64, f64::max);
    if best >= 0.75 {
        Confidence::High
    } else if best >= 0.5 {
        Confidence::Medium
    } else if best > 0.0 {
        Confidence::Low
    } else {
        Confidence::None
    }
}

/// Bucket for one question. `calibrated = true` trusts the engine's floor as it is.
pub fn assess(
    question: &str,
    sources: &[AnswerSource],
    engine: Option<&str>,
    calibrated: bool,
) -> Confidence {
    if sources.is_empty() {
        return Confidence::None;
    }
    let engine = engine.and_then(Confidence::parse);
    if calibrated {
        if let Some(bucket) = engine {
            return bucket;
        }
    }
    let lexical = lexical(question, sources);
    match engine {
        Some(bucket) => bucket.min(lexical),
        None => lexical,
    }
}

/// What the answer path does with a bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Refuse,
    Answer { low_confidence: bool },
}

pub fn decide(confidence: Confidence, strict: bool) -> Decision {
    match confidence {
        Confidence::None => Decision::Refuse,
        Confidence::Low if strict => Decision::Refuse,
        Confidence::Low => Decision::Answer {
            low_confidence: true,
        },
        _ => Decision::Answer {
            low_confidence: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(text: &str, language: &str) -> AnswerSource {
        AnswerSource {
            n: 1,
            transcript_id: "t".into(),
            title: "Talk".into(),
            timestamp: "[00:10]".into(),
            text: text.into(),
            language: Some(language.into()),
            ..AnswerSource::default()
        }
    }

    #[test]
    fn filler_does_not_count_and_terms_are_stemmed() {
        let terms = question_terms("What did they say about the prices?");
        assert_eq!(terms.len(), 1);
        assert_eq!(coverage(&terms, "We kept the price low.", Some("en")), 1.0);
        let terms = question_terms("Where did they talk about costs?");
        assert_eq!(coverage(&terms, "The cost model is new.", Some("en")), 1.0);
        assert_eq!(coverage(&terms, "Weather is unrelated.", Some("en")), 0.0);
    }

    #[test]
    fn greek_questions_match_greek_inflections() {
        let terms = question_terms("Τι είπαν για την οικονομία;");
        assert_eq!(terms.len(), 1);
        assert_eq!(
            coverage(
                &terms,
                "Μιλήσαμε για την πορεία της οικονομίας.",
                Some("el")
            ),
            1.0
        );
    }

    #[test]
    fn buckets_follow_coverage_and_the_engine_floor() {
        let sources = vec![src("We kept the prices low for 3,5% of buyers.", "en")];
        assert_eq!(
            assess(
                "What did they say about prices?",
                &sources,
                Some("high"),
                false
            ),
            Confidence::High
        );
        assert_eq!(
            assess(
                "Where is the weather forecast?",
                &sources,
                Some("high"),
                false
            ),
            Confidence::None
        );
        assert_eq!(
            assess("prices and weather", &sources, Some("high"), false),
            Confidence::Medium
        );
        assert_eq!(
            assess("prices, weather, snow, rain", &sources, Some("high"), false),
            Confidence::Low
        );
        assert_eq!(assess("prices", &[], Some("high"), false), Confidence::None);
        assert_eq!(
            assess("prices", &sources, Some("none"), false),
            Confidence::None
        );
        assert_eq!(
            assess("weather", &sources, Some("medium"), true),
            Confidence::Medium
        );
    }

    #[test]
    fn strict_refuses_below_medium_and_balanced_answers_low_with_a_banner() {
        assert_eq!(decide(Confidence::None, false), Decision::Refuse);
        assert_eq!(decide(Confidence::Low, true), Decision::Refuse);
        assert_eq!(
            decide(Confidence::Low, false),
            Decision::Answer {
                low_confidence: true
            }
        );
        assert_eq!(
            decide(Confidence::Medium, true),
            Decision::Answer {
                low_confidence: false
            }
        );
    }
}
