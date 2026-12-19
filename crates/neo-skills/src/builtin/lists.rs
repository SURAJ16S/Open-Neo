//! To-do, shopping and any other named list, kept in `lists.json` on this PC.

use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::spec;
use crate::store::JsonStore;
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

type Lists = BTreeMap<String, Vec<String>>;

fn store(dir: &Path) -> JsonStore<Lists> {
    JsonStore::new(dir, "lists.json")
}

fn failed(s: impl Into<String>) -> ToolError {
    ToolError::Failed(s.into())
}

/// "my grocery list" → "shopping", "To Do" → "to-do"; "" when no list was named.
pub fn list_name(said: &str) -> String {
    let t = said.to_lowercase().replace('-', " ");
    let words: Vec<&str> = t
        .split_whitespace()
        .filter(|w| !matches!(*w, "my" | "the" | "our" | "a" | "list" | "lists"))
        .collect();
    match words.join(" ").as_str() {
        "grocery" | "groceries" | "shopping" | "buying" => "shopping".into(),
        "todo" | "to do" | "to dos" | "todos" | "task" | "tasks" | "things to do" => "to-do".into(),
        n => n.into(),
    }
}

/// "milk", "milk and eggs", "milk, eggs and bread".
pub fn spoken(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [all @ .., last] => format!("{} and {last}", all.join(", ")),
    }
}

fn same(a: &str, b: &str) -> bool {
    let n = |s: &str| {
        let s = s.trim().to_lowercase();
        let s = s.strip_prefix("the ").unwrap_or(&s).to_string();
        s.strip_suffix('s').unwrap_or(&s).to_string()
    };
    n(a) == n(b)
}

/// Where `want` is: the same words, else the only item that has all its words.
fn position(items: &[String], want: &str) -> Option<usize> {
    if let Some(i) = items.iter().position(|x| same(x, want)) {
        return Some(i);
    }
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !matches!(*w, "" | "the" | "a" | "my"))
            .map(str::to_string)
            .collect()
    };
    let w = words(want);
    let mut hits = (0..items.len()).filter(|i| {
        let have = words(&items[*i]);
        !w.is_empty() && w.iter().all(|x| have.contains(x))
    });
    let one = hits.next();
    if hits.next().is_some() { None } else { one }
}

/// The list meant: as named, or the only one there is.
fn pick(all: &Lists, said: &str) -> ToolResult<String> {
    let name = list_name(said);
    if !name.is_empty() {
        return Ok(name);
    }
    let mut filled = all.iter().filter(|(_, v)| !v.is_empty()).map(|(k, _)| k);
    match (filled.next(), filled.next()) {
        (Some(k), None) => Ok(k.clone()),
        (None, _) => Ok("to-do".into()),
        _ => {
            let names: Vec<String> = all.keys().cloned().collect();
            Err(failed(format!(
                "which list: {}?",
                spoken(&names).replace(" and ", " or ")
            )))
        }
    }
}

pub struct ListChange(ToolSpec);
impl ListChange {
    pub fn new() -> Self {
        let mut s = spec(
            "list.change",
            Tier::Reversible,
            "Change one of the user's lists (shopping, to-do or any other name): add items, remove them, mark them done (takes them off), or clear the whole list.",
            json!({
                "type": "object",
                "properties": {
                    "action": {"enum": ["add", "remove", "done", "clear"]},
                    "list": {"type": "string", "description": "e.g. shopping or to-do"},
                    "items": {"type": "array", "items": {"type": "string"}, "description": "one entry per item"}
                },
                "required": ["action"]
            }),
            &[
                "add milk and eggs to my shopping list",
                "put call the bank on my to do list",
                "take milk off the shopping list",
                "mark pay rent as done",
            ],
        );
        s.undoable = true;
        Self(s)
    }
}

