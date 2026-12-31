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
use crate::engine::{answer_request, AnswerScope, Engine, PassageWindow, QuestionJob, RerankJob};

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

fn chat_scope(
    previous_question: Option<&str>,
    libraries: Option<Vec<String>>,
    transcript_id: Option<&str>,
    tier: &str,
    shared_only: bool,
) -> AnswerScope {
    let (max_sources, window) = tier_scope(tier);
    AnswerScope {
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
    }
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
        let scope = chat_scope(
            previous_question,
            libraries,
            transcript_id,
            tier,
            shared_only,
        );
        self.retrieve_for_answer(question, &scope)
    }

    /// The reading of the question itself for [`Engine::answer_context`], to run without the
    /// engine's lock before [`Engine::answer_rerank_job`]. It is a patient one: an answer that
    /// goes by words alone can miss what the talks say in other words, or in another language.
    pub fn answer_question_job(
        &self,
        question: &str,
        previous_question: Option<&str>,
    ) -> Option<QuestionJob> {
        let scope = chat_scope(previous_question, None, None, "t2", false);
        self.question_job(&answer_request(question, &scope), true)
    }

    /// The reranker's reading for [`Engine::answer_context`] with the same arguments, to run
    /// without the engine's lock first. `None` when there is no reranker.
    pub fn answer_rerank_job(
        &self,
        question: &str,
        previous_question: Option<&str>,
        libraries: Option<Vec<String>>,
        transcript_id: Option<&str>,
        tier: &str,
        shared_only: bool,
    ) -> Option<RerankJob> {
        let scope = chat_scope(
            previous_question,
            libraries,
            transcript_id,
            tier,
            shared_only,
        );
        self.rerank_job(&answer_request(question, &scope))
    }

    /// Every chunk of one transcript in order, numbered 1..n, with the transcript's details.
    pub fn summary_parts(
        &self,
        transcript_id: &str,
    ) -> Result<(Transcript, Vec<AnswerSource>), String> {
        let passages = self.all_chunks(transcript_id)?;
        let row = self
            .read()?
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
            .read()?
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

    /// An hour-long talk pasted as one paragraph: 900 sentences without a line break, with two
    /// facts far apart.
    fn pasted_talk() -> String {
        (0..900)
            .map(|i| match i {
                300 => "The bakery raised its prices to 3.20 euros in March.".to_string(),
                700 => "Later the bakery lowered its prices again to 2.90 euros.".to_string(),
                _ => format!("Remark {i} is about gardens, rivers and long walks in autumn."),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_talk_pasted_as_one_paragraph_gives_passages_not_the_whole_talk() {
        use msd_index::chunk::estimate_tokens;

        let mut engine = Engine::new();
        let body = pasted_talk();
        engine.import_bytes("talk.txt", body.as_bytes()).unwrap();
        let id = engine.summary_candidates(None).unwrap().remove(0).id;
        let tokens = |text: &str| estimate_tokens(text, Some("en"));
        assert!(tokens(&body) > 10_000);

        // Answers: the sources hold the facts and stay near the window's budget.
        let scope = AnswerScope::default();
        let context = engine
            .retrieve_for_answer("What happened to the bakery prices?", &scope)
            .unwrap();
        assert!(!context.refuse);
        let all: String = context.sources.iter().map(|s| s.text.as_str()).collect();
        assert!(
            all.contains("3.20 euros in March"),
            "{} tokens",
            tokens(&all)
        );
        assert!(all.contains("2.90 euros"));
        for source in &context.sources {
            assert!(
                tokens(&source.text) <= scope.window.token_budget + 20,
                "{} tokens in one source",
                tokens(&source.text)
            );
            // Quotes are the talk's own words.
            for line in source.quote.lines() {
                let said = line.trim_start_matches(source.timestamp.as_str()).trim();
                assert!(said.len() > 40 && body.contains(said), "{line}");
            }
        }

        // One passage around the hit.
        let hit = engine.search("bakery prices March").results.remove(0);
        let passage = engine
            .get_passage(&hit.id, PassageWindow::default())
            .unwrap();
        assert!(passage.text.contains("3.20 euros in March"));
        assert!(tokens(&passage.text) <= 620, "{}", tokens(&passage.text));
        assert!(passage.quote.len() <= passage.text.len());

        // Summaries: every part once, together about as long as the talk.
        let (_, parts) = engine.summary_parts(&id).unwrap();
        assert!(parts.len() > 20);
        let total: usize = parts.iter().map(|p| p.text.len()).sum();
        assert!(total < body.len() + parts.len() * 20, "{total} characters");
        for i in [0, 299, 300, 701, 899] {
            let needle = if i == 300 {
                "raised its prices".to_string()
            } else {
                format!("Remark {i} is")
            };
            let holding = parts.iter().filter(|p| p.text.contains(&needle)).count();
            assert_eq!(holding, 1, "{needle}");
        }
    }

    /// Sources for a question about one transcript, on a mid-range PC.
    fn about(engine: &Engine, question: &str, transcript_id: &str) -> Vec<AnswerSource> {
        engine
            .answer_context(question, None, None, Some(transcript_id), "t2", false)
            .unwrap()
            .sources
    }

    #[test]
    fn asking_about_one_transcript_puts_the_best_passage_first() {
        use msd_index::chunk::estimate_tokens;

        // Every line shares words with the question; the one that answers it comes near the end.
        // The other words differ from line to line, or near-equal passages would fold into one.
        let word = |n: u32| {
            let n = n.wrapping_mul(2_654_435_761) >> 12;
            let part =
                |k: u32| ["ka", "lo", "mi", "ru", "te", "so", "ba", "ne"][(n >> k & 7) as usize];
            [part(0), part(3), part(6), part(9)].concat()
        };
        let line = |i: u32| {
            if i == 170 {
                "In the end the bakery raised its bread prices to 3.20 euros in March.".to_string()
            } else {
                let words: Vec<String> = (0..9).map(|k| word(i * 9 + k)).collect();
                format!("At the bakery the bread {}.", words.join(" "))
            }
        };
        let timed: String = (0..180)
            .map(|i| format!("[{:02}:{:02}] {}\n", i * 10 / 60, i * 10 % 60, line(i)))
            .collect();
        let pasted: Vec<String> = (0..180).map(line).collect();
        for (name, body) in [("timed.txt", timed), ("pasted.txt", pasted.join(" "))] {
            let mut engine = Engine::new();
            engine.import_bytes(name, body.as_bytes()).unwrap();
            let id = engine.summary_candidates(None).unwrap().remove(0).id;
            let sources = about(&engine, "What are the bakery bread prices in March?", &id);
            let tokens = |text: &str| estimate_tokens(text, Some("en"));
            // The best hit is in the first source, and on its own it fits the smallest prompt.
            assert!(sources[0].best_quote.contains("3.20 euros"), "{name}");
            assert!(tokens(&sources[0].best_quote) <= 400, "{name}");
            // No source takes the space of all the others: three passages each at most.
            for source in &sources {
                let size = tokens(&source.quote);
                assert!(size <= 3 * 320, "{name} [{}]: {size} tokens", source.n);
            }
        }
    }

    #[test]
    fn a_quote_from_a_long_timed_paragraph_has_its_own_time() {
        let paragraph: String = (0..60)
            .map(|i| match i {
                40 => "The bakery raised its prices to 3.20 euros in March. ".to_string(),
                _ => format!("Remark {i} is about gardens, rivers and long walks. "),
            })
            .collect();
        let body = format!("[10:00] {paragraph}\n[15:00] Thank you for listening today.\n");
        let mut engine = Engine::new();
        engine.import_bytes("talk.txt", body.as_bytes()).unwrap();
        let id = engine.summary_candidates(None).unwrap().remove(0).id;
        let hit = engine.search("bakery prices March").results.remove(0);
        assert!(hit.start_ms.unwrap() > 600_000, "inside the paragraph");
        let source = about(&engine, "What happened to the bakery prices?", &id).remove(0);
        assert!(source.quote.contains("3.20 euros"));
        assert!(source.start_ms < hit.start_ms, "context comes before it");
        assert!(
            source.quote.starts_with(&hit.timestamp),
            "{} in {}",
            hit.timestamp,
            source.quote
        );
    }

    #[test]
    fn words_said_twice_are_taken_from_where_the_passage_is() {
        // "Thank you very much." opens and closes the long paragraph, and the last passage that
        // touches it is the closing one with the start of the next paragraph.
        let mut first = String::from("Thank you very much.");
        for i in 0..60 {
            first.push_str(&format!(
                " Remark {i} is about gardens, rivers and long walks."
            ));
        }
        first.push_str(" Thank you very much.");
        let body = format!("[00:00] {first}\n[10:00] Now the questions from the audience.\n");
        let mut engine = Engine::new();
        engine.import_bytes("talk.txt", body.as_bytes()).unwrap();
        let id = engine.summary_candidates(None).unwrap().remove(0).id;
        let (_, parts) = engine.summary_parts(&id).unwrap();
        let last = parts.last().unwrap();
        assert!(last.text.contains("questions from the audience"));
        assert!(!last.text.contains("Remark 0 is"), "{}", last.text);
        let opening = parts
            .iter()
            .filter(|p| p.text.contains("Remark 0 is"))
            .count();
        assert_eq!(opening, 1);
    }
}
