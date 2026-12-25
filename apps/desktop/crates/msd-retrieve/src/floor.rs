//! Score floor and answerability (ULTRAPLAN 3.10).
//!
//! Fused scores do not compare across questions, so confidence comes from calibrated signals: the
//! best cosine and the share of the question's words found in the best hit.
//!
//! `FLOOR_V = 3`, fitted on 25 Dec 2026 with EmbeddingGemma-2 Q8_0 on 562 questions: 520 on a
//! private set of 1,079 English talks and the 42 public ones (Greek and English); 441 answerable,
//! 121 not.
//!
//! - Question and talk in the same language: `cosine + 0.125 · words` must reach 0.745.
//! - A question in another language than the talk (`foreign`) shares no words with it, so only the
//!   cosine counts, from 0.675.
//! - With more than 56% of its words in the best hit, a question is answered whatever the cosine.
//!
//! | rule | answerable, refused | unanswerable, refused |
//! |---|---|---|
//! | `FLOOR_V = 2` | 20.6% (two in three Greek ones) | 98.3% |
//! | `FLOOR_V = 3` | 3.9% | 93.4% |
//!
//! Five-fold cross-validation of this kind of rule gives 6% and 94%, which is the figure to expect
//! on new questions. The unanswerable ones that pass get "low" (one "medium"), never "high".
//!
//! Tried and left out: `cos_gap` (helped on the large library, but the same weights refused 36% of
//! the answerable questions on the small one), `agree5` and the question's length (no gain), and
//! the reranker's score (AUC 0.99 against 0.996 on the first 280 questions; without it the
//! confidence is the same with and without a reranker).
//! Another embedder needs its own fit (cosine scales differ).

pub const FLOOR_V: u32 = 3;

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

/// Answerability `p` for one query.
pub fn answerability(features: &FloorFeatures, params: &FloorParams) -> f64 {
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

/// Per-hit floor. Returns true when the hit should be kept.
pub fn keep_hit(cos: Option<f32>, coverage: f64, params: &FloorParams) -> bool {
    let cos = cos.unwrap_or(0.0);
    !(cos < params.tau_cos && coverage < 0.5)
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
        }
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
        };
        let weak = FloorFeatures {
            max_cos: Some(0.2),
            cos_gap: 0.01,
            coverage_top1: 0.0,
            agree5: 0,
            query_tokens: 4,
            foreign: false,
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
        assert!(keep_hit(None, 0.5, &p));
        assert!(!keep_hit(None, 0.2, &p));
        assert!(keep_hit(Some(0.75), 0.0, &p));
        assert!(!keep_hit(Some(0.6), 0.2, &p));
    }
}
