//! Answer language: the chatbot setting, or the question's language when the setting is `auto`.

use msd_normalize::lang::{detect_latin, greek_letter_ratio};
use msd_types::api::AnswerSource;

pub use msd_types::Lang;

/// Language of a question or an answer, or `None` when its words do not tell ("OKR 2026"), or
/// when it is a language the app does not answer in. Citations and numbers do not count.
pub fn detect_known(text: &str) -> Option<Lang> {
    if greek_letter_ratio(text) > 0.3 {
        return Some(Lang::El);
    }
    detect_latin(text).and_then(Lang::from_code)
}

/// [`detect_known`], with English for a text that does not tell.
pub fn detect(text: &str) -> Lang {
    detect_known(text).unwrap_or(Lang::En)
}

/// The language a question is answered in: the chatbot's `answer_language` (`auto` or a code),
/// else the question's own, else the language of the app. In a Greek app, a question without a
/// Greek letter stays English, as people there mix the two.
pub fn resolve(setting: &str, question: &str, app: Lang) -> Lang {
    Lang::from_code(setting)
        .or_else(|| detect_known(question))
        .unwrap_or(match app {
            Lang::El => Lang::En,
            other => other,
        })
}

/// Share of a question's content words that a passage must have to lend it its language.
const SHARED_WORDS: f64 = 0.6;
/// Passages read for the language of a question.
const PASSAGES_READ: usize = 3;

/// [`resolve`] with the passages found for the question, best first. A question of a few
/// keywords ("tirada larga de 32 kilómetros") does not tell its language; when its words are
/// those of the best passage, it is answered in the language of that passage.
pub fn resolve_with(setting: &str, question: &str, app: Lang, passages: &[AnswerSource]) -> Lang {
    if let Some(told) = Lang::from_code(setting).or_else(|| detect_known(question)) {
        return told;
    }
    let of = |p: &AnswerSource| p.language.as_deref().and_then(Lang::from_code);
    // Without a Greek letter a question is not Greek, whatever it finds.
    let Some(found) = passages.first().and_then(of).filter(|l| *l != Lang::El) else {
        return resolve(setting, question, app);
    };
    let code = Some(found.code());
    let mut asked = crate::focus::words(question, code);
    // Numbers are alike in every language.
    asked.retain(|w| !w.chars().any(char::is_numeric));
    let read: Vec<String> = passages
        .iter()
        .take(PASSAGES_READ)
        .filter(|p| of(p) == Some(found))
        .flat_map(|p| crate::focus::words(&p.text, code))
        .collect();
    let shared = asked.iter().filter(|w| read.contains(w)).count();
    let same_words = shared >= 2 && shared as f64 >= SHARED_WORDS * asked.len() as f64;
    if same_words || msd_normalize::lang::leans_to(question, found.code()) {
        found
    } else {
        resolve(setting, question, app)
    }
}

/// True when a text has enough letters to judge its language.
pub fn judgeable(text: &str) -> bool {
    text.chars().filter(|ch| ch.is_alphabetic()).count() >= 12
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_languages_of_the_app() {
        assert_eq!(detect("Τι είπαν για την τιμή;"), Lang::El);
        assert_eq!(detect("What did they say about pricing?"), Lang::En);
        assert_eq!(detect("Τι είπε ο Speaker 1 για το MuteScroll;"), Lang::El);
        assert_eq!(detect("¿Qué dijeron sobre el precio?"), Lang::Es);
        assert_eq!(detect("Was haben sie über den Preis gesagt?"), Lang::De);
        assert_eq!(detect("Qu'ont-ils dit sur le prix ?"), Lang::Fr);
        assert_eq!(detect("O que disseram sobre o preço?"), Lang::Pt);
        assert_eq!(detect_known("OKR 2026"), None);
        assert_eq!(detect("OKR 2026"), Lang::En);
        assert_eq!(detect_known("予算について何と言いましたか"), None);
    }

    #[test]
    fn auto_follows_the_question_and_fixed_settings_win() {
        assert_eq!(resolve("auto", "Πού το είπαν;", Lang::En), Lang::El);
        assert_eq!(resolve("auto", "Where was it said?", Lang::El), Lang::En);
        assert_eq!(resolve("auto", "¿Dónde lo dijeron?", Lang::En), Lang::Es);
        assert_eq!(resolve("en", "Πού το είπαν;", Lang::El), Lang::En);
        assert_eq!(resolve("el", "Where was it said?", Lang::En), Lang::El);
        assert_eq!(resolve("de", "Where was it said?", Lang::En), Lang::De);
        assert_eq!(resolve("", "Where?", Lang::Es), Lang::En);
    }

    fn passage(language: &str, text: &str) -> AnswerSource {
        AnswerSource {
            n: 1,
            language: Some(language.into()),
            text: text.into(),
            ..AnswerSource::default()
        }
    }

    #[test]
    fn keywords_are_answered_in_the_language_of_the_passage_they_match() {
        let es = passage(
            "es",
            "La tirada más larga fue de treinta y dos kilómetros, y me dolía la rodilla.",
        );
        let fr = passage("fr", "La publicité payante n'a rien donné : six abonnés.");
        let en = passage("en", "The annual plan costs less than twelve monthly ones.");
        let el = passage("el", "Το budget για το marketing είναι μικρό.");
        for (question, app, found, want) in [
            ("tirada larga 32 kilómetros", Lang::En, &es, Lang::Es),
            ("tirada larga de 32 kilómetros", Lang::El, &es, Lang::Es),
            ("publicite payante resultat", Lang::En, &fr, Lang::Fr),
            ("annual plan costs", Lang::De, &en, Lang::En),
            // Not its words: the language of the app.
            ("marathon knee pain", Lang::En, &es, Lang::En),
            ("OKR 2026", Lang::De, &fr, Lang::De),
            ("marketing budget", Lang::De, &el, Lang::De),
            // A question that tells its language keeps it.
            ("What was the tirada larga?", Lang::En, &es, Lang::En),
        ] {
            let got = resolve_with("auto", question, app, std::slice::from_ref(found));
            assert_eq!(got, want, "{question}");
        }
        assert_eq!(
            resolve_with("de", "tirada larga 32 kilómetros", Lang::En, &[es]),
            Lang::De
        );
        assert_eq!(resolve_with("auto", "OKR", Lang::Pt, &[]), Lang::Pt);
    }

    #[test]
    fn a_question_that_does_not_tell_follows_the_app() {
        assert_eq!(resolve("auto", "OKR 2026?", Lang::De), Lang::De);
        assert_eq!(resolve("auto", "OKR 2026?", Lang::En), Lang::En);
        assert_eq!(resolve("auto", "OKR 2026?", Lang::El), Lang::En);
    }
}
