//! Score floor and answerability (ULTRAPLAN 3.10).
//!
//! Fused scores do not compare across questions, so confidence comes from calibrated signals: the
//! best cosine and the share of the question's words found in the best hit.
//!
//! `FLOOR_V = 4`. The weights are those of version 3, fitted on 25 Dec 2026 with EmbeddingGemma-2 Q8_0 on 562 questions: 520 on a
//! private set of 1,079 English talks and the 42 public ones (Greek and English); 441 answerable,
//! 121 not.
//!
//! - Question and talk in the same language: `cosine + 0.125 · words` must reach 0.745.
//! - A question in another language than the talk (`foreign`) shares no words with it, so only the
//!   cosine counts, from 0.675.
//! - With more than 56% of its words in the best hit, a question is answered whatever the cosine.
//!
//! The best cosine of a search is the best of as many tries as there are passages, so it is lower
//! in a small library, for questions the talks answer and for those they do not. Version 3 was
//! fitted on 1,263 passages and refused every fifth good question in a library of a few talks,
//! which is what a new user has. Version 4 (31 Dec 2026) lowers the bar by
//! `0.7 · ln(1263 / passages)` (in units of the model's score). Refused, by library size, over the
//! same 520 questions with talks left out at random:
//!
//! | talks | answerable, v3 → v4 | unanswerable, v3 → v4 |
//! |---|---|---|
//! | 1,079 | 4.0% → 4.0% | 93.9% → 93.9% |
//! | 400 | 9.2% → 4.8% | 97.2% → 94.6% |
//! | 150 | 13.3% → 3.8% | 99.4% → 95.1% |
//! | 50 | 17.7% → 3.8% | 99.7% → 94.9% |
//! | 20 | 19.8% → 4.8% | 99.9% → 95.8% |
//! | 8 | 22.1% → 5.8% | 100% → 96.8% |
//!
//! Five-fold cross-validation of this kind of rule gives 6% and 94%, which is the figure to expect
//! on new questions. The same weights hold for Spanish, German, French and Portuguese
//! (`eval/languages`, 50 questions).
//!
//! Tried and left out: `cos_gap` (helped on the large library, but the same weights refused 36% of
//! the answerable questions on the small one), `agree5` and the question's length (no gain), and
//! the reranker's score (AUC 0.99 against 0.996 on the first 280 questions; without it the
//! confidence is the same with and without a reranker).
//! Another embedder needs its own fit (cosine scales differ).

pub const FLOOR_V: u32 = 4;

/// Library sizes, in passages, between which the size correction was measured.
const FEWEST_PASSAGES: usize = 8;
const MOST_PASSAGES: usize = 1263;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorFeatures {
    /// Best dense cosine among the candidates (None when no vectors were searched).
    pub max_cos: Option<f32>,
    /// Top-1 cosine minus the mean of the top 10.
    pub cos_gap: f32,
    /// Share of the query's content stems found in the best hit (0–1).
    pub coverage_top1: f64,
    /// |top5(bm25) ∩ top5(dense)|.
    pub agree5: u32,
    /// Content tokens in the query.
    pub query_tokens: u32,
    /// The question is in another language than its closest passage (a Greek question over English
    /// talks), so shared words say nothing and coverage is not counted against it.
    pub foreign: bool,
    /// Passages the question was compared with: the whole library, or the part it was asked of.
    pub passages: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorParams {
    pub w_cos: f64,
    pub w_gap: f64,
    pub w_cov: f64,
    pub w_agree: f64,
    pub w_len: f64,
    /// Stands in for the coverage term when the question is in another language than the passage.
    pub w_foreign: f64,
    /// Per natural logarithm of how much smaller the library is than the one the rest was fitted on.
    pub w_size: f64,
    pub bias: f64,
    /// Keyword-only model: `σ(kw_cov · coverage + kw_bias)`.
    pub kw_cov: f64,
    pub kw_bias: f64,
    /// With vectors, a strong lexical match stays answerable whatever the cosine:
    /// `p = max(p_dense, σ(lex_cov · (coverage − lex_mid)))`.
    pub lex_cov: f64,
    pub lex_mid: f64,
    /// Below this answerability the result is "none" (no confident match).
    pub tau: f64,
    /// Per-hit floor: drop a hit when its cosine is under this and coverage is under 0.5.
    pub tau_cos: f32,
}

impl Default for FloorParams {
    fn default() -> Self {
        Self {
            w_cos: 60.0,
            w_gap: 0.0,
            w_cov: 7.5,
            w_agree: 0.0,
            w_len: 0.0,
            w_foreign: 4.2,
            w_size: 0.7,
            bias: -46.086,
            kw_cov: 6.0,
            kw_bias: -3.0,
            lex_cov: 10.0,
            lex_mid: 0.7,
            tau: 0.2,
            tau_cos: 0.64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    High,
    Medium,
    Low,
    None,
}

impl Confidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::None => "none",
        }
    }
}

pub fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

