//! Ollama backend (`/api/chat`, NDJSON streaming). The plan's "prototype via a local
//! server first, embed llama.cpp later" path (§15.2 Phase 1, ADR 3).

use std::time::Duration;

use futures::{StreamExt, stream::BoxStream};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    GenEvent, GenRequest, GenStats, Llm, LlmCaps, LlmError, Message, Result, Role, ToolCall,
};

#[derive(Clone)]
pub struct OllamaLlm {
    base_url: String,
    keep_alive: String,
    client: reqwest::Client,
}

impl OllamaLlm {
    pub fn new(
        base_url: impl Into<String>,
        keep_alive: impl Into<String>,
        timeout: Duration,
    ) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(timeout)
            .build()
            .expect("reqwest client with static config");
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            keep_alive: keep_alive.into(),
            client,
        }
    }

    /// Names of locally installed models.
    /// Load `model` into memory now so the first real request doesn't pay the load time
    /// (about 4 s for a 4B model on the dev laptop). Returns how long the load took.
    pub async fn warm(&self, model: &str) -> Result<Duration> {
        let url = format!("{}/api/generate", self.base_url);
        let t = std::time::Instant::now();
        let resp = self
            .client
            .post(&url)
            .json(&serde_json::json!({ "model": model, "keep_alive": self.keep_alive }))
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| LlmError::Unreachable {
                url: url.clone(),
                reason: e.to_string(),
            })?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Err(LlmError::ModelMissing(model.to_string()));
        }
        if status >= 400 {
            let body = resp.text().await.unwrap_or_default();
            return Err(LlmError::Http { status, body });
        }
        let _ = resp.bytes().await;
        Ok(t.elapsed())
    }

    /// Ask a vision model about one or more images (base64 JPEG/PNG). Returns its answer.
    pub async fn describe_image(
        &self,
        model: &str,
        prompt: &str,
        images_b64: &[String],
    ) -> Result<String> {
        let url = format!("{}/api/chat", self.base_url);
        let body = json!({
            "model": model,
            "stream": false,
            "think": false,
            "keep_alive": self.keep_alive,
            "options": { "temperature": 0.0, "top_p": 0.8, "num_predict": 500 },
            "messages": [{ "role": "user", "content": prompt, "images": images_b64 }],
        });
        let resp = self
            .client
            .post(&url)
            .json(&body)
            .timeout(Duration::from_secs(180)) // first call also loads the model
            .send()
            .await
            .map_err(|e| LlmError::Unreachable {
                url: url.clone(),
                reason: e.to_string(),
            })?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Err(LlmError::ModelMissing(model.to_string()));
        }
        if status >= 400 {
            let body = resp.text().await.unwrap_or_default();
            return Err(LlmError::Http { status, body });
        }
        let v: Value = resp
            .json()
            .await
            .map_err(|e| LlmError::Protocol(e.to_string()))?;
        Ok(v["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string())
    }

    /// Free the memory of every model Ollama has loaded (`keep_alive: 0`). Returns how many.
    pub async fn unload_all(&self) -> Result<usize> {
        #[derive(Deserialize)]
        struct Ps {
            models: Vec<Loaded>,
        }
        #[derive(Deserialize)]
        struct Loaded {
            name: String,
        }
        let url = format!("{}/api/ps", self.base_url);
        let ps: Ps = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .map_err(|e| LlmError::Unreachable {
                url: url.clone(),
                reason: e.to_string(),
            })?
            .json()
            .await
            .map_err(|e| LlmError::Protocol(e.to_string()))?;
        let mut n = 0;
        for m in ps.models {
            let r = self
                .client
                .post(format!("{}/api/generate", self.base_url))
                .json(&json!({ "model": m.name, "keep_alive": 0 }))
                .timeout(Duration::from_secs(5))
                .send()
                .await;
            if r.is_ok() {
                n += 1;
            }
        }
        Ok(n)
    }

    pub async fn list_models(&self) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Tags {
            models: Vec<Tag>,
        }
        #[derive(Deserialize)]
        struct Tag {
            name: String,
        }
        let url = format!("{}/api/tags", self.base_url);
        let resp = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| LlmError::Unreachable {
                url: url.clone(),
                reason: e.to_string(),
            })?;
        let tags: Tags = resp
            .json()
            .await
            .map_err(|e| LlmError::Protocol(e.to_string()))?;
        Ok(tags.models.into_iter().map(|t| t.name).collect())
    }

    fn body(&self, req: &GenRequest) -> Value {
        let messages: Vec<Value> = req.messages.iter().map(message_json).collect();
        let mut body = json!({
            "model": req.model,
            "messages": messages,
            "stream": true,
            // Thinking-capable models (Qwen3 etc.) would otherwise spend the latency budget reasoning.
            "think": false,
            "keep_alive": self.keep_alive,
            "options": { "temperature": req.temperature, "num_predict": req.max_tokens },
        });
        if !req.tools.is_empty() {
            body["tools"] = req
                .tools
                .iter()
                .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.parameters}}))
                .collect();
        }
        body
    }
}

