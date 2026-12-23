//! Greek/English normalizer, `NORMALIZER_V = 1`.
//! The same function runs on index text and on queries. Display text is never altered.

pub mod lang;
pub mod noise;
pub mod normalize;
pub mod stem;

use msd_types::{Normalizer, NORMALIZER_V};

pub use lang::detect_language;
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
}