impl FloorParams {
    /// How much lower the bar is in a small library, on the scale of the cosine term.
    fn size_bonus(&self, passages: usize) -> f64 {
        let passages = passages.clamp(FEWEST_PASSAGES, MOST_PASSAGES);
        self.w_size * (MOST_PASSAGES as f64 / passages as f64).ln()
    }
}

/// Answerability `p` for one query.
pub fn answerability(features: &FloorFeatures, params: &FloorParams) -> f64 {
    answerability_with(features, params, 1.0)
}

/// The confidence shown for one query. Whether there is an answer at all follows
/// [`answerability`]; how sure it sounds gets half the size correction, which keeps the share of
/// good answers called "high" at 70 to 75% from 8 talks to 1,079.
pub fn confidence(features: &FloorFeatures, params: &FloorParams) -> Confidence {
    if bucket(answerability(features, params), params) == Confidence::None {
        return Confidence::None;
    }
    match bucket(answerability_with(features, params, 0.5), params) {
        Confidence::None => Confidence::Low,
        sure => sure,
    }
}

fn answerability_with(features: &FloorFeatures, params: &FloorParams, size_share: f64) -> f64 {
    match features.max_cos {
        None => sigmoid(params.kw_cov * features.coverage_top1 + params.kw_bias),
        Some(cos) => {
            let words = if features.foreign {
                params.w_foreign
            } else {
                params.w_cov * features.coverage_top1
            };
            let z = params.w_cos * f64::from(cos)
                + params.w_gap * f64::from(features.cos_gap)
                + words
                + params.w_agree * f64::from(features.agree5)
                + params.w_len * (1.0 + f64::from(features.query_tokens)).ln()
                + size_share * params.size_bonus(features.passages)
                + params.bias;
            let lexical = sigmoid(params.lex_cov * (features.coverage_top1 - params.lex_mid));
            sigmoid(z).max(lexical)
        }
    }
}

/// Buckets: high p ≥ 0.75; medium 0.5–0.75; low τ–0.5; none below τ.
pub fn bucket(p: f64, params: &FloorParams) -> Confidence {
    if p >= 0.75 {
        Confidence::High
    } else if p >= 0.5 {
        Confidence::Medium
    } else if p >= params.tau {
        Confidence::Low
    } else {
        Confidence::None
    }
}

/// Per-hit floor. Returns true when the hit should be kept. It moves with the library's size as
/// the answerability does.
pub fn keep_hit(cos: Option<f32>, coverage: f64, passages: usize, params: &FloorParams) -> bool {
    let cos = f64::from(cos.unwrap_or(0.0));
    let least = f64::from(params.tau_cos) - params.size_bonus(passages) / params.w_cos;
    !(cos < least && coverage < 0.5)
}

/// The same when only words were searched: there is no cosine to speak for a passage that holds few
/// of them, so a hit stays as long as it would be called "low" on its own.
pub fn keep_word_hit(coverage: f64, params: &FloorParams) -> bool {
    sigmoid(params.kw_cov * coverage + params.kw_bias) >= params.tau
}

