//! neo-agent: Neo's brain (master plan §6, §24, §26).
//!
//! A turn first tries the T0 rules fast path ([`intent::parse`], <1 ms, no model), then
//! falls back to the LLM agent loop: observe → act (validated tool calls) → observe → respond.

pub mod agent;
mod commands;
pub mod daily;
pub mod editing;
pub mod files;
pub mod humanize;
pub mod intent;
pub mod prompt;
pub mod routines;
pub mod ways;

pub use agent::{Agent, AgentConfig, AgentError, SAY_MARK, TurnOutcome, TurnPath};
pub use intent::{Intent, parse as parse_intent};
