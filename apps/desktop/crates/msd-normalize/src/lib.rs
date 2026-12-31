//! Normalizer for the index and for questions, `NORMALIZER_V = 1`.
//! The same function runs on index text and on queries. Display text is never altered.

pub mod lang;
pub mod noise;
pub mod normalize;
pub mod stem;
mod stem_latin;
pub mod words;

use msd_types::{Normalizer, NORMALIZER_V};

pub use lang::{detect_language, detect_latin, language_of_stored};
pub use normalize::{normalize_text, tokens};
pub use stem::{stem_all, stem_token};

/// Frozen v1 normalizer used by ingest, index, and retrieve.
#[derive(Debug, Default, Clone, Copy)]
pub struct V1Normalizer;

impl V1Normalizer {
    pub const VERSION: u32 = NORMALIZER_V;

    pub fn tokens_and_stems(
        &self,
        text: &str,
        language: Option<&str>,
    ) -> (Vec<String>, Vec<String>) {
        let normalized = self.normalize_for_lang(text, language);
        let toks = tokens(&normalized);
        let stems = stem_all(&toks, language);
        (toks, stems)
    }
}

impl Normalizer for V1Normalizer {
    fn normalize(&self, text: &str) -> String {
        normalize_text(text, None)
    }

    fn normalize_for_lang(&self, text: &str, language: Option<&str>) -> String {
        normalize_text(text, language)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use msd_types::Normalizer;

    #[test]
    fn version_is_one() {
        assert_eq!(V1Normalizer::VERSION, 1);
        assert_eq!(NORMALIZER_V, 1);
    }

    #[test]
    fn greek_accents_and_final_sigma_fold() {
        let n = V1Normalizer;
        assert_eq!(n.normalize("Ελλάδα"), n.normalize("ελλαδα"));
        assert_eq!(n.normalize("ΕΛΛΑΔΑ"), "ελλαδα");
        assert_eq!(n.normalize("προϊόντα"), "προιοντα");
        assert_eq!(n.normalize("τους"), "τουσ");
        assert_eq!(n.normalize("ΤΟΥΣ"), "τουσ");
    }

    #[test]
    fn latin_ligature_and_acronym() {
        let n = V1Normalizer;
        assert_eq!(n.normalize("ﬁ"), "fi");
        assert_eq!(n.normalize("A.I."), "ai");
        assert_eq!(n.normalize("Η.Π.Α."), "ηπα");
        assert_eq!(n.normalize("EQ"), "eq");
    }

    #[test]
    fn numbers_keep_digits() {
        let n = V1Normalizer;
        assert_eq!(n.normalize_for_lang("3,5%", Some("el")), "3p5");
        assert_eq!(n.normalize_for_lang("3.5%", Some("en")), "3p5");
        assert_eq!(n.normalize_for_lang("1.000", Some("el")), "1000");
        assert_eq!(n.normalize_for_lang("1,000", Some("en")), "1000");
        assert_eq!(n.normalize("1.000.000"), "1000000");
        assert_eq!(n.normalize("1,000,000"), "1000000");
        // Display-side rule: the original string is never rewritten by this crate.
        let display = "κόστος 3,5% και 1.000 ευρώ";
        let _ = n.normalize(display);
        assert_eq!(display, "κόστος 3,5% και 1.000 ευρώ");
    }

    #[test]
    fn idempotent() {
        let n = V1Normalizer;
        for sample in [
            "Ελλάδα προϊόντα 3,5%",
            "The AI costs 1,000 dollars.",
            "απ' το 2024",
            "ﬁle A.I. [Music]",
        ] {
            let once = n.normalize(sample);
            let twice = n.normalize(&once);
            assert_eq!(once, twice, "not idempotent for {sample:?}");
        }
    }

    #[test]
    fn greek_stems_match_inflections() {
        let a = stem_token("οικονομια", Some("el"));
        let b = stem_token("οικονομιασ", Some("el"));
        assert_eq!(a, b);
        assert_eq!(a, "οικονομ");
    }

    #[test]
    fn english_porter_stems() {
        assert_eq!(
            stem_token("running", Some("en")),
            stem_token("runs", Some("en"))
        );
        assert_eq!(stem_token("caresses", Some("en")), "caress");
    }

    #[test]
    fn language_from_greek_ratio() {
        assert_eq!(detect_language(None, "Καλημέρα κόσμε από την Αθήνα"), "el");
        assert_eq!(detect_language(None, "Hello from the transcript"), "en");
        assert_eq!(detect_language(Some("el-GR"), "Hello"), "el");
    }

    #[test]
    fn languages_with_the_latin_alphabet_are_told_apart() {
        for (code, texts) in [
            (
                "en",
                &[
                    "What did they say about the budget?",
                    "where was it said",
                    "Who is the man in the war story?",
                    "how much does the pro plan cost per month",
                    "Did Müller mention São Paulo?",
                    "Is it safe to do this in a small flat?",
                    "Which programs use a param or a macron?",
                    "how many posts per week",
                ][..],
            ),
            (
                "es",
                &[
                    "¿Qué dijo Ana sobre el presupuesto?",
                    "que dijo ana sobre el presupuesto",
                    "cuanto cuesta el plan",
                    "¿Cuántos huevos lleva?",
                    "resume los puntos principales de la charla",
                    "¿Por qué subieron los precios?",
                    "por que subieron los precios",
                    "¿QUÉ DIJERON DEL PRECIO?",
                ],
            ),
            (
                "de",
                &[
                    "Was hat Anna über das Budget gesagt?",
                    "wie viel kostet der tarif",
                    "Warum sind die Preise gestiegen?",
                    "Wann beginnt das Projekt?",
                    "Welche Zutaten brauche ich?",
                ],
            ),
            (
                "fr",
                &[
                    "Qu'a dit Anne sur le budget ?",
                    "combien coute l'abonnement",
                    "Pourquoi les prix ont-ils augmenté ?",
                    "Quand commence le projet ?",
                    "C'est quoi l'idée principale ?",
                ],
            ),
            (
                "pt",
                &[
                    "O que a Ana disse sobre o orçamento?",
                    "quanto custa o plano",
                    "Por que os preços subiram?",
                    "Quando começa o projeto?",
                    "por que os precos subiram",
                    "Quais são os pontos principais?",
                ],
            ),
        ] {
            for text in texts {
                assert_eq!(detect_latin(text), Some(code), "{text}");
            }
        }
        // Nothing to go by: the caller decides.
        for text in [
            "OKR 2026",
            "MuteScroll",
            "budget",
            "",
            "42 %",
            "Müller",
            "AI add-on",
        ] {
            assert_eq!(detect_latin(text), None, "{text}");
        }
        // English words that another language spells the same way do not make it that language.
        for text in [
            "car insurance cost",
            "electric car battery range",
            "font size recommendations",
            "war in Ukraine",
            "world war 2",
            "hat sizes",
            "iron man training",
            "solo travel tips",
            "front door repairs",
            "come back later",
            "pour over coffee",
            "ton miles per year",
            "non profit accounting",
            "uber ride cost",
            "vitamin c dosage",
            "t shirt sizes",
            "type o blood",
            "speaker's advice",
            "company's revenue growth",
            "rent a car",
            "leave a comment",
        ] {
            let found = detect_latin(text);
            assert!(found.is_none_or(|l| l == "en"), "{text}: {found:?}");
        }
        for text in [
            "didn't work",
            "why dont people buy",
            "how to open the door",
            "what's the car worth?",
            "they're worth a ton",
        ] {
            assert_eq!(detect_latin(text), Some("en"), "{text}");
        }
        // The same words among others of their own language still count for it.
        for (code, text) in [
            ("de", "War das teuer?"),
            ("de", "War es gut?"),
            ("de", "Was will man damit?"),
            ("de", "Wie geht's weiter?"),
            ("de", "tipps fur anfänger"),
            ("fr", "car il est tard"),
            ("fr", "Comment ça marche ?"),
            ("fr", "l'argent d'abord"),
            ("es", "solo una vez"),
            ("es", "¿Hay descuento?"),
            ("pt", "com quem ele falou"),
        ] {
            assert_eq!(detect_latin(text), Some(code), "{text}");
        }
        for (text, language, leans) in [
            ("budget de départ 145 euros", "fr", true),
            ("maquina de cafe de segunda mano", "es", true),
            ("budget de départ 145 euros", "de", false),
            ("car insurance cost", "fr", false),
            ("no show policy", "es", false),
            ("OKR 2026", "es", false),
        ] {
            assert_eq!(lang::leans_to(text, language), leans, "{text}: {language}");
        }
        // Not one of the languages the app speaks, and not taken for one of them.
        assert_eq!(
            detect_latin("Quanto costa il piano e perché non è più disponibile?"),
            Some("it")
        );
        let turkish = "Toplantıda bütçeyi yüzde on artırmaya karar verdik ve yeni ürünü nisan \
                       ayında çıkaracağız. Müşteriler daha hızlı destek istiyor, bu yüzden iki \
                       kişi daha işe alacağız. Fiyatlar bu yıl değişmeyecek ama gelecek yıl \
                       yeniden bakacağız. Satış ekibi her hafta rapor gönderecek ve sonuçları \
                       birlikte konuşacağız.";
        assert_eq!(detect_latin(turkish), None);
        assert_eq!(detect_language(None, turkish), "en");
    }

    #[test]
    fn numbers_grouped_with_spaces_are_one_number() {
        let n = V1Normalizer;
        for (language, text) in [
            ("fr", "10 000 euros"),
            ("fr", "10\u{202f}000 euros"),
            ("de", "10\u{a0}000 euros"),
            ("de", "10.000 euros"),
            ("es", "10.000 euros"),
            ("pt", "10.000 euros"),
            ("en", "10,000 euros"),
        ] {
            assert_eq!(
                n.normalize_for_lang(text, Some(language)),
                "10000 euros",
                "{language} {text}"
            );
        }
        // Two numbers next to each other stay two, and English keeps its spaces.
        assert_eq!(
            n.normalize_for_lang("en 2024 100 pages", Some("fr")),
            "en 2024 100 pages"
        );
        assert_eq!(n.normalize_for_lang("10 000", Some("en")), "10 000");
        assert_eq!(n.normalize_for_lang("3,5 %", Some("de")), "3p5");
    }

    #[test]
    fn ligatures_and_sharp_s_match_their_plain_spelling() {
        let n = V1Normalizer;
        assert_eq!(n.normalize("cœur"), n.normalize("coeur"));
        assert_eq!(n.normalize("Straße"), n.normalize("STRASSE"));
        assert_eq!(n.normalize("L’équipe"), "l equipe");
    }
}
