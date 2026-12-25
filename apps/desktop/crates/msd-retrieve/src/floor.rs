//! Score floor and answerability (ULTRAPLAN 3.10).
//!
//! Raw RRF scores do not compare across queries, so confidence comes from calibrated features:
//! `p = σ(w·f + b)` with `f = [max_cos, cos_gap, coverage_top1, agree@5, max σ(ce), ln(1+tokens)]`.
//! `FLOOR_V = 2` weights are chosen on the features `msd-eval run --dump` printed for 202 questions
//! with EmbeddingGemma-2 Q8_0 on 24 Dec 2026: 42 public ones (Greek and English) and 160 on a
//! private set of 1,079 English talks (161 answerable, 41 unanswerable in all). Best cosines:
//! answerable 0.64–0.90, median 0.75; unanswerable 0.56–0.71, median 0.65. `FLOOR_V = 1` leaned on
//! term coverage (weight 14), which a question in other words than the talk does not have, and
//! refused 17% of the private set's answerable questions. The dense model is now
//! `σ(8·coverage + 25·cos − 22.25)`: every unanswerable question is still refused, the closest at
//! p 0.147 against τ 0.20, and wrong refusals fall to 11% (public set unchanged at 6%). Looser
//! settings reached 7% with no margin left. Private data is English only.
//! Another embedder needs its own fit (cosine scales differ).

pub const FLOOR_V: u32 = 2;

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
    /// Best σ(cross-encoder score), when a reranker ran.
    pub max_ce: Option<f32>,
    /// Content tokens in the query.
    pub query_tokens: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorParams {
    pub w_cos: f64,
    pub w_gap: f64,
    pub w_cov: f64,
    pub w_agree: f64,
    pub w_ce: f64,
    pub w_len: f64,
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
    /// Per-hit floor with a reranker: drop when σ(ce) is under this.
    pub tau_ce: f32,
}

impl Default for FloorParams {
    fn default() -> Self {
        Self {
            w_cos: 25.0,
            w_gap: 0.0,
            w_cov: 8.0,
            w_agree: 0.0,
            w_ce: 3.0,
            w_len: 0.0,
            bias: -22.25,
            kw_cov: 6.0,
            kw_bias: -3.0,
            lex_cov: 10.0,
            lex_mid: 0.7,
            tau: 0.2,
            tau_cos: 0.64,
            tau_ce: 0.1,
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
            let z = params.w_cos * f64::from(cos)
                + params.w_gap * f64::from(features.cos_gap)
                + params.w_cov * features.coverage_top1
                + params.w_agree * f64::from(features.agree5)
                + params.w_ce * f64::from(features.max_ce.unwrap_or(0.0))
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
pub fn keep_hit(cos: Option<f32>, coverage: f64, ce: Option<f32>, params: &FloorParams) -> bool {
    if let Some(ce) = ce {
        return ce >= params.tau_ce;
    }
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
        max_ce: None,
        query_tokens: 0,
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
            max_ce: None,
            query_tokens: 3,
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
            max_ce: None,
            query_tokens: 4,
        };
        let weak = FloorFeatures {
            max_cos: Some(0.2),
            cos_gap: 0.01,
            coverage_top1: 0.0,
            agree5: 0,
            max_ce: None,
            query_tokens: 4,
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
            max_ce: None,
            query_tokens: 3,
        };
        // Unanswerable rows from the 23 Dec dump: all refused.
        for (cos, cov) in [
            (0.641, 0.40),
            (0.667, 0.40),
            (0.601, 0.0),
            (0.706, 0.25),
            (0.716, 0.33),
            (0.647, 0.20),
        ] {
            assert_eq!(
                bucket(answerability(&row(cos, cov), &p), &p),
                Confidence::None,
                "{cos} {cov}"
            );
        }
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
    fn per_hit_floor() {
        let p = FloorParams::default();
        assert!(keep_hit(None, 0.5, None, &p));
        assert!(!keep_hit(None, 0.2, None, &p));
        assert!(keep_hit(Some(0.75), 0.0, None, &p));
        assert!(!keep_hit(Some(0.6), 0.2, None, &p));
        assert!(!keep_hit(Some(0.6), 1.0, Some(0.01), &p));
    }
}
