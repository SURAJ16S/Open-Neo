//! Notes and the user profile ("call me Boss", MVP story 9). JSON files for now; the
//! SQLite memory store with curator and retrieval replaces this in sprint week 9.

use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use neo_core::Tier;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::spec;
use crate::store::JsonStore;
use crate::{Tool, ToolCtx, ToolOutput, ToolResult, ToolSpec, arg_str};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub ts: u64,
    pub text: String,
}

fn notes(dir: &Path) -> JsonStore<Vec<Note>> {
    JsonStore::new(dir, "notes.json")
}

fn profile(dir: &Path) -> JsonStore<BTreeMap<String, String>> {
    JsonStore::new(dir, "profile.json")
}

/// The user profile, injected into every prompt (master plan §26).
pub fn load_profile(dir: &Path) -> BTreeMap<String, String> {
    profile(dir).load().unwrap_or_default()
}

pub struct NotesAdd(ToolSpec);
impl NotesAdd {
    pub fn new() -> Self {
        Self(spec(
            "notes.add",
            Tier::Reversible,
            "Save a short reminder note inside Neo's own memory. NOT for the Notepad app: if the user mentions Notepad, a text editor, or wants text typed or written in an app, use app_type instead.",
            json!({"type": "object", "properties": {"text": {"type": "string", "minLength": 1}}, "required": ["text"]}),
            &[
                "take a note",
                "note that the wifi password is on the fridge",
                "write this down",
            ],
        ))
    }
}

#[async_trait]
impl Tool for NotesAdd {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let text = arg_str(&args, "text")?.trim().to_string();
        let n = notes(&ctx.data_dir).update(|v| {
            v.push(Note {
                ts: neo_core::now_ms(),
                text,
            });
            v.len()
        })?;
        Ok(ToolOutput::text(format!("Saved. You have {n} notes.")))
    }
}

pub struct NotesList(ToolSpec);
impl NotesList {
    pub fn new() -> Self {
        Self(spec(
            "notes.list",
            Tier::Benign,
            "List the user's most recent notes, optionally filtered by a search word.",
            json!({"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 50}}}),
            &["read my notes", "what notes do I have about wifi"],
        ))
    }
}

#[async_trait]
impl Tool for NotesList {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let q = args["query"].as_str().unwrap_or("").to_lowercase();
        let limit = args["limit"].as_u64().unwrap_or(10) as usize;
        let all = notes(&ctx.data_dir).load()?;
        let hits: Vec<&Note> = all
            .iter()
            .rev()
            .filter(|n| q.is_empty() || n.text.to_lowercase().contains(&q))
            .take(limit)
            .collect();
        let summary = if hits.is_empty() {
            "No matching notes.".to_string()
        } else {
            hits.iter()
                .map(|n| format!("- {}", n.text))
                .collect::<Vec<_>>()
                .join("\n")
        };
        // Notes are the user's own text, but may contain pasted content: treat as untrusted.
        Ok(ToolOutput {
            summary,
            untrusted: true,
            ..ToolOutput::text("")
        })
    }
}

pub struct Remember(ToolSpec);
impl Remember {
    pub fn new() -> Self {
        Self(spec(
            "memory.remember",
            Tier::Reversible,
            "Remember a lasting fact or preference about the user, as a short key and value. \
             Use key `preferred_name` when the user says what to call them.",
            json!({
                "type": "object",
                "properties": {
                    "key": {"type": "string", "minLength": 1, "description": "snake_case, e.g. preferred_name, city, manager"},
                    "value": {"type": "string", "minLength": 1}
                },
                "required": ["key", "value"]
            }),
            &[
                "call me Boss",
                "remember that my manager is Priya",
                "I moved to Pune",
            ],
        ))
    }
}

#[async_trait]
impl Tool for Remember {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let key = normalize_key(arg_str(&args, "key")?);
        let value = arg_str(&args, "value")?.trim().to_string();
        // Anyone may share a name with another assistant, but not with Neo itself: that is a
        // misheard "Neo", and the model would no longer know who is who.
        if key == "preferred_name"
            && value
                .trim_end_matches(['.', '!'])
                .eq_ignore_ascii_case("neo")
        {
            return Err(crate::ToolError::Failed(
                "that's my own name, so I may have misheard. What should I call you?".into(),
            ));
        }
        let old = profile(&ctx.data_dir).update(|p| p.insert(key.clone(), value.clone()))?;
        let summary = match &old {
            Some(o) if *o != value => format!("Updated {key}: {o} → {value}."),
            _ => format!("Remembered {key} = {value}."),
        };
        Ok(ToolOutput {
            summary,
            undo: Some(json!({ "key": key, "previous": old })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        let key = receipt["key"].as_str().unwrap_or_default().to_string();
        let prev = receipt["previous"].as_str().map(str::to_string);
        profile(&ctx.data_dir).update(|p| match prev {
            Some(v) => p.insert(key, v),
            None => p.remove(&key),
        })?;
        Ok(())
    }
}

pub struct Recall(ToolSpec);
impl Recall {
    pub fn new() -> Self {
        Self(spec(
            "memory.recall",
            Tier::Benign,
            "List everything Neo remembers about the user.",
            json!({"type": "object", "properties": {}}),
            &["what do you know about me", "what's my manager's name"],
        ))
    }
}

#[async_trait]
impl Tool for Recall {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, _: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let p = load_profile(&ctx.data_dir);
        let summary = if p.is_empty() {
            "I don't know anything about you yet.".into()
        } else {
            p.iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok(ToolOutput::text(summary))
    }
}

fn normalize_key(k: &str) -> String {
    let k = k.trim().to_lowercase().replace([' ', '-'], "_");
    match k.as_str() {
        "name" | "nickname" | "call_me" | "user_name" => "preferred_name".into(),
        _ => k,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(dir: &Path) -> ToolCtx {
        ToolCtx {
            data_dir: dir.into(),
            fs_read_roots: vec![],
            dry_run: true,
        }
    }

    #[tokio::test]
    async fn neos_own_name_is_not_saved_as_the_users() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        for (name, ok) in [("Neo", false), ("neo.", false), ("Siri", true)] {
            let r = Remember::new()
                .call(json!({"key": "preferred_name", "value": name}), &c)
                .await;
            assert_eq!(r.is_ok(), ok, "{name}");
        }
    }

    #[tokio::test]
    async fn preference_survives_restart_and_undo() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        let out = Remember::new()
            .call(json!({"key": "name", "value": "Boss"}), &c)
            .await
            .unwrap();
        // "Restart": a fresh load from disk.
        assert_eq!(
            load_profile(d.path())
                .get("preferred_name")
                .map(String::as_str),
            Some("Boss")
        );
        Remember::new()
            .undo(out.undo.as_ref().unwrap(), &c)
            .await
            .unwrap();
        assert!(load_profile(d.path()).is_empty());
    }

    #[tokio::test]
    async fn notes_add_and_filter() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        NotesAdd::new()
            .call(json!({"text": "wifi pw on fridge"}), &c)
            .await
            .unwrap();
        NotesAdd::new()
            .call(json!({"text": "buy milk"}), &c)
            .await
            .unwrap();
        let out = NotesList::new()
            .call(json!({"query": "WIFI"}), &c)
            .await
            .unwrap();
        assert_eq!(out.summary, "- wifi pw on fridge");
        assert!(out.untrusted);
    }
}
