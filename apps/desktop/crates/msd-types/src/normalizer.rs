//! Shared Normalizer trait. Agreed on day 1 of Phase 2.
//! The same function runs on index text and on queries. Display text is never altered.

pub trait Normalizer {
    fn normalize(&self, text: &str) -> String;

    /// Language-aware normalize. Default ignores language (ambiguous thousands stay thousands).
    fn normalize_for_lang(&self, text: &str, _language: Option<&str>) -> String {
        self.normalize(text)
    }
}
