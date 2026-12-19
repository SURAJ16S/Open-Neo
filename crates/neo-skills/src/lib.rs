//! neo-skills: what Neo can actually do (master plan §8, §21, §22).
//!
//! Every tool has a [`ToolSpec`] (name, schema, tier, timeout). The [`Executor`] runs the
//! §22 lifecycle: validate → permission → run with timeout → audit → wrap as untrusted.

pub mod actions;
pub mod builtin;
pub mod conversations;
pub mod executor;
pub mod live;
pub mod manifest;
pub mod permissions;
pub mod registry;
pub mod schema;
pub mod store;

pub use actions::{ACTIONS_OFF_REPLY, ActionsSwitch};
pub use executor::{Approval, Confirmer, Executor, ToolRun};
pub use manifest::SkillManifest;
pub use registry::Registry;

use std::path::PathBuf;

use async_trait::async_trait;
use neo_core::Tier;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Dotted name, e.g. `files.search`.
    pub name: String,
    pub description: String,
    pub tier: Tier,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub undoable: bool,
    /// JSON schema for the arguments (object).
    pub schema: Value,
    /// Example utterances; used for retrieval.
    #[serde(default)]
    pub examples: Vec<String>,
}

fn default_timeout() -> u64 {
    10_000
}

impl ToolSpec {
    pub fn to_llm_schema(&self) -> neo_llm::ToolSchema {
        neo_llm::ToolSchema {
            // Many tool-calling templates reject dots in function names.
            name: llm_name(&self.name),
            description: self.description.clone(),
            parameters: self.schema.clone(),
        }
    }
}

/// `files.search` → `files_search` for the model; [`Registry::get`] accepts either.
pub fn llm_name(name: &str) -> String {
    name.replace('.', "_")
}

/// Context handed to every tool call.
#[derive(Debug, Clone)]
pub struct ToolCtx {
    pub data_dir: PathBuf,
    pub fs_read_roots: Vec<PathBuf>,
    /// Real side effects (launching apps, moving files) are skipped when true. Tests and `--dry-run`.
    pub dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolOutput {
    /// Short human/LLM-readable result.
    pub summary: String,
    #[serde(default)]
    pub data: Value,
    /// Whether this output contains external content (web page, file text, email).
    #[serde(default)]
    pub untrusted: bool,
    /// How to reverse the action, if undoable.
    #[serde(default)]
    pub undo: Option<Value>,
}

impl ToolOutput {
    pub fn text(s: impl Into<String>) -> Self {
        Self {
            summary: s.into(),
            data: Value::Null,
            untrusted: false,
            undo: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("unknown tool `{0}`")]
    Unknown(String),
    #[error("invalid arguments: {0}")]
    InvalidArgs(String),
    #[error("not allowed: {0}")]
    Denied(String),
    #[error("timed out after {0} ms")]
    Timeout(u64),
    #[error("{0}")]
    Failed(String),
    #[error("this action can't be undone")]
    NotUndoable,
}

pub type ToolResult<T> = Result<T, ToolError>;

#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> &ToolSpec;
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput>;
    async fn undo(&self, _receipt: &Value, _ctx: &ToolCtx) -> ToolResult<()> {
        Err(ToolError::NotUndoable)
    }
    /// Make the arguments exact (a spoken file name → its full path) before the permission check,
    /// so what the user approves is what runs.
    async fn prepare(&self, args: Value, _ctx: &ToolCtx) -> ToolResult<Value> {
        Ok(args)
    }
    /// The approval card in plain words, from prepared arguments.
    fn ask(&self, _args: &Value) -> Option<String> {
        None
    }
}

/// Convenience for argument access inside tools (schema validation already ran).
pub(crate) fn arg_str<'a>(args: &'a Value, key: &str) -> ToolResult<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::InvalidArgs(format!("missing `{key}`")))
}
