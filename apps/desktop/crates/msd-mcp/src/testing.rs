//! In-memory backend for tests (this crate's, the bridge's end-to-end test, and the app's).

use std::sync::Mutex;

use crate::backend::{
    AskCitation, AskOutcome, AskRequest, BackendError, ChatbotInfo, LibraryBackend, LibraryInfo,
    Passage, SearchOutcome, SearchRequest, SegmentInfo, TranscriptInfo,
};

#[derive(Default)]
pub struct FakeBackend {
    pub libraries: Vec<LibraryInfo>,
    pub transcripts: Vec<TranscriptInfo>,
    /// Transcript id → segments.
    pub segments: Vec<(String, Vec<SegmentInfo>)>,
    pub passages: Vec<Passage>,
    pub chatbots: Vec<ChatbotInfo>,
    /// `None` means the answer model is not ready.
    pub answer: Option<String>,
    pub search_mode: String,
    /// Last search request, for assertions.
    pub last_search: Mutex<Option<SearchRequest>>,
    /// Sleep this long in `search` (deadline tests).
    pub search_delay_ms: u64,
}

impl FakeBackend {
    /// Two libraries (one shared, one private), three transcripts, one chatbot.
    pub fn sample() -> Self {
        let seg = |idx: u32, start: u64, speaker: &str, text: &str| SegmentInfo {
            idx,
            start_ms: Some(start),
            end_ms: Some(start + 8_000),
            speaker: Some(speaker.to_string()),
            text: text.to_string(),
            uncertain_words: Vec::new(),
        };
        let pricing = vec![
            seg(0, 0, "Speaker 1", "Welcome to the show."),
            seg(
                1,
                60_000,
                "Speaker 1",
                "Our pricing starts at 1,000 euros a year.",
            ),
            seg(2, 68_000, "Speaker 2", "That is lower than last year."),
            seg(3, 3_700_000, "Speaker 1", "Thanks for listening."),
        ];
        let greek = vec![seg(
            0,
            5_000,
            "Speaker 1",
            "Η οικονομία της Ελλάδας μεγαλώνει.",
        )];
        let private = vec![seg(0, 0, "Speaker 1", "Private pricing notes.")];
        Self {
            libraries: vec![
                LibraryInfo {
                    id: "lib-work".into(),
                    name: "Work".into(),
                    shared: true,
                    transcripts: 2,
                    total_seconds: 3_800.0,
                    languages: vec!["en".into(), "el".into()],
                    updated_at: Some("2026-12-23T10:00:00Z".into()),
                },
                LibraryInfo {
                    id: "lib-private".into(),
                    name: "Private".into(),
                    shared: false,
                    transcripts: 1,
                    total_seconds: 60.0,
                    languages: vec!["en".into()],
                    updated_at: None,
                },
            ],
            transcripts: vec![
                TranscriptInfo {
                    id: "t-pricing".into(),
                    title: "Pricing call\u{202E}".into(),
                    creator: Some("Studio A".into()),
                    libraries: vec!["lib-work".into()],
                    language: Some("en".into()),
                    duration_seconds: Some(3_720.0),
                    method: Some("captions".into()),
                    added_at: Some("2026-12-20".into()),
                    source_url: Some("https://example.com/watch?v=abc".into()),
                },
                TranscriptInfo {
                    id: "t-greek".into(),
                    title: "Οικονομία".into(),
                    creator: Some("Studio B".into()),
                    libraries: vec!["lib-work".into()],
                    language: Some("el".into()),
                    duration_seconds: Some(60.0),
                    method: None,
                    added_at: None,
                    source_url: None,
                },
                TranscriptInfo {
                    id: "t-private".into(),
                    title: "Private notes".into(),
                    creator: None,
                    libraries: vec!["lib-private".into()],
                    language: Some("en".into()),
                    duration_seconds: Some(60.0),
                    method: None,
                    added_at: None,
                    source_url: None,
                },
            ],
            segments: vec![
                ("t-pricing".into(), pricing),
                ("t-greek".into(), greek),
                ("t-private".into(), private),
            ],
            passages: vec![
                Passage {
                    id: "c-private".into(),
                    transcript_id: "t-private".into(),
                    start_ms: Some(0),
                    end_ms: Some(8_000),
                    seg_from: 0,
                    speaker: Some("Speaker 1".into()),
                    snippet: "Private pricing notes.".into(),
                    uncertain_words: Vec::new(),
                    score: 0.99,
                    link: None,
                },
                Passage {
                    id: "c-pricing-1".into(),
                    transcript_id: "t-pricing".into(),
                    start_ms: Some(60_000),
                    end_ms: Some(76_000),
                    seg_from: 1,
                    speaker: Some("Speaker 1".into()),
                    snippet: "Our pricing starts at 1,000 euros a year.\u{200B}".into(),
                    uncertain_words: vec!["euros".into()],
                    score: 0.9,
                    link: None,
                },
                Passage {
                    id: "c-pricing-0".into(),
                    transcript_id: "t-pricing".into(),
                    start_ms: Some(0),
                    end_ms: Some(8_000),
                    seg_from: 0,
                    speaker: Some("Speaker 1".into()),
                    snippet: "Welcome to the show.".into(),
                    uncertain_words: Vec::new(),
                    score: 0.5,
                    link: None,
                },
                Passage {
                    id: "c-pricing-3".into(),
                    transcript_id: "t-pricing".into(),
                    start_ms: Some(3_700_000),
                    end_ms: Some(3_708_000),
                    seg_from: 3,
                    speaker: None,
                    snippet: "Thanks for listening.".into(),
                    uncertain_words: Vec::new(),
                    score: 0.4,
                    link: None,
                },
                Passage {
                    id: "c-greek".into(),
                    transcript_id: "t-greek".into(),
                    start_ms: Some(5_000),
                    end_ms: Some(13_000),
                    seg_from: 0,
                    speaker: Some("Speaker 1".into()),
                    snippet: "Η οικονομία της Ελλάδας μεγαλώνει.".into(),
                    uncertain_words: Vec::new(),
                    score: 0.3,
                    link: None,
                },
            ],
            chatbots: vec![ChatbotInfo {
                id: "coach".into(),
                name: "Sales coach".into(),
                libraries: Some(vec!["lib-work".into()]),
                instructions: "Be brief.".into(),
            }],
            answer: Some("Pricing starts at 1,000 euros a year [1].".into()),
            search_mode: "hybrid".into(),
            last_search: Mutex::new(None),
            search_delay_ms: 0,
        }
    }
}