/// Older helper: keyword confidence from hit count and coverage.
pub fn confidence_for(hit_count: usize, top_coverage: f64) -> &'static str {
    if hit_count == 0 {
        return "none";
    }
    let features = FloorFeatures {
        max_cos: None,
        cos_gap: 0.0,
        coverage_top1: top_coverage,
        agree5: 0,
        query_tokens: 0,
        foreign: false,
        passages: MOST_PASSAGES,
    };
    let params = FloorParams::default();
    bucket(answerability(&features, &params), &params).as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kw(coverage: f64) -> FloorFeatures {
        FloorFeatures {
            max_cos: None,
            cos_gap: 0.0,
            coverage_top1: coverage,
            agree5: 0,
            query_tokens: 3,
            foreign: false,
            passages: MOST_PASSAGES,
        }
    }

    #[test]
    fn a_word_hit_stays_exactly_when_its_confidence_is_not_none() {
        let params = FloorParams::default();
        for step in 0..=100 {
            let coverage = f64::from(step) / 100.0;
            assert_eq!(
                keep_word_hit(coverage, &params),
                confidence(&kw(coverage), &params) != Confidence::None,
                "{coverage}"
            );
        }
        // One word of three is worth showing, one of four is not.
        assert!(keep_word_hit(1.0 / 3.0, &params));
        assert!(!keep_word_hit(0.25, &params));
    }

    #[test]
    fn keyword_buckets_follow_coverage() {
        let p = FloorParams::default();
        assert_eq!(bucket(answerability(&kw(1.0), &p), &p), Confidence::High);
        assert_eq!(bucket(answerability(&kw(0.5), &p), &p), Confidence::Medium);
        assert_eq!(bucket(answerability(&kw(0.34), &p), &p), Confidence::Low);
        assert_eq!(bucket(answerability(&kw(0.0), &p), &p), Confidence::None);
        assert_eq!(confidence_for(0, 1.0), "none");
    }

    #[test]
    fn dense_features_raise_and_lower_confidence() {
        let p = FloorParams::default();
        let strong = FloorFeatures {
            max_cos: Some(0.75),
            cos_gap: 0.2,
            coverage_top1: 0.6,
            agree5: 3,
            query_tokens: 4,
            foreign: false,
            passages: MOST_PASSAGES,
        };
        let weak = FloorFeatures {
            max_cos: Some(0.2),
            cos_gap: 0.01,
            coverage_top1: 0.0,
            agree5: 0,
            query_tokens: 4,
            foreign: false,
            passages: MOST_PASSAGES,
        };
        assert_eq!(bucket(answerability(&strong, &p), &p), Confidence::High);
        assert_eq!(bucket(answerability(&weak, &p), &p), Confidence::None);
    }

    #[test]
    fn public_set_rows_land_in_the_right_bucket() {
        let p = FloorParams::default();
        let row = |cos: f32, cov: f64| FloorFeatures {
            max_cos: Some(cos),
            cos_gap: 0.0,
            coverage_top1: cov,
            agree5: 0,
            query_tokens: 3,
            foreign: false,
            passages: MOST_PASSAGES,
        };
        // Unanswerable rows from the 23 Dec dump: refused.
        for (cos, cov) in [
            (0.641, 0.40),
            (0.667, 0.40),
            (0.601, 0.0),
            (0.706, 0.25),
            (0.647, 0.20),
        ] {
            assert_eq!(
                bucket(answerability(&row(cos, cov), &p), &p),
                Confidence::None,
                "{cos} {cov}"
            );
        }
        // The closest one passes, and only as "low".
        assert_eq!(
            bucket(answerability(&row(0.716, 0.33), &p), &p),
            Confidence::Low
        );
        // A full keyword match stays answerable even when the cosine is low.
        assert_eq!(
            bucket(answerability(&row(0.24, 1.0), &p), &p),
            Confidence::High
        );
        // Answerable rows with weak coverage still answer.
        for (cos, cov) in [(0.683, 0.5), (0.701, 0.5), (0.669, 0.6), (0.653, 1.0)] {
            assert_ne!(
                bucket(answerability(&row(cos, cov), &p), &p),
                Confidence::None,
                "{cos} {cov}"
            );
        }
    }

    #[test]
    fn a_question_in_another_language_is_judged_by_meaning_alone() {
        let p = FloorParams::default();
        let row = |cos: f32, foreign: bool| FloorFeatures {
            max_cos: Some(cos),
            cos_gap: 0.0,
            coverage_top1: 0.0,
            agree5: 0,
            query_tokens: 5,
            foreign,
            passages: MOST_PASSAGES,
        };
        let answered = |f: &FloorFeatures| bucket(answerability(f, &p), &p) != Confidence::None;
        // Greek questions over English talks.
        assert!(!answered(&row(0.672, true)));
        assert!(answered(&row(0.677, true)));
        // The same cosine without a shared word in the same language says "not in here".
        assert!(!answered(&row(0.677, false)));
        assert!(!answered(&row(0.74, false)));
        // A paraphrase shares few words and still answers when its meaning is close.
        assert!(answered(&row(0.75, false)));
    }

    #[test]
    fn per_hit_floor() {
        let p = FloorParams::default();
        let large = MOST_PASSAGES;
        assert!(keep_hit(None, 0.5, large, &p));
        assert!(!keep_hit(None, 0.2, large, &p));
        assert!(keep_hit(Some(0.75), 0.0, large, &p));
        assert!(!keep_hit(Some(0.6), 0.2, large, &p));
        // Ten passages: the same passage is as near as it gets.
        assert!(keep_hit(Some(0.6), 0.2, 10, &p));
        assert!(!keep_hit(Some(0.56), 0.2, 10, &p));
    }

    #[test]
    fn a_small_library_has_a_lower_bar() {
        let p = FloorParams::default();
        let row = |cos: f32, coverage_top1: f64, passages: usize| FloorFeatures {
            max_cos: Some(cos),
            cos_gap: 0.0,
            coverage_top1,
            agree5: 0,
            query_tokens: 3,
            foreign: false,
            passages,
        };
        let answered = |f: &FloorFeatures| bucket(answerability(f, &p), &p) != Confidence::None;
        // "Welche Kleidung braucht man bei Regen?" over eight talks.
        assert!(answered(&row(0.68, 0.33, 10)));
        assert!(!answered(&row(0.68, 0.33, MOST_PASSAGES)));
        // It answers, without sounding sure of it.
        assert_eq!(confidence(&row(0.68, 0.33, 10), &p), Confidence::Low);
        assert_eq!(confidence(&row(0.78, 0.6, 10), &p), Confidence::High);
        assert_eq!(confidence(&row(0.61, 0.0, 10), &p), Confidence::None);
        // Something else altogether stays out.
        assert!(!answered(&row(0.61, 0.0, 10)));
        // Beyond the measured sizes the bar stays where it was measured.
        for (one, other) in [(0, FEWEST_PASSAGES), (90_000, MOST_PASSAGES)] {
            let (one, other) = (row(0.7, 0.2, one), row(0.7, 0.2, other));
            assert_eq!(answerability(&one, &p), answerability(&other, &p));
        }
    }
}