fn message_json(m: &Message) -> Value {
    let role = match m.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    };
    let mut v = json!({ "role": role, "content": m.content });
    if !m.tool_calls.is_empty() {
        v["tool_calls"] = m
            .tool_calls
            .iter()
            .map(|c| json!({"function": {"name": c.name, "arguments": c.arguments}}))
            .collect();
    }
    if let Some(name) = &m.tool_name {
        v["tool_name"] = json!(name);
    }
    v
}

#[derive(Deserialize)]
struct ChunkMessage {
    #[serde(default)]
    content: String,
    #[serde(default)]
    tool_calls: Vec<ChunkToolCall>,
}

#[derive(Deserialize)]
struct ChunkToolCall {
    function: ChunkFunction,
}

#[derive(Deserialize)]
struct ChunkFunction {
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[derive(Deserialize)]
struct Chunk {
    message: Option<ChunkMessage>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    prompt_eval_count: u32,
    #[serde(default)]
    eval_count: u32,
    #[serde(default)]
    load_duration: u64,
    #[serde(default)]
    total_duration: u64,
}

/// Parse one NDJSON line into zero or more events.
pub(crate) fn parse_line(line: &str) -> Result<Vec<GenEvent>> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(vec![]);
    }
    let chunk: Chunk =
        serde_json::from_str(line).map_err(|e| LlmError::Protocol(format!("{e}: {line}")))?;
    if let Some(err) = chunk.error {
        return Err(LlmError::Http {
            status: 500,
            body: err,
        });
    }
    let mut out = Vec::new();
    if let Some(msg) = chunk.message {
        if !msg.content.is_empty() {
            out.push(GenEvent::Token(msg.content));
        }
        for c in msg.tool_calls {
            // Some models emit arguments as a JSON string rather than an object.
            let arguments = match c.function.arguments {
                Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
                Value::Null => json!({}),
                v => v,
            };
            out.push(GenEvent::ToolCall(ToolCall {
                name: c.function.name,
                arguments,
            }));
        }
    }
    if chunk.done {
        out.push(GenEvent::Done(GenStats {
            prompt_tokens: chunk.prompt_eval_count,
            completion_tokens: chunk.eval_count,
            load_ms: chunk.load_duration / 1_000_000,
            total_ms: chunk.total_duration / 1_000_000,
        }));
    }
    Ok(out)
}