impl LibraryBackend for FakeBackend {
    fn libraries(&self) -> Result<Vec<LibraryInfo>, BackendError> {
        Ok(self.libraries.clone())
    }

    fn transcripts(&self) -> Result<Vec<TranscriptInfo>, BackendError> {
        Ok(self.transcripts.clone())
    }

    fn search(&self, request: &SearchRequest) -> Result<SearchOutcome, BackendError> {
        if self.search_delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(self.search_delay_ms));
        }
        if let Ok(mut last) = self.last_search.lock() {
            *last = Some(request.clone());
        }
        let words: Vec<String> = request
            .query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        // Deliberately ignores the library scope: the MCP layer must filter.
        let passages: Vec<Passage> = self
            .passages
            .iter()
            .filter(|p| {
                let text = p.snippet.to_lowercase();
                words.iter().any(|w| text.contains(w.as_str()))
            })
            .take(request.limit)
            .cloned()
            .collect();
        Ok(SearchOutcome {
            confidence: if passages.is_empty() { "none" } else { "high" }.into(),
            passages,
            search_mode: self.search_mode.clone(),
        })
    }

    fn passage(&self, id: &str) -> Result<Option<Passage>, BackendError> {
        Ok(self.passages.iter().find(|p| p.id == id).cloned())
    }

    fn segments(&self, transcript_id: &str) -> Result<Option<Vec<SegmentInfo>>, BackendError> {
        Ok(self
            .segments
            .iter()
            .find(|(id, _)| id == transcript_id)
            .map(|(_, segments)| segments.clone()))
    }

    fn chatbot(&self, id_or_name: &str) -> Result<Option<ChatbotInfo>, BackendError> {
        let wanted = id_or_name.trim().to_lowercase();
        Ok(self
            .chatbots
            .iter()
            .find(|bot| bot.id.to_lowercase() == wanted || bot.name.to_lowercase() == wanted)
            .cloned())
    }

    fn ask(&self, request: &AskRequest) -> Result<AskOutcome, BackendError> {
        let Some(answer) = &self.answer else {
            return Err(BackendError::ModelUnavailable);
        };
        // Cites the private passage too: the MCP layer must drop it.
        let citations = vec![
            AskCitation {
                n: 1,
                passage: self.passages[1].clone(),
            },
            AskCitation {
                n: 2,
                passage: self.passages[0].clone(),
            },
        ];
        Ok(AskOutcome {
            answer: format!("{answer}\u{202E}"),
            citations,
            confidence: "high".into(),
            model: format!("fake-model ({} libraries)", request.libraries.len()),
            note: None,
        })
    }
}
