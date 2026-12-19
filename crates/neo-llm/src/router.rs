//! Tiered model routing (master plan §6.1). T0 (rules) lives in neo-agent's intent parser;
//! this picks between the resident fast model (T1) and the on-demand main model (T2).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelTier {
    Fast,
    Main,
}

#[derive(Debug, Clone)]
pub struct Router {
    pub fast_model: String,
    pub main_model: String,
}

const MULTI_STEP_HINTS: &[&str] = &[
    " and then ",
    " then ",
    " after that",
    "step by step",
    "plan ",
    "compare",
    "write a",
    "write me",
    "refactor",
    "debug",
    "explain why",
    "analy",
    "research",
    "summarize and",
    "draft",
];

impl Router {
    pub fn new(fast_model: impl Into<String>, main_model: impl Into<String>) -> Self {
        Self {
            fast_model: fast_model.into(),
            main_model: main_model.into(),
        }
    }

    /// Heuristic first pass; escalation on low confidence / invalid tool calls happens in the agent.
    pub fn choose(&self, utterance: &str) -> ModelTier {
        let u = format!(" {} ", utterance.to_lowercase());
        let words = u.split_whitespace().count();
        let hints = MULTI_STEP_HINTS.iter().filter(|h| u.contains(*h)).count();
        let has_code =
            utterance.contains("```") || utterance.contains("fn ") || utterance.contains("();");
        if words > 40 || hints >= 1 || has_code {
            ModelTier::Main
        } else {
            ModelTier::Fast
        }
    }

    pub fn model(&self, tier: ModelTier) -> &str {
        match tier {
            ModelTier::Fast => &self.fast_model,
            ModelTier::Main => &self.main_model,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_questions_stay_fast() {
        let r = Router::new("f", "m");
        assert_eq!(r.choose("what's the capital of France?"), ModelTier::Fast);
        assert_eq!(r.choose("tell me a joke"), ModelTier::Fast);
    }

    #[test]
    fn multi_step_goes_main() {
        let r = Router::new("f", "m");
        assert_eq!(
            r.choose("find my tax PDF and then email it to Priya"),
            ModelTier::Main
        );
        assert_eq!(r.choose("debug this: ```let x = 1```"), ModelTier::Main);
        assert_eq!(r.model(ModelTier::Main), "m");
    }
}
