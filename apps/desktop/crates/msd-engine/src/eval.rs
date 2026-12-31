//! Evaluation entry points for `msd-eval`. Nothing in the app calls them.
//!
//! [`Engine::eval_candidates`] returns what a search starts from: the keyword list, the dense
//! list and their fusion, before reranking, the refusal floor, the per-hit floor,
//! de-duplication, MMR and the per-transcript cap. It runs `Engine::retrieve`, the code
//! `run_search` runs first, so the lists are the engine's own. [`Engine::eval_search`] is
//! `search_with` with a later stage switched off ([`EvalSwitches`]).

use std::collections::HashMap;

use msd_retrieve::floor::FloorFeatures;
use msd_types::api::{SearchQuery, SearchResponse};

use crate::engine::{floor_features, Engine, EvalSwitches};

/// One passage of the keyword list.
#[derive(Debug, Clone, PartialEq)]
pub struct KeywordCandidate {
    /// Passage public id.
    pub id: String,
    pub transcript_id: String,
    /// 1-based place in the keyword list.
    pub rank: u32,
    /// SQLite FTS5 `bm25()` with the sign turned, so higher is better (as the engine sorts it).
    pub bm25: f64,
    /// Share of the query's content stems found in the passage or its title (0 to 1). The
    /// fusion lets this hit vote with it, clamped to 0.05 at the least.
    pub coverage: f64,
}

/// One passage of the dense list.
#[derive(Debug, Clone, PartialEq)]
pub struct DenseCandidate {
    pub id: String,
    pub transcript_id: String,
    /// 1-based place in the dense list.
    pub rank: u32,
    pub cos: f32,
}

/// One passage of the fused list.
#[derive(Debug, Clone, PartialEq)]
pub struct FusedCandidate {
    pub id: String,
    pub transcript_id: String,
    pub keyword_rank: Option<u32>,
    pub dense_rank: Option<u32>,
    /// Cosine to the query. Present for a keyword-only hit too, when it has a vector.
    pub cos: Option<f32>,
    pub coverage: f64,
    /// The fused (reciprocal rank fusion) score the list is ordered by.
    pub score: f64,
}

/// What one search starts from, in the engine's own numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct CandidateLists {
    /// Keyword list, best first (at most 100).
    pub keyword: Vec<KeywordCandidate>,
    /// Dense list, best first (at most 100). Empty when no vectors were searched.
    pub dense: Vec<DenseCandidate>,
    /// Fused list in fused order (at most 100): what the later stages rank.
    pub fused: Vec<FusedCandidate>,
    /// The query's distinct content stems (what term coverage counts).
    pub content_stems: Vec<String>,
    /// Detected query language.
    pub language: Option<String>,
    /// The floor's features, computed on the fused order.
    pub features: FloorFeatures,
    /// `hybrid`, `partial_hybrid` or `keyword_only`.
    pub search_mode: String,
    /// The keyword search hit its deadline; its list is what it had scanned.
    pub keyword_partial: bool,
}

