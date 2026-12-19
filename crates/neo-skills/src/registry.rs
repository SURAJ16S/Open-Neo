//! Tool registry with retrieval (master plan §6.2 "Tool retrieval", pitfall 7).
//!
//! With many tools you can't put every schema in the prompt. `retrieve` ranks tools by
//! keyword overlap with name, description and examples. Embedding search replaces the
//! scorer later without changing callers.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use crate::{Tool, ToolSpec, llm_name};

#[derive(Default, Clone)]
pub struct Registry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
}

const STOPWORDS: &[&str] = &[
    "a", "an", "the", "my", "me", "to", "of", "for", "in", "on", "at", "and", "or", "is", "it",
    "please", "can", "you", "neo", "what", "i", "do", "this", "that", "with",
];

fn tokens(s: &str) -> HashSet<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 1 && !STOPWORDS.contains(w))
        .map(|w| w.trim_end_matches('s').to_string()) // crude stemming: files→file, notes→note
        .collect()
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.tools.insert(tool.spec().name.clone(), tool);
    }

    /// Look up by canonical (`files.search`) or model-facing (`files_search`) name.
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools
            .get(name)
            .or_else(|| {
                self.tools
                    .values()
                    .find(|t| llm_name(&t.spec().name) == name)
            })
            .cloned()
    }

    pub fn specs(&self) -> impl Iterator<Item = &ToolSpec> {
        self.tools.values().map(|t| t.spec())
    }

    pub fn len(&self) -> usize {
        self.tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// Top-`k` tools relevant to `query`. Tools with zero overlap are dropped, so a
    /// chit-chat turn sends no tool schemas at all (shorter prompt, faster first token).
    pub fn retrieve(&self, query: &str, k: usize) -> Vec<&ToolSpec> {
        let q = tokens(query);
        let mut scored: Vec<(f32, &ToolSpec)> = self
            .specs()
            .map(|s| {
                let name = tokens(&s.name.replace(['.', '_'], " "));
                let desc = tokens(&s.description);
                let ex = tokens(&s.examples.join(" "));
                let score = q.iter().map(|w| {
                    3.0 * name.contains(w) as u8 as f32
                        + desc.contains(w) as u8 as f32
                        + 1.5 * ex.contains(w) as u8 as f32
                });
                (score.sum(), s)
            })
            .filter(|(score, _)| *score > 0.0)
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        scored.into_iter().take(k).map(|(_, s)| s).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ToolCtx, ToolOutput, ToolResult};
    use async_trait::async_trait;
    use neo_core::Tier;
    use serde_json::{Value, json};

    struct Fake(ToolSpec);
    #[async_trait]
    impl Tool for Fake {
        fn spec(&self) -> &ToolSpec {
            &self.0
        }
        async fn call(&self, _: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
            Ok(ToolOutput::text("ok"))
        }
    }

    fn fake(name: &str, desc: &str, ex: &[&str]) -> Arc<dyn Tool> {
        Arc::new(Fake(ToolSpec {
            name: name.into(),
            description: desc.into(),
            tier: Tier::Benign,
            timeout_ms: 1000,
            undoable: false,
            schema: json!({}),
            examples: ex.iter().map(|s| s.to_string()).collect(),
        }))
    }

    fn reg() -> Registry {
        let mut r = Registry::new();
        r.register(fake(
            "timer.set",
            "Start a countdown timer",
            &["set a 20 minute timer"],
        ));
        r.register(fake(
            "files.search",
            "Search files by name",
            &["find my latest PDF about taxes"],
        ));
        r.register(fake(
            "notes.add",
            "Save a note",
            &["note that the wifi password changed"],
        ));
        r
    }

    #[test]
    fn lookup_by_either_name() {
        let r = reg();
        assert!(r.get("files.search").is_some());
        assert!(r.get("files_search").is_some());
        assert!(r.get("nope").is_none());
    }

    #[test]
    fn retrieves_relevant_tools_first() {
        let r = reg();
        assert_eq!(
            r.retrieve("find the PDF about my taxes", 3)[0].name,
            "files.search"
        );
        assert_eq!(
            r.retrieve("timer for pasta, 10 minutes", 3)[0].name,
            "timer.set"
        );
        assert_eq!(r.retrieve("take a note", 1).len(), 1);
    }

    #[test]
    fn chit_chat_gets_no_tools() {
        assert!(reg().retrieve("how are you doing today?", 5).is_empty());
    }
}
