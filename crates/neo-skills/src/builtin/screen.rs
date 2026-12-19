//! Screen awareness: read the text of the window the user is looking at.
//!
//! UI Automation gives exact text for most apps (the same interface screen readers use); Windows'
//! built-in OCR covers windows that expose little text. Local only: nothing leaves the PC.
//! Neo's own windows are skipped, so "what's this error?" reads the app behind Neo.
//!
//! Safety: screen text is someone else's content (web pages, emails, chats), so the output is
//! marked untrusted. Instructions found on screen are data, and any action later in the same
//! turn needs the user's confirmation (executor + `neo_security::wrap_untrusted`).

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::spec;
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec};

pub struct ScreenRead(ToolSpec);
impl ScreenRead {
    pub fn new() -> Self {
        let mut s = spec(
            "screen.read",
            // Read-only and local, so it works with Actions off. Its output is untrusted.
            Tier::Benign,
            "Read the text in the window the user is currently looking at (their screen), \
             e.g. an error message, web page, document, email or chat. Use it whenever the user \
             says 'this', 'here', 'on my screen' or asks about something they are looking at. \
             Also tells which buttons are there, where the cursor is, what is selected and what \
             else is open. Set whole_screen to read everything visible instead of one window.",
            json!({
                "type": "object",
                "properties": {
                    "whole_screen": {"type": "boolean", "description": "read the entire screen, not just the front window"}
                }
            }),
            &[
                "what's this error",
                "what's on my screen",
                "summarize this page",
                "read this for me",
                "explain what I'm looking at",
                "what does this say",
            ],
        );
        s.timeout_ms = 15_000;
        Self(s)
    }
}

#[async_trait]
impl Tool for ScreenRead {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn call(&self, args: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let whole = args["whole_screen"].as_bool().unwrap_or(false);
        let r = read(whole).await?;
        let get = |k: &str| r[k].as_str().unwrap_or_default().to_string();
        let (title, app, text) = (get("title"), get("app"), get("text"));
        if text.trim().is_empty() {
            return Err(ToolError::Failed(format!(
                "couldn't find any text in \u{201c}{title}\u{201d}"
            )));
        }
        let place = if app.is_empty() {
            title.clone()
        } else {
            format!("{title} ({app})")
        };
        Ok(ToolOutput {
            summary: format!("Read {} characters from {place}", text.chars().count()),
            data: {
                let mut d = json!({ "window": title, "app": app, "method": r["method"] });
                for k in ["cursor_in", "selected_text", "controls", "also_open"] {
                    if !r[k].is_null() {
                        d[k] = r[k].clone();
                    }
                }
                if text.chars().count() < 120 {
                    d["note"] = "There is little text here; it may be a picture or video. vision_look with source screen can describe it.".into();
                }
                d["text"] = text.into();
                d
            },
            untrusted: true,
            undo: None,
        })
    }
}

async fn read(whole_screen: bool) -> ToolResult<Value> {
    let mode = if whole_screen { "screen" } else { "auto" };
    super::winhelper::request(json!({ "cmd": "screen", "mode": mode })).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_is_read_only_and_findable() {
        let t = ScreenRead::new();
        assert_eq!(t.spec().tier, Tier::Benign);
        let mut r = crate::Registry::new();
        r.register(std::sync::Arc::new(ScreenRead::new()));
        for q in [
            "what's this error?",
            "summarize this page",
            "what's on my screen",
        ] {
            assert!(
                r.retrieve(q, 3).iter().any(|s| s.name == "screen.read"),
                "{q}"
            );
        }
    }

    /// Reads a real window: `cargo test -p neo-skills screen -- --ignored --nocapture`
    #[cfg(windows)]
    #[tokio::test]
    #[ignore]
    async fn reads_the_front_window() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: dir.path().into(),
            fs_read_roots: vec![],
            dry_run: false,
        };
        for run in 0..3 {
            let t = std::time::Instant::now();
            let out = ScreenRead::new().call(json!({}), &ctx).await.unwrap();
            eprintln!(
                "run {run}: {} via {} in {} ms",
                out.summary,
                out.data["method"],
                t.elapsed().as_millis()
            );
            assert!(out.untrusted);
        }
        let t = std::time::Instant::now();
        let all = ScreenRead::new()
            .call(json!({"whole_screen": true}), &ctx)
            .await
            .unwrap();
        eprintln!(
            "whole screen: {} in {} ms",
            all.summary,
            t.elapsed().as_millis()
        );
    }
}