impl Engine {
    /// The candidate lists of one search, before reranking, the floors, de-duplication, MMR and
    /// the per-transcript cap. `limit` and `max_per_transcript` of the request play no part.
    #[doc(hidden)]
    pub fn eval_candidates(&self, request: &SearchQuery) -> Result<CandidateLists, String> {
        let stage = self.retrieve(request)?;
        let features = floor_features(
            &stage.bm25,
            &stage.dense,
            stage.query_vec.is_some(),
            &stage.candidates,
            stage.terms.content_stems.len(),
            &request.query,
            stage.passages,
        );
        let keyword = stage
            .bm25
            .iter()
            .enumerate()
            .map(|(index, hit)| KeywordCandidate {
                id: hit.public_id.clone(),
                transcript_id: hit.transcript_id.clone(),
                rank: index as u32 + 1,
                bm25: hit.score,
                coverage: stage
                    .keyword_coverage
                    .get(&hit.chunk_id)
                    .copied()
                    .unwrap_or(0.0),
            })
            .collect();
        // Dense hits below the fused list's 100 places have no row yet: read their ids.
        let mut names: HashMap<i64, (String, String)> = stage
            .candidates
            .iter()
            .map(|c| {
                (
                    c.row.chunk_id,
                    (
                        c.row.chunk.public_id.clone(),
                        c.row.chunk.transcript_id.clone(),
                    ),
                )
            })
            .collect();
        let missing: Vec<i64> = stage
            .dense
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| !names.contains_key(id))
            .collect();
        if !missing.is_empty() {
            for (id, row) in self.read()?.chunks_by_rowids(&missing)? {
                names.insert(id, (row.chunk.public_id, row.chunk.transcript_id));
            }
        }
        let dense = stage
            .dense
            .iter()
            .enumerate()
            .filter_map(|(index, (id, cos))| {
                let (public_id, transcript_id) = names.get(id)?.clone();
                Some(DenseCandidate {
                    id: public_id,
                    transcript_id,
                    rank: index as u32 + 1,
                    cos: *cos,
                })
            })
            .collect();
        let fused = stage
            .candidates
            .iter()
            .map(|c| FusedCandidate {
                id: c.row.chunk.public_id.clone(),
                transcript_id: c.row.chunk.transcript_id.clone(),
                keyword_rank: c.bm25_rank,
                dense_rank: c.dense_rank,
                cos: c.cos,
                coverage: c.coverage,
                score: c.score,
            })
            .collect();
        Ok(CandidateLists {
            keyword,
            dense,
            fused,
            content_stems: stage.terms.content_stems,
            language: stage.language,
            features,
            search_mode: stage.mode.to_string(),
            keyword_partial: stage.keyword_partial,
        })
    }

    /// [`Engine::search_with`] with evaluation switches. `EvalSwitches::default()` is
    /// `search_with` itself.
    #[doc(hidden)]
    pub fn eval_search(
        &self,
        request: &SearchQuery,
        switches: &EvalSwitches,
    ) -> Result<SearchResponse, String> {
        self.search_switched(request, switches)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use msd_retrieve::floor::{answerability, FloorParams};
    use msd_retrieve::fuse::HYBRID_K;
    use msd_types::Embedder;

    use super::*;
    use crate::engine::EngineOptions;

    /// Bag-of-words embedder: texts that share words get close vectors.
    struct WordBag;

    fn bag(text: &str) -> Vec<f32> {
        let mut values = vec![0.0f32; 64];
        for word in text
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| !word.is_empty())
        {
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            for b in word.to_lowercase().as_bytes() {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            values[(h % 64) as usize] += 1.0;
        }
        values
    }

    impl Embedder for WordBag {
        fn model_id(&self) -> String {
            "word-bag".into()
        }
        fn dim(&self) -> usize {
            64
        }
        fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            Ok(texts.iter().map(|text| bag(text)).collect())
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            Ok(bag(text))
        }
    }

    /// 240 made-up words (three syllables each), so passages differ in what they contain.
    fn word(index: usize) -> String {
        const CONSONANTS: &[u8] = b"bdfgklmnprstvz";
        const VOWELS: &[u8] = b"aeiou";
        let syllable = |n: usize| {
            let n = n % (CONSONANTS.len() * VOWELS.len());
            format!(
                "{}{}",
                CONSONANTS[n / VOWELS.len()] as char,
                VOWELS[n % VOWELS.len()] as char
            )
        };
        let i = index % 240;
        format!(
            "{}{}{}",
            syllable(i),
            syllable(i * 7 + 3),
            syllable(i * 13 + 5)
        )
    }

    const TITLES: &[&str] = &["pricing", "hiring", "sleep", "bread", "tourism"];

    /// Five timed transcripts of 120 lines. Line `i` of transcript `t` holds eight neighbouring
    /// words, so a passage shares words with the passages around it and with other transcripts.
    fn engine(floor: FloorParams) -> Engine {
        let engine = Engine::new_with(EngineOptions {
            embedder: Arc::new(|| Some(Arc::new(WordBag) as Arc<dyn Embedder>)),
            reranker: Arc::new(|| None),
            embed_worker: false,
            floor,
        })
        .unwrap();
        for (t, title) in TITLES.iter().enumerate() {
            let mut text = String::new();
            for i in 0..120usize {
                let words: Vec<String> = (0..8).map(|k| word(t * 53 + i * 3 + k)).collect();
                text.push_str(&format!(
                    "[{:02}:{:02}] Remark {}: {}.\n",
                    i * 30 / 60,
                    (i * 30) % 60,
                    i + t * 100,
                    words.join(" ")
                ));
            }
            let item = engine.import_file_bytes(&format!("{title}.txt"), text.as_bytes(), None);
            assert_eq!(item.verdict, "imported", "{:?}", item.reason);
        }
        assert!(engine.embed_pending().unwrap() > 0);
        engine
    }

    fn no_floor() -> FloorParams {
        FloorParams {
            tau: 0.0,
            tau_cos: -1.0,
            kw_bias: 50.0,
            bias: 50.0,
            ..FloorParams::default()
        }
    }

    /// Questions made of words that sit together in the transcripts, plus one that mixes far
    /// places and one with filler words around it.
    fn queries() -> Vec<String> {
        let of = |indices: &[usize]| -> String {
            indices
                .iter()
                .map(|i| word(*i))
                .collect::<Vec<_>>()
                .join(" ")
        };
        vec![
            of(&[10, 11, 12, 13]),
            of(&[60, 61, 62, 63, 64]),
            of(&[120, 121, 122]),
            of(&[200, 201, 202, 203]),
            of(&[30, 95, 160, 225]),
            format!("what does it say about {} and the {}", word(150), word(151)),
            word(77),
        ]
    }

    fn request(query: &str) -> SearchQuery {
        SearchQuery {
            query: query.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_fused_list_is_what_search_ranks_before_its_later_stages() {
        let engine = engine(FloorParams::default());
        // Later stages out of the way: no reranker, both floors off, MMR off, cap lifted.
        let bare = EvalSwitches {
            mmr: false,
            floor: Some(no_floor()),
        };
        let mut reordered_by_later_stages = 0;
        for query in &queries() {
            let lists = engine.eval_candidates(&request(query)).unwrap();
            assert_eq!(lists.search_mode, "hybrid", "{query}");
            assert!(lists.fused.len() >= 10, "{query}: {}", lists.fused.len());
            assert!(lists.keyword.len() <= 100 && lists.dense.len() <= 100);
            assert!(lists.fused.len() <= 100);

            // 1. With the later stages off, run_search returns the fused list.
            let uncapped = SearchQuery {
                max_per_transcript: Some(u32::MAX),
                ..request(query)
            };
            let run = engine.run_search_switched(&uncapped, 100, &bare).unwrap();
            let ranked: Vec<FusedCandidate> = run
                .results
                .iter()
                .map(|(c, _)| FusedCandidate {
                    id: c.row.chunk.public_id.clone(),
                    transcript_id: c.row.chunk.transcript_id.clone(),
                    keyword_rank: c.bm25_rank,
                    dense_rank: c.dense_rank,
                    cos: c.cos,
                    coverage: c.coverage,
                    score: c.score,
                })
                .collect();
            // De-duplication has no switch: a passage it folded into an equal one above it is the
            // only thing that may be missing, and the rest keeps the fused order exactly.
            let hash: HashMap<String, u64> = engine
                .retrieve(&request(query))
                .unwrap()
                .candidates
                .iter()
                .map(|c| (c.row.chunk.public_id.clone(), c.row.chunk.simhash))
                .collect();
            let shown: Vec<&str> = ranked.iter().map(|r| r.id.as_str()).collect();
            let expected: Vec<FusedCandidate> = lists
                .fused
                .iter()
                .filter(|f| {
                    let folded = !shown.contains(&f.id.as_str());
                    if folded {
                        let near = |id: &str| (hash[id] ^ hash[&f.id]).count_ones() <= 3;
                        assert!(shown.iter().any(|id| near(id)), "{query}: {} lost", f.id);
                    }
                    !folded
                })
                .cloned()
                .collect();
            assert_eq!(ranked, expected, "{query}");

            // 2. The app's own search (every stage on) starts from the same list: its three
            //    closest passages are the fused top three, its answerability comes from the
            //    exported features, and it returns nothing from outside the list.
            let app = engine.run_search(&request(query), 10).unwrap();
            let closest: Vec<&str> = app
                .closest
                .iter()
                .map(|c| c.row.chunk.public_id.as_str())
                .collect();
            let top3: Vec<&str> = lists.fused.iter().take(3).map(|f| f.id.as_str()).collect();
            assert_eq!(closest, top3, "{query}");
            assert_eq!(
                app.answerability,
                answerability(&lists.features, &FloorParams::default()),
                "{query}"
            );
            let app_ids: Vec<&str> = app
                .results
                .iter()
                .map(|(c, _)| c.row.chunk.public_id.as_str())
                .collect();
            for id in &app_ids {
                assert!(lists.fused.iter().any(|f| f.id == *id), "{query}: {id}");
            }
            let fused_top: Vec<&str> = lists
                .fused
                .iter()
                .take(app_ids.len())
                .map(|f| f.id.as_str())
                .collect();
            if app_ids != fused_top {
                reordered_by_later_stages += 1;
            }

            // 3. The three lists agree with each other, and the fused score is the documented
            //    formula over the exported ranks and coverage.
            for (index, hit) in lists.keyword.iter().enumerate() {
                assert_eq!(hit.rank as usize, index + 1);
            }
            for pair in lists.keyword.windows(2) {
                assert!(pair[0].bm25 >= pair[1].bm25, "{query}");
            }
            for pair in lists.dense.windows(2) {
                assert!(pair[0].cos >= pair[1].cos, "{query}");
            }
            for pair in lists.fused.windows(2) {
                assert!(pair[0].score >= pair[1].score, "{query}");
            }
            for fused in &lists.fused {
                let mut score = 0.0;
                if let Some(rank) = fused.keyword_rank {
                    let hit = &lists.keyword[rank as usize - 1];
                    assert_eq!(hit.id, fused.id);
                    assert_eq!(hit.transcript_id, fused.transcript_id);
                    assert_eq!(hit.coverage, fused.coverage);
                    score += hit.coverage.clamp(0.05, 1.0) / (HYBRID_K + f64::from(rank));
                }
                if let Some(rank) = fused.dense_rank {
                    let hit = &lists.dense[rank as usize - 1];
                    assert_eq!(hit.id, fused.id);
                    assert_eq!(hit.transcript_id, fused.transcript_id);
                    assert_eq!(Some(hit.cos), fused.cos);
                    score += 1.0 / (HYBRID_K + f64::from(rank));
                }
                assert!(fused.keyword_rank.is_some() || fused.dense_rank.is_some());
                assert!((score - fused.score).abs() < 1e-12, "{query}: {fused:?}");
            }
            assert_eq!(lists.features.max_cos, Some(lists.dense[0].cos), "{query}");
            assert_eq!(
                lists.features.query_tokens as usize,
                lists.content_stems.len()
            );
            assert_eq!(lists.language.as_deref(), Some("en"), "{query}");
        }
        // The later stages do change the app's order here, so check 1 is not vacuous.
        assert!(reordered_by_later_stages > 0);
    }

    #[test]
    fn a_keyword_only_engine_exports_its_bm25_order() {
        let engine = Engine::new_with(EngineOptions {
            embedder: Arc::new(|| None),
            reranker: Arc::new(|| None),
            embed_worker: false,
            floor: FloorParams::default(),
        })
        .unwrap();
        engine.import_file_bytes(
            "clip.txt",
            b"[00:12] We kept the words as they were said.\n[00:20] Weather is unrelated.\n",
            None,
        );
        let lists = engine.eval_candidates(&request("kept the words")).unwrap();
        assert_eq!(lists.search_mode, "keyword_only");
        assert!(lists.dense.is_empty());
        assert_eq!(lists.features.max_cos, None);
        assert!(!lists.keyword.is_empty());
        let keyword: Vec<&str> = lists.keyword.iter().map(|k| k.id.as_str()).collect();
        let fused: Vec<&str> = lists.fused.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(keyword, fused);
        assert!(lists.fused.iter().all(|f| f.cos.is_none()));
        let nothing = engine.eval_candidates(&request("")).unwrap();
        assert!(nothing.keyword.is_empty() && nothing.fused.is_empty());
    }

    #[test]
    fn the_switches_default_to_the_app_and_each_one_changes_one_stage() {
        let engine = engine(FloorParams::default());
        let ids = |response: &SearchResponse| -> Vec<String> {
            response.results.iter().map(|hit| hit.id.clone()).collect()
        };
        let most_per_transcript = |response: &SearchResponse| -> usize {
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for hit in &response.results {
                *counts.entry(hit.transcript_id.as_str()).or_default() += 1;
            }
            counts.into_values().max().unwrap_or(0)
        };
        let raw = EvalSwitches {
            mmr: true,
            floor: Some(no_floor()),
        };
        let raw_no_mmr = EvalSwitches {
            mmr: false,
            floor: Some(no_floor()),
        };
        let mut mmr_changed = 0;
        for query in &queries() {
            let wide = SearchQuery {
                limit: Some(50),
                ..request(query)
            };
            // Default switches are search_with.
            let app = engine.search_with(&wide).unwrap();
            let same = engine.eval_search(&wide, &EvalSwitches::default()).unwrap();
            assert_eq!(ids(&app), ids(&same), "{query}");
            assert_eq!(app.confidence, same.confidence);
            assert_eq!(app.answerability, same.answerability);

            // MMR off (floors off, cap lifted): the same passages, now in fused order.
            let uncapped = SearchQuery {
                max_per_transcript: Some(u32::MAX),
                ..wide.clone()
            };
            let with_mmr = engine.run_search_switched(&uncapped, 100, &raw).unwrap();
            let without = engine
                .run_search_switched(&uncapped, 100, &raw_no_mmr)
                .unwrap();
            for pair in without.results.windows(2) {
                assert!(pair[0].0.score >= pair[1].0.score, "{query}");
            }
            let run_ids = |run: &crate::engine::SearchRun| -> Vec<String> {
                run.results
                    .iter()
                    .map(|(c, _)| c.row.chunk.public_id.clone())
                    .collect()
            };
            let mut a = run_ids(&with_mmr);
            let mut b = run_ids(&without);
            if a != b {
                mmr_changed += 1;
            }
            assert_eq!(a[0], b[0], "{query}: MMR keeps the best passage first");
            a.sort();
            b.sort();
            assert_eq!(a, b, "{query}: MMR only reorders");
            assert_eq!(with_mmr.answerability, without.answerability);
            let wide_uncapped = engine.eval_search(&uncapped, &raw).unwrap();
            assert!(most_per_transcript(&wide_uncapped) > 3, "{query}");

            // The cap is the request's: the app keeps 3 passages of a transcript, 1 keeps one.
            let capped = engine.eval_search(&wide, &raw).unwrap();
            assert_eq!(most_per_transcript(&capped), 3, "{query}");
            let one = engine
                .eval_search(
                    &SearchQuery {
                        max_per_transcript: Some(1),
                        ..wide.clone()
                    },
                    &raw,
                )
                .unwrap();
            assert_eq!(most_per_transcript(&one), 1, "{query}");
            assert_eq!(one.results.len(), TITLES.len(), "{query}");
        }
        assert!(mmr_changed > 0, "MMR reorders at least one of these lists");

        // A floor for one search replaces the engine's, and only for that search.
        let refused = engine.search_with(&request("zebra")).unwrap();
        assert_eq!(refused.confidence, "none");
        assert!(refused.results.is_empty());
        let shown = engine.eval_search(&request("zebra"), &raw).unwrap();
        assert_ne!(shown.confidence, "none");
        assert!(!shown.results.is_empty());
        assert_eq!(
            engine.search_with(&request("zebra")).unwrap().confidence,
            "none"
        );
        // The same floor set for the whole engine gives the same answer.
        let raw_engine = self::engine(no_floor());
        let whole = raw_engine.search_with(&request("zebra")).unwrap();
        assert_eq!(ids(&whole), ids(&shown));
        assert_eq!(whole.answerability, shown.answerability);
    }
}