#[async_trait]
impl Tool for ListChange {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let action = arg_str(&args, "action")?.to_string();
        let items: Vec<String> = args["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| i.as_str())
            .map(|i| i.trim().to_string())
            .filter(|i| !i.is_empty())
            .collect();
        if items.is_empty() && action != "clear" {
            return Err(ToolError::InvalidArgs("no `items` given".into()));
        }
        let s = store(&ctx.data_dir);
        let mut all = s.load()?;
        let said = args["list"].as_str().unwrap_or("");
        let taking = action == "remove" || action == "done";
        // "Mark pay rent as done" without naming a list: the one it is on.
        let holder = || {
            let mut on = all
                .iter()
                .filter(|(_, v)| items.iter().all(|i| position(v, i).is_some()));
            let one = on.next().map(|(k, _)| k.clone());
            if on.next().is_some() { None } else { one }
        };
        let found = if taking && list_name(said).is_empty() {
            holder()
        } else {
            None
        };
        let name = match found {
            Some(n) => n,
            None => pick(&all, said)?,
        };
        let list = all.entry(name.clone()).or_default();
        let before = list.clone();
        let summary = match action.as_str() {
            "add" => {
                let (old, new): (Vec<String>, Vec<String>) = items
                    .into_iter()
                    .partition(|i| before.iter().any(|b| same(b, i)));
                list.extend(new.iter().cloned());
                if new.is_empty() {
                    let is = if old.len() == 1 { "is" } else { "are" };
                    format!("{} {is} already on your {name} list.", spoken(&old))
                } else {
                    format!("Added {} to your {name} list.", spoken(&new))
                }
            }
            "clear" => {
                list.clear();
                match before.is_empty() {
                    true => format!("Your {name} list is already empty."),
                    false => format!("Your {name} list is empty now. Say undo to get it back."),
                }
            }
            _ => {
                for i in &items {
                    let at = position(list, i)
                        .ok_or_else(|| failed(format!("I don't see {i} on your {name} list")))?;
                    list.remove(at);
                }
                let left = match list.len() {
                    0 => format!("That was the last thing on your {name} list."),
                    1 => format!("One thing left on your {name} list: {}.", list[0]),
                    n => format!("{n} things left on your {name} list."),
                };
                match action.as_str() {
                    "done" => format!("Nice. {left}"),
                    _ => format!("Took {} off. {left}", spoken(&items)),
                }
            }
        };
        let changed = *list != before;
        if changed {
            all.retain(|_, v| !v.is_empty());
            s.save(&all)?;
        }
        Ok(ToolOutput {
            summary,
            data: json!({ "list": name }),
            undo: changed.then(|| json!({ "list": name, "before": before })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, r: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        let before: Vec<String> =
            serde_json::from_value(r["before"].clone()).map_err(|e| failed(e.to_string()))?;
        let name = r["list"].as_str().unwrap_or_default().to_string();
        store(&ctx.data_dir).update(|all| {
            all.insert(name, before);
            all.retain(|_, v| !v.is_empty());
        })
    }
}

pub struct ListShow(ToolSpec);
impl ListShow {
    pub fn new() -> Self {
        Self(spec(
            "list.show",
            Tier::Benign,
            "Read out one of the user's lists (shopping, to-do or another name), or say which lists exist when none is named.",
            json!({
                "type": "object",
                "properties": {"list": {"type": "string", "description": "e.g. shopping or to-do"}}
            }),
            &[
                "what's on my shopping list",
                "read my to do list",
                "what lists do I have",
            ],
        ))
    }
}

#[async_trait]
impl Tool for ListShow {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let all = store(&ctx.data_dir).load()?;
        let mut name = list_name(args["list"].as_str().unwrap_or(""));
        if name.is_empty() && all.len() == 1 {
            name = all.keys().next().cloned().unwrap_or_default();
        }
        let summary = if name.is_empty() {
            let names: Vec<String> = all
                .iter()
                .map(|(k, v)| format!("{k} with {}", v.len()))
                .collect();
            match names.is_empty() {
                true => "You have no lists yet. Say, for example: add milk to my shopping list."
                    .to_string(),
                false => format!("Your lists: {}.", spoken(&names)),
            }
        } else {
            match all.get(&name) {
                Some(v) => format!("On your {name} list: {}.", spoken(v)),
                None => format!("Your {name} list is empty."),
            }
        };
        Ok(ToolOutput {
            summary,
            data: json!({ "lists": all }),
            ..ToolOutput::text("")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn add_take_off_clear_and_undo() {
        let d = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: d.path().into(),
            fs_read_roots: vec![],
            dry_run: false,
        };
        let (c, s) = (ListChange::new(), ListShow::new());
        let go = |a: &str, l: &str, i: &[&str]| json!({"action": a, "list": l, "items": i});
        let add = |l, i| c.call(go("add", l, i), &ctx);
        let o = add("my grocery list", &["milk", "eggs", "bread"]).await;
        assert_eq!(
            o.unwrap().summary,
            "Added milk, eggs and bread to your shopping list."
        );
        let o = add("shopping", &["Milk"]).await.unwrap();
        assert!(o.summary.contains("already"));
        add("to do", &["pay the rent", "call Sam"]).await.unwrap();
        let r = s.call(json!({"list": "shopping"}), &ctx).await.unwrap();
        assert_eq!(r.summary, "On your shopping list: milk, eggs and bread.");
        let r = s.call(json!({}), &ctx).await.unwrap();
        assert_eq!(r.summary, "Your lists: shopping with 3 and to-do with 2.");
        // No list named: it is found where it is.
        let o = c.call(go("done", "", &["rent"]), &ctx).await.unwrap();
        assert_eq!(
            o.summary,
            "Nice. One thing left on your to-do list: call Sam."
        );
        c.undo(&o.undo.unwrap(), &ctx).await.unwrap();
        let o = c.call(go("remove", "shopping", &["cheese"]), &ctx).await;
        assert!(o.unwrap_err().to_string().contains("don't see cheese"));
        let o = c.call(go("clear", "shopping", &[]), &ctx).await.unwrap();
        assert_eq!(store(d.path()).load().unwrap().len(), 1);
        c.undo(&o.undo.unwrap(), &ctx).await.unwrap();
        let all = store(d.path()).load().unwrap();
        assert_eq!((all["shopping"].len(), all["to-do"].len()), (3, 2));
        // Two lists and none named: ask.
        assert!(add("", &["x"]).await.is_err());
    }
}