impl Llm for OllamaLlm {
    fn generate(
        &self,
        req: GenRequest,
        cancel: CancellationToken,
    ) -> BoxStream<'static, Result<GenEvent>> {
        let (tx, mut rx) = mpsc::channel::<Result<GenEvent>>(64);
        let url = format!("{}/api/chat", self.base_url);
        let body = self.body(&req);
        let client = self.client.clone();
        let model = req.model.clone();
        tokio::spawn(async move {
            let run = async {
                let resp = client.post(&url).json(&body).send().await.map_err(|e| {
                    LlmError::Unreachable {
                        url: url.clone(),
                        reason: e.to_string(),
                    }
                })?;
                let status = resp.status();
                if !status.is_success() {
                    let body = resp.text().await.unwrap_or_default();
                    if status.as_u16() == 404 && body.contains("not found") {
                        return Err(LlmError::ModelMissing(model));
                    }
                    return Err(LlmError::Http {
                        status: status.as_u16(),
                        body,
                    });
                }
                let mut bytes = resp.bytes_stream();
                let mut buf: Vec<u8> = Vec::new();
                while let Some(chunk) = bytes.next().await {
                    let chunk = chunk.map_err(|e| LlmError::Protocol(e.to_string()))?;
                    buf.extend_from_slice(&chunk);
                    while let Some(nl) = buf.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = buf.drain(..=nl).collect();
                        let line = String::from_utf8_lossy(&line);
                        for ev in parse_line(&line)? {
                            if tx.send(Ok(ev)).await.is_err() {
                                return Ok(()); // consumer went away
                            }
                        }
                    }
                }
                for ev in parse_line(&String::from_utf8_lossy(&buf))? {
                    let _ = tx.send(Ok(ev)).await;
                }
                Ok(())
            };
            let result = tokio::select! {
                // Dropping the request future closes the HTTP connection, which stops generation server-side.
                _ = cancel.cancelled() => Err(LlmError::Cancelled),
                r = run => r,
            };
            if let Err(e) = result {
                let _ = tx.send(Err(e)).await;
            }
        });
        futures::stream::poll_fn(move |cx| rx.poll_recv(cx)).boxed()
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps {
            context_len: 8192,
            tool_calling: true,
            vision: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolSchema;

    #[test]
    fn parses_token_and_done() {
        let ev =
            parse_line(r#"{"message":{"role":"assistant","content":"Hi"},"done":false}"#).unwrap();
        assert_eq!(ev, vec![GenEvent::Token("Hi".into())]);
        let ev = parse_line(
            r#"{"message":{"role":"assistant","content":""},"done":true,"prompt_eval_count":12,"eval_count":3,"load_duration":5000000,"total_duration":90000000}"#,
        )
        .unwrap();
        assert_eq!(
            ev,
            vec![GenEvent::Done(GenStats {
                prompt_tokens: 12,
                completion_tokens: 3,
                load_ms: 5,
                total_ms: 90
            })]
        );
    }

    #[test]
    fn parses_tool_calls_object_or_string_args() {
        let ev = parse_line(r#"{"message":{"content":"","tool_calls":[{"function":{"name":"timer.set","arguments":{"minutes":20}}}]},"done":false}"#).unwrap();
        assert_eq!(
            ev,
            vec![GenEvent::ToolCall(ToolCall {
                name: "timer.set".into(),
                arguments: json!({"minutes": 20})
            })]
        );
        let ev = parse_line(r#"{"message":{"content":"","tool_calls":[{"function":{"name":"x","arguments":"{\"a\":1}"}}]}}"#).unwrap();
        assert_eq!(
            ev,
            vec![GenEvent::ToolCall(ToolCall {
                name: "x".into(),
                arguments: json!({"a": 1})
            })]
        );
    }

    #[test]
    fn surfaces_server_errors() {
        assert!(matches!(
            parse_line(r#"{"error":"model 'x' not found"}"#),
            Err(LlmError::Http { .. })
        ));
        assert!(matches!(parse_line("not json"), Err(LlmError::Protocol(_))));
        assert!(parse_line("   ").unwrap().is_empty());
    }

    #[test]
    fn request_body_shape() {
        let o = OllamaLlm::new("http://h:1/", "5m", Duration::from_secs(1));
        let req = GenRequest {
            model: "m".into(),
            messages: vec![
                Message::system("s"),
                Message::assistant_tool_calls(vec![ToolCall {
                    name: "t".into(),
                    arguments: json!({}),
                }]),
                Message::tool("t", "ok"),
            ],
            tools: vec![ToolSchema {
                name: "t".into(),
                description: "d".into(),
                parameters: json!({"type": "object"}),
            }],
            temperature: 0.1,
            max_tokens: 9,
        };
        let b = o.body(&req);
        assert_eq!(b["stream"], true);
        assert_eq!(b["think"], false);
        assert_eq!(b["options"]["num_predict"], 9);
        assert_eq!(b["tools"][0]["function"]["name"], "t");
        assert_eq!(b["messages"][1]["tool_calls"][0]["function"]["name"], "t");
        assert_eq!(b["messages"][2]["tool_name"], "t");
        assert_eq!(o.base_url, "http://h:1");
    }

    #[tokio::test]
    async fn unreachable_server_is_a_clear_error() {
        let o = OllamaLlm::new("http://127.0.0.1:9", "5m", Duration::from_secs(2));
        let req = GenRequest {
            model: "m".into(),
            messages: vec![],
            tools: vec![],
            temperature: 0.0,
            max_tokens: 1,
        };
        let first = o
            .generate(req, CancellationToken::new())
            .next()
            .await
            .unwrap();
        assert!(
            matches!(first, Err(LlmError::Unreachable { .. })),
            "{first:?}"
        );
    }
}
