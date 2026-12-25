//! Token budgets per tier (ULTRAPLAN §4.5). Exact counts come from `ChatModel::count_tokens`.
//! `sources = clamp(pp_tps × TTFT target − uncached overhead, min, max)`, then capped so the
//! whole prompt plus the answer fits the context. Long custom instructions shorten the sources
//! budget instead of being cut.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    T1,
    T2,
    T3,
}

impl Tier {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "t1" | "lite" => Some(Self::T1),
            "t2" | "standard" => Some(Self::T2),
            "t3" | "gpu" => Some(Self::T3),
            _ => None,
        }
    }

    /// Fallback when the runtime does not say which tier it chose: T1 runs with ctx 4096.
    pub fn from_context(context_tokens: u32) -> Self {
        if context_tokens < 6000 {
            Self::T1
        } else {
            Self::T2
        }
    }

    /// The tier an answer budgets for: the runtime's choice (`t0`–`t3`, from `msd_runtime`),
    /// capped by where chat actually runs (`gpu`, `cpu`) and by the server's context size.
    /// T3 budgets and GPU limits apply only while chat runs on the GPU.
    pub fn for_runtime(runtime_tier: Option<&str>, chat_device: &str, context_tokens: u32) -> Self {
        let by_context = Self::from_context(context_tokens);
        let chosen = match runtime_tier.map(|t| t.trim().to_ascii_lowercase()) {
            Some(t) if t == "t0" => Self::T1,
            Some(t) => match Self::parse(&t) {
                Some(Self::T3) if chat_device != "gpu" => Self::T2,
                Some(tier) => tier,
                None => by_context,
            },
            None => by_context,
        };
        if by_context == Self::T1 {
            Self::T1
        } else {
            chosen
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::T1 => "t1",
            Self::T2 => "t2",
            Self::T3 => "t3",
        }
    }

    pub fn budget(self) -> TierBudget {
        match self {
            Self::T1 => TierBudget {
                ctx: 4096,
                persona: 80,
                history: 0,
                history_turns: 0,
                sources_min: 500,
                sources_max: 1000,
                question: 120,
                answer_cap: 400,
                passages_min: 2,
                passages_max: 4,
                passage_tokens: 300,
                ttft_target_s: 20.0,
                first_token_limit_s: 90,
                total_limit_s: 300,
            },
            Self::T2 => TierBudget {
                ctx: 8192,
                persona: 150,
                history: 400,
                history_turns: 1,
                sources_min: 900,
                sources_max: 2200,
                question: 200,
                answer_cap: 600,
                passages_min: 4,
                passages_max: 6,
                passage_tokens: 450,
                ttft_target_s: 12.0,
                first_token_limit_s: 90,
                total_limit_s: 300,
            },
            Self::T3 => TierBudget {
                ctx: 8192,
                persona: 150,
                history: 1000,
                history_turns: 2,
                sources_min: 1800,
                sources_max: 3600,
                question: 250,
                answer_cap: 800,
                passages_min: 5,
                passages_max: 8,
                passage_tokens: 600,
                ttft_target_s: 4.0,
                first_token_limit_s: 30,
                total_limit_s: 120,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TierBudget {
    pub ctx: u32,
    pub persona: u32,
    pub history: u32,
    pub history_turns: usize,
    pub sources_min: u32,
    pub sources_max: u32,
    pub question: u32,
    pub answer_cap: u32,
    pub passages_min: usize,
    pub passages_max: usize,
    pub passage_tokens: u32,
    pub ttft_target_s: f32,
    pub first_token_limit_s: u64,
    pub total_limit_s: u64,
}

/// Token counts of everything except the sources.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Overhead {
    /// System prompt without the style notes (cached by the server, excluded from TTFT).
    pub system: u32,
    /// Voice line plus custom instructions.
    pub persona: u32,
    pub history: u32,
    pub question: u32,
}

/// Room for sources in tokens. `pp_tps` is the measured prompt speed (tokens/s) when known.
pub fn sources_budget(
    budget: &TierBudget,
    context_tokens: u32,
    pp_tps: Option<f32>,
    overhead: Overhead,
) -> u32 {
    let uncached = overhead.persona + overhead.history + overhead.question;
    let speed_room = match pp_tps {
        Some(tps) if tps.is_finite() && tps > 0.0 => {
            let target = (tps * budget.ttft_target_s) as i64 - uncached as i64;
            target.clamp(budget.sources_min as i64, budget.sources_max as i64) as u32
        }
        _ => budget.sources_max,
    };
    // Instructions longer than the persona budget come out of the sources, not out of the text.
    let persona_excess = overhead.persona.saturating_sub(budget.persona);
    let speed_room = speed_room.saturating_sub(persona_excess);
    let ctx = if context_tokens == 0 {
        budget.ctx
    } else {
        context_tokens
    };
    let margin = 64;
    let fixed = overhead.system
        + overhead.persona
        + overhead.history
        + overhead.question
        + budget.answer_cap
        + margin;
    speed_room.min(ctx.saturating_sub(fixed))
}

/// Short answers need fewer tokens than the tier cap.
pub fn answer_tokens(budget: &TierBudget, sentences: u32) -> u32 {
    let wanted = 60 + sentences * 60;
    wanted.clamp(160, budget.answer_cap)
}

/// Kept for callers of the Phase 1 helper: (min, max) sources tokens for a tier code.
pub fn source_budget(tier: &str) -> (u32, u32) {
    let budget = Tier::parse(tier).unwrap_or(Tier::T2).budget();
    (budget.sources_min, budget.sources_max)
}

/// Kept for callers of the Phase 1 helper.
pub fn answer_cap(tier: &str) -> u32 {
    Tier::parse(tier).unwrap_or(Tier::T2).budget().answer_cap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_matches_the_plan() {
        assert_eq!(source_budget("t1"), (500, 1000));
        assert_eq!(source_budget("t3"), (1800, 3600));
        assert_eq!(answer_cap("t2"), 600);
        assert_eq!(Tier::from_context(4096), Tier::T1);
        assert_eq!(Tier::from_context(8192), Tier::T2);
    }

    #[test]
    fn slow_cpu_gets_the_minimum_and_fast_gpu_the_maximum() {
        let t1 = Tier::T1.budget();
        let overhead = Overhead {
            system: 260,
            persona: 20,
            history: 0,
            question: 20,
        };
        // a6: about 55 prompt tokens/s for a 2B Q4 on an i7-8550U → 55 × 20 − 40 = 1060 → 1000.
        assert_eq!(sources_budget(&t1, 4096, Some(55.0), overhead), 1000);
        assert_eq!(sources_budget(&t1, 4096, Some(10.0), overhead), 500);
        let t3 = Tier::T3.budget();
        assert_eq!(sources_budget(&t3, 8192, Some(2000.0), overhead), 3600);
        assert_eq!(sources_budget(&t3, 8192, None, overhead), 3600);
    }

    #[test]
    fn long_instructions_shorten_sources_and_context_caps_everything() {
        let t2 = Tier::T2.budget();
        let base = Overhead {
            system: 260,
            persona: 100,
            history: 0,
            question: 50,
        };
        let long = Overhead {
            persona: 400,
            ..base
        };
        let normal = sources_budget(&t2, 8192, None, base);
        let shorter = sources_budget(&t2, 8192, None, long);
        assert_eq!(normal - shorter, 250);
        // A tiny context leaves only what fits.
        assert!(sources_budget(&t2, 1500, None, base) <= 1500 - 260 - 100 - 50 - 600);
    }

    #[test]
    fn answer_tokens_follow_length() {
        let t1 = Tier::T1.budget();
        assert_eq!(answer_tokens(&t1, 2), 180);
        assert_eq!(answer_tokens(&t1, 8), 400);
    }

    #[test]
    fn runtime_tier_wins_but_follows_the_device_and_the_context() {
        // The runtime chose T3 and chat runs on the GPU: T3 budgets and GPU limits.
        assert_eq!(Tier::for_runtime(Some("t3"), "gpu", 8192), Tier::T3);
        // T3 chosen, but chat fell back to the CPU (driver crash, memory guard): T2 budgets.
        assert_eq!(Tier::for_runtime(Some("t3"), "cpu", 8192), Tier::T2);
        assert_eq!(Tier::for_runtime(Some("t3"), "none", 8192), Tier::T2);
        assert_eq!(Tier::for_runtime(Some("t2"), "cpu", 8192), Tier::T2);
        // Search-only PCs that still loaded a model answer with the smallest budgets.
        assert_eq!(Tier::for_runtime(Some("t0"), "cpu", 4096), Tier::T1);
        assert_eq!(Tier::for_runtime(Some("t1"), "cpu", 4096), Tier::T1);
        // A server started with a small context never gets a bigger tier than it can hold.
        assert_eq!(Tier::for_runtime(Some("t3"), "gpu", 4096), Tier::T1);
        assert_eq!(Tier::for_runtime(Some("t2"), "cpu", 4096), Tier::T1);
        // No runtime answer (tests, other models): from the context alone.
        assert_eq!(Tier::for_runtime(None, "", 8192), Tier::T2);
        assert_eq!(Tier::for_runtime(Some("unknown"), "", 4096), Tier::T1);
    }
}
