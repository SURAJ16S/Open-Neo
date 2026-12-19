//! Deterministic scripted model for tests (master plan §14.3).

use std::sync::Mutex;

use futures::{StreamExt, stream::BoxStream};
use tokio_util::sync::CancellationToken;

use crate::{GenEvent, GenRequest, GenStats, Llm, LlmCaps, LlmError, Result, ToolCall};

/// One scripted model reply.
#[derive(Debug, Clone)]
pub enum MockReply {
    Text(String),
    Tool(ToolCall),
    /// Think this long before saying anything, like a slow model.
    Wait(std::time::Duration),
}

/// Returns scripted replies in order, one per `generate` call, and records every request.
#[derive(Default)]
pub struct MockLlm {
    replies: Mutex<Vec<Vec<MockReply>>>,
    pub requests: Mutex<Vec<GenRequest>>,
}

impl MockLlm {
    pub fn new(script: Vec<Vec<MockReply>>) -> Self {
        let mut script = script;
        script.reverse();
        Self {
            replies: Mutex::new(script),
            requests: Mutex::default(),
        }
    }

    pub fn text(s: &str) -> Vec<MockReply> {
        vec![MockReply::Text(s.into())]
    }

    pub fn tool(name: &str, args: serde_json::Value) -> Vec<MockReply> {
        vec![MockReply::Tool(ToolCall {
            name: name.into(),
            arguments: args,
        })]
    }

    pub fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Llm for MockLlm {
    fn generate(
        &self,
        req: GenRequest,
        cancel: CancellationToken,
    ) -> BoxStream<'static, Result<GenEvent>> {
        self.requests.lock().unwrap().push(req);
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop()
            .unwrap_or_else(|| Self::text("(mock: script exhausted)"));
        let mut wait = std::time::Duration::ZERO;
        let mut events: Vec<Result<GenEvent>> = Vec::new();
        for r in reply {
            match r {
                // Stream word by word to exercise the clause splitter like a real model.
                MockReply::Text(t) => {
                    let mut first = true;
                    for w in t.split(' ') {
                        let tok = if first {
                            w.to_string()
                        } else {
                            format!(" {w}")
                        };
                        first = false;
                        events.push(Ok(GenEvent::Token(tok)));
                    }
                }
                MockReply::Wait(d) => wait += d,
                MockReply::Tool(c) => events.push(Ok(GenEvent::ToolCall(c))),
            }
        }
        events.push(Ok(GenEvent::Done(GenStats::default())));
        futures::stream::once(async move {
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            futures::stream::iter(events)
        })
        .flatten()
        .map(move |e| {
            if cancel.is_cancelled() {
                Err(LlmError::Cancelled)
            } else {
                e
            }
        })
        .boxed()
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps {
            context_len: 8192,
            tool_calling: true,
            vision: false,
        }
    }
}
