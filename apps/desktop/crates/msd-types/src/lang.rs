//! The languages the app speaks: its interface, its own messages and the answers it writes.
//! Transcripts can be in any language; their codes stay plain strings.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lang {
    #[default]
    En,
    El,
    Es,
    De,
    Fr,
    /// Portuguese, in Brazilian spelling.
    Pt,
}

impl Lang {
    /// In the order the app lists them.
    pub const ALL: [Lang; 6] = [Lang::En, Lang::El, Lang::Es, Lang::De, Lang::Fr, Lang::Pt];

    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::El => "el",
            Self::Es => "es",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Pt => "pt",
        }
    }

    /// Name used inside the (English) system prompt.
    pub fn prompt_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::El => "Greek",
            Self::Es => "Spanish",
            Self::De => "German",
            Self::Fr => "French",
            Self::Pt => "Portuguese",
        }
    }

    /// `pt`, `pt-BR` and `PT_br` all give Portuguese; other languages give `None`.
    pub fn from_code(code: &str) -> Option<Self> {
        let code = code.trim().to_ascii_lowercase();
        let primary = code.split(['-', '_']).next().unwrap_or_default();
        Self::ALL.into_iter().find(|lang| lang.code() == primary)
    }

    /// The language of a stored setting; anything unknown is English.
    pub fn of(code: &str) -> Self {
        Self::from_code(code).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_regions_do_not_matter() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_code(lang.code()), Some(lang));
        }
        assert_eq!(Lang::from_code("pt-BR"), Some(Lang::Pt));
        assert_eq!(Lang::from_code("PT_pt"), Some(Lang::Pt));
        assert_eq!(Lang::from_code("de-AT"), Some(Lang::De));
        assert_eq!(Lang::from_code("english"), None);
        assert_eq!(Lang::from_code("auto"), None);
        assert_eq!(Lang::from_code(""), None);
        assert_eq!(Lang::of("xx"), Lang::En);
    }
}
