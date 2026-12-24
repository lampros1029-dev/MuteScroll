//! Engine side of local answers and summaries (lane L3).
//!
//! - [`Engine::answer_context`]: retrieval for one chat question with the tier's source count
//!   and window size (§3.12, §4.5), through [`Engine::retrieve_for_answer`].
//! - [`Engine::summary_parts`]: every chunk of one transcript in order, numbered 1..n, for the
//!   map-reduce summary (D34), through [`Engine::all_chunks`].
//! - [`Engine::summary_candidates`]: transcripts a summary request can be about.
//!
//! The answer itself (prompt, streaming, checks, labels) lives in `msd-llm`.

use msd_types::api::{AnswerContext, AnswerSource, Transcript};

use crate::cite_hit::answer_source_from_passage;
use crate::engine::{AnswerScope, Engine, PassageWindow};

/// Phase 1 flag kept for callers: local answers are on (they degrade when no model is ready).
pub fn answers_enabled() -> bool {
    true
}

/// Sources and window size per tier code (`t1`, `t2`, `t3`): 4 × 300, 6 × 450, 8 × 600
/// estimated tokens. The prompt packer then fits them to the model's exact token counts.
pub fn tier_scope(tier: &str) -> (usize, PassageWindow) {
    let (sources, tokens) = match tier {
        "t1" => (4, 300),
        "t3" => (8, 600),
        _ => (6, 450),
    };
    (
        sources,
        PassageWindow {
            context_seconds: 45,
            token_budget: tokens,
        },
    )
}

impl Engine {
    /// Numbered sources for one chat question. A short follow-up is searched together with
    /// `previous_question`. `transcript_id` limits the search to one transcript ("Ask about this
    /// transcript"); `libraries` to a chatbot's libraries (`None` = every library);
    /// `shared_only` to libraries shared with assistants (the MCP `ask` tool).
    pub fn answer_context(
        &self,
        question: &str,
        previous_question: Option<&str>,
        libraries: Option<Vec<String>>,
        transcript_id: Option<&str>,
        tier: &str,
        shared_only: bool,
    ) -> Result<AnswerContext, String> {
        let (max_sources, window) = tier_scope(tier);
        let scope = AnswerScope {
            libraries: libraries.filter(|list| !list.is_empty()),
            transcript_id: transcript_id
                .filter(|id| !id.trim().is_empty())
                .map(str::to_string),
            shared_only,
            previous_question: previous_question
                .filter(|q| !q.trim().is_empty())
                .map(str::to_string),
            max_sources,
            window,
            max_per_transcript: Some(3),
        };
        self.retrieve_for_answer(question, &scope)
    }

    /// Every chunk of one transcript in order, numbered 1..n, with the transcript's details.
    pub fn summary_parts(
        &self,
        transcript_id: &str,
    ) -> Result<(Transcript, Vec<AnswerSource>), String> {
        let passages = self.all_chunks(transcript_id)?;
        let row = self
            .store()?
            .transcript_row(transcript_id)?
            .ok_or_else(|| "This transcript is no longer in your library.".to_string())?;
        let parts = passages
            .iter()
            .enumerate()
            .map(|(i, passage)| answer_source_from_passage(i as u32 + 1, passage))
            .collect();
        Ok((transcript_from_row(row), parts))
    }

    /// Transcripts on this PC (or in one library, by id), ordered by title.
    pub fn summary_candidates(&self, library_id: Option<&str>) -> Result<Vec<Transcript>, String> {
        Ok(self
            .store()?
            .list_rows(library_id)?
            .into_iter()
            .map(transcript_from_row)
            .collect())
    }
}

fn transcript_from_row(row: msd_index::TranscriptRow) -> Transcript {
    Transcript {
        id: row.id,
        title: row.title,
        language: row.language,
        creator: row.creator,
        duration_s: row.duration_s,
        source_url: row.source_url,
        job_id: row.job_id,
        source_format: row.source_format,
        method: row.method,
        status: row.status,
        segment_count: row.segment_count,
        chunk_count: row.chunk_count,
        added_at: row.added_at,
        injection_flag: row.injection_flag,
        ..Transcript::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk() -> String {
        let mut body = String::from("# Pricing talk\n");
        for i in 0..40u32 {
            let line = if i == 20 {
                "Speaker 1: The price is 20 euros per seat for small teams.".to_string()
            } else {
                format!("Speaker 2: Filler line number {i} about the weather and travel plans.")
            };
            body.push_str(&format!(
                "[{:02}:{:02}] {line}\n",
                (i * 10) / 60,
                (i * 10) % 60
            ));
        }
        body
    }

    #[test]
    fn tier_scopes_follow_the_plan() {
        assert_eq!(tier_scope("t1").0, 4);
        assert_eq!(tier_scope("t1").1.token_budget, 300);
        assert_eq!(tier_scope("t2").0, 6);
        assert_eq!(tier_scope("t3").1.token_budget, 600);
        assert_eq!(tier_scope("unknown").0, 6);
        assert!(answers_enabled());
    }

    #[test]
    fn answer_context_and_summary_parts() {
        let mut engine = Engine::new();
        engine.import_bytes("talk.txt", talk().as_bytes()).unwrap();
        let ctx = engine
            .answer_context("What is the price per seat?", None, None, None, "t1", false)
            .unwrap();
        assert!(!ctx.refuse);
        assert!(ctx.sources.len() <= 4);
        assert_eq!(ctx.sources[0].n, 1);
        assert!(ctx.sources[0].text.contains("20 euros per seat"));

        let candidates = engine.summary_candidates(None).unwrap();
        assert_eq!(candidates.len(), 1);
        let id = candidates[0].id.clone();
        let scoped = engine
            .answer_context("price", None, None, Some(&id), "t2", false)
            .unwrap();
        assert!(scoped.sources.iter().all(|s| s.transcript_id == id));

        let (transcript, parts) = engine.summary_parts(&id).unwrap();
        assert_eq!(transcript.id, id);
        assert!(!parts.is_empty());
        assert!(parts.iter().enumerate().all(|(i, p)| p.n as usize == i + 1));
        let joined = parts
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(joined.matches("Filler line number").count(), 39);
        assert!(joined.contains("20 euros per seat"));
        assert!(engine.summary_parts("tr_missing").is_err());
    }
}
