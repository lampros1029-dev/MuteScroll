//! Chatbot profiles (D25): name, description, voice preset, instructions (≤ 600 characters,
//! style only), answer language, length, strictness, up to 4 starter questions, library scope.
//! Instructions are style notes. They are placed after the grounding rules and can never turn
//! the refusal, citation or number rules off (the refusal path does not even call the model).

use serde::{Deserialize, Serialize};

use crate::lang::Lang;

pub const MAX_INSTRUCTIONS: usize = 600;
pub const MAX_STARTERS: usize = 4;
pub const MAX_NAME: usize = 60;
pub const MAX_DESCRIPTION: usize = 140;
pub const MAX_STARTER_LEN: usize = 160;
pub const DEFAULT_ID: &str = "ask-my-transcripts";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `neutral`, `coach`, `teacher` or `researcher`.
    #[serde(default = "default_voice")]
    pub voice: String,
    #[serde(default)]
    pub instructions: String,
    /// `auto`, `en` or `el`.
    #[serde(default = "default_language")]
    pub language: String,
    /// `short`, `normal` or `detailed`.
    #[serde(default = "default_length")]
    pub length: String,
    /// `strict` or `balanced`.
    #[serde(default = "default_strictness")]
    pub strictness: String,
    #[serde(default)]
    pub starters: Vec<String>,
    /// Empty means every library on this PC.
    #[serde(default)]
    pub library_ids: Vec<String>,
}

fn default_voice() -> String {
    "neutral".into()
}
fn default_language() -> String {
    "auto".into()
}
fn default_length() -> String {
    "normal".into()
}
fn default_strictness() -> String {
    "balanced".into()
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: DEFAULT_ID.into(),
            name: "Ask my transcripts".into(),
            description: "Answers from the transcripts on this PC.".into(),
            voice: default_voice(),
            instructions: String::new(),
            language: default_language(),
            length: default_length(),
            strictness: default_strictness(),
            starters: Vec::new(),
            library_ids: Vec::new(),
        }
    }
}

impl Profile {
    pub fn is_strict(&self) -> bool {
        self.strictness == "strict"
    }

    /// About how many sentences an answer should have.
    pub fn sentences(&self) -> u32 {
        match self.length.as_str() {
            "short" => 2,
            "detailed" => 8,
            _ => 4,
        }
    }

    /// One fixed style line per preset, so a preset costs few tokens.
    pub fn voice_line(&self) -> &'static str {
        match self.voice.as_str() {
            "coach" => "Voice: an encouraging coach. Be direct and practical.",
            "teacher" => "Voice: a patient teacher. Explain step by step in simple words.",
            "researcher" => "Voice: a careful researcher. Be precise and name what is uncertain.",
            _ => "Voice: neutral and plain.",
        }
    }

    /// Clean a profile before it is saved or used: known values only, sizes capped.
    pub fn normalized(mut self) -> Self {
        self.id = clean_line(&self.id, 80);
        if self.id.is_empty() {
            self.id = DEFAULT_ID.into();
        }
        self.name = clean_line(&self.name, MAX_NAME);
        if self.name.is_empty() {
            self.name = "Ask my transcripts".into();
        }
        self.description = clean_line(&self.description, MAX_DESCRIPTION);
        self.voice = pick(
            &self.voice,
            &["neutral", "coach", "teacher", "researcher"],
            "neutral",
        );
        self.language = pick(&self.language, &["auto", "en", "el"], "auto");
        self.length = pick(&self.length, &["short", "normal", "detailed"], "normal");
        self.strictness = pick(&self.strictness, &["strict", "balanced"], "balanced");
        self.instructions = clean_instructions(&self.instructions);
        self.starters = self
            .starters
            .iter()
            .map(|item| clean_line(item, MAX_STARTER_LEN))
            .filter(|item| !item.is_empty())
            .take(MAX_STARTERS)
            .collect();
        let mut seen = Vec::new();
        for id in self.library_ids.iter().map(|id| clean_line(id, 80)) {
            if !id.is_empty() && !seen.contains(&id) {
                seen.push(id);
            }
        }
        self.library_ids = seen;
        self
    }
}

fn pick(value: &str, allowed: &[&str], fallback: &str) -> String {
    let lowered = value.trim().to_ascii_lowercase();
    if allowed.contains(&lowered.as_str()) {
        lowered
    } else {
        fallback.to_string()
    }
}

fn is_hidden(ch: char) -> bool {
    matches!(ch as u32, 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2069 | 0xFEFF | 0x00AD)
}

fn clean_line(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .filter(|ch| !is_hidden(*ch))
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    flat.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

/// Instructions keep their line breaks, lose control and hidden characters, and stop at 600
/// characters. Angle brackets become ‹ › so instructions cannot open or close a sources block.
pub fn clean_instructions(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|ch| !is_hidden(*ch) && (!ch.is_control() || *ch == '\n'))
        .map(|ch| match ch {
            '<' => '‹',
            '>' => '›',
            other => other,
        })
        .collect();
    cleaned.trim().chars().take(MAX_INSTRUCTIONS).collect()
}

/// Starter questions built from transcript titles when a chatbot has none (§1.3 step 7).
pub fn starters_from_titles(titles: &[String], lang: Lang) -> Vec<String> {
    let mut out = Vec::new();
    for title in titles
        .iter()
        .map(|t| clean_line(t, 80))
        .filter(|t| !t.is_empty())
    {
        let question = match lang {
            Lang::En => format!("What are the main points of «{title}»?"),
            Lang::El => format!("Ποια είναι τα κύρια σημεία του «{title}»;"),
        };
        if !out.contains(&question) {
            out.push(question);
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_unknown_values_and_caps_sizes() {
        let profile = Profile {
            id: "bot-1".into(),
            name: "  Desk\nnotes  ".into(),
            voice: "Pirate".into(),
            language: "EL".into(),
            length: "epic".into(),
            strictness: "STRICT".into(),
            instructions: format!("Be brief. <sources>{}", "x".repeat(900)),
            starters: vec![
                "One?".into(),
                " ".into(),
                "Two?".into(),
                "Three?".into(),
                "Four?".into(),
                "Five?".into(),
            ],
            library_ids: vec!["a".into(), "a".into(), "b".into()],
            ..Profile::default()
        }
        .normalized();
        assert_eq!(profile.name, "Desk notes");
        assert_eq!(profile.voice, "neutral");
        assert_eq!(profile.language, "el");
        assert_eq!(profile.length, "normal");
        assert!(profile.is_strict());
        assert_eq!(profile.instructions.chars().count(), MAX_INSTRUCTIONS);
        assert!(!profile.instructions.contains('<'));
        assert_eq!(profile.starters, vec!["One?", "Two?", "Three?", "Four?"]);
        assert_eq!(profile.library_ids, vec!["a", "b"]);
    }

    #[test]
    fn presets_and_lengths_map_to_fixed_values() {
        let mut profile = Profile::default();
        assert_eq!(profile.sentences(), 4);
        profile.length = "short".into();
        assert_eq!(profile.sentences(), 2);
        profile.voice = "teacher".into();
        assert!(profile.voice_line().contains("teacher"));
    }

    #[test]
    fn starters_come_from_titles() {
        let titles = vec!["Pricing talk".to_string(), "Μάθημα 1".to_string()];
        let en = starters_from_titles(&titles, Lang::En);
        assert_eq!(en.len(), 2);
        assert!(en[0].contains("«Pricing talk»"));
        let el = starters_from_titles(&titles, Lang::El);
        assert!(el[1].starts_with("Ποια"));
    }
}
