//! neo-llm: model backends behind one trait (master plan §4.3, §6.1, §21).

pub mod clause;
pub mod mock;
pub mod ollama;
pub mod router;
pub mod speech;
pub mod types;

pub use clause::ClauseSplitter;
pub use mock::MockLlm;
pub use ollama::OllamaLlm;
pub use router::{ModelTier, Router};
pub use speech::to_speakable;
pub use types::*;

use futures::stream::BoxStream;
pub use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("cannot reach the model server at {url}: {reason}")]
    Unreachable { url: String, reason: String },
    #[error("model server returned {status}: {body}")]
    Http { status: u16, body: String },
    #[error("malformed response from model server: {0}")]
    Protocol(String),
    #[error("cancelled")]
    Cancelled,
    #[error("model `{0}` isn't installed; run: ollama pull {0}")]
    ModelMissing(String),
}

pub type Result<T> = std::result::Result<T, LlmError>;

/// A streaming chat model. Implementations must stop promptly when `cancel` fires (barge-in).
pub trait Llm: Send + Sync {
    fn generate(
        &self,
        req: GenRequest,
        cancel: CancellationToken,
    ) -> BoxStream<'static, Result<GenEvent>>;
    fn capabilities(&self) -> LlmCaps;
}
