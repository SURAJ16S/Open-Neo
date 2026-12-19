//! Spoken file commands ("delete the file draft from my desktop") and questions about documents
//! ("summarise the rental contract pdf"), read by rules so they never depend on the model.

use serde_json::{Value, json};

use crate::intent::{Intent, clean};

/// Words for a document, and the file type they mean ("" = any).
const DOC_NOUNS: &[(&str, &str)] = &[
    ("word document", "docx"),
    ("word file", "docx"),
    ("excel file", "xlsx"),
    ("excel sheet", "xlsx"),
    ("text file", "txt"),
    ("powerpoint", "pptx"),
    ("presentation", "pptx"),
    ("spreadsheet", "xlsx"),
    ("pdf file", "pdf"),
    ("pdf", "pdf"),
    ("document", ""),
    ("file", ""),
    ("doc", ""),
];

/// "budget on my desktop" → ("budget", Some("desktop")).
fn split_place(s: &str) -> (&str, Option<&str>) {
    for join in [" from ", " on ", " in ", " inside "] {
        if let Some(i) = s.rfind(join) {
            let f = s[i + join.len()..].trim();
            let f = ["my ", "the "]
                .iter()
                .fold(f, |f, p| f.strip_prefix(p).unwrap_or(f));
            let named = f.strip_suffix(" folder");
            let f = named.unwrap_or(f).trim();
            let main = matches!(
                f.to_lowercase().as_str(),
                "desktop" | "documents" | "document" | "downloads" | "download"
            );
            if !f.is_empty() && (main || named.is_some()) {
                return (s[..i].trim(), Some(f));
            }
        }
    }
    (s.trim(), None)
}

fn strip<'a>(s: &'a str, prefixes: &[&str]) -> &'a str {
    let low = s.to_ascii_lowercase();
    prefixes
        .iter()
        .find(|p| low.starts_with(**p))
        .map_or(s, |p| s[p.len()..].trim())
}

/// "report.pdf" or "report dot pdf".
fn has_ext(s: &str) -> bool {
    let s = s.replace(" dot ", ".");
    s.rsplit_once('.').is_some_and(|(a, b)| {
        !a.is_empty() && (2..=4).contains(&b.len()) && b.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

/// The name in "the file budget", "my budget folder", "budget.xlsx". `None` when it isn't clear
/// that a file or folder is meant ("delete the last word").
fn named(s: &str) -> Option<String> {
    let s = strip(s, &["the ", "my ", "this ", "that ", "a "]);
    let low = s.to_ascii_lowercase();
    for noun in ["text file", "file", "folder", "document"] {
        for p in [
            format!("{noun} called "),
            format!("{noun} named "),
            format!("{noun} "),
        ] {
            if low.starts_with(&p) && s.len() > p.len() {
                return Some(s[p.len()..].trim().to_string());
            }
        }
        if let Some(i) = low.strip_suffix(&format!(" {noun}")).map(str::len) {
            return Some(s[..i].trim().to_string());
        }
    }
    has_ext(s).then(|| s.to_string())
}

fn tool(name: &'static str, args: Value) -> Option<Intent> {
    Some(Intent::Tool { name, args })
}

fn with_place(mut args: Value, place: Option<&str>) -> Value {
    if let Some(p) = place {
        args["folder"] = json!(p);
    }
    args
}

/// `t` is the sentence without "Hey Neo, please", capitals kept.
pub(crate) fn parse(t: &str) -> Option<Intent> {
    let t = t.trim().trim_end_matches(['.', '!', '?']);
    let low = t.to_ascii_lowercase();
    let (verb, _) = low.split_once(' ')?;
    let rest = t[verb.len()..].trim();
    match verb {
        "create" | "make" => {
            if let Some(what) = ["a copy of ", "copy of "].iter().find_map(|p| {
                rest.to_ascii_lowercase()
                    .starts_with(p)
                    .then(|| &rest[p.len()..])
            }) {
                let (what, place) = split_place(what);
                return tool(
                    "files.copy",
                    with_place(json!({ "name": named(what)? }), place),
                );
            }
            let what = strip(rest, &["a new ", "a ", "an ", "new ", "me a "]);
            let (what, place) = split_place(what);
            let l = what.to_ascii_lowercase();
            let (kind, after) = [
                ("folder", "folder"),
                ("text file", "file"),
                ("file", "file"),
            ]
            .iter()
            .find_map(|(p, k)| Some((*k, l.strip_prefix(p)?.len())))?;
            let name = what[what.len() - after..].trim();
            let name = strip(name, &["called ", "named ", "with the name "]);
            let name = match name {
                "" if kind == "folder" => "New folder",
                "" => "New file",
                n => n.trim_matches(['"', '“', '”']),
            };
            // "a file with my shopping list in it": the model has to write it.
            if name.to_ascii_lowercase().starts_with("with ") || name.split(' ').count() > 8 {
                return None;
            }
            tool(
                "files.create",
                with_place(json!({ "kind": kind, "name": name }), place),
            )
        }
        "delete" | "remove" | "trash" => {
            let (what, place) = split_place(rest);
            tool(
                "files.delete",
                with_place(json!({ "name": named(what)? }), place),
            )
        }
        "zip" | "compress" => {
            let (what, place) = split_place(strip(rest, &["up "]));
            let name = named(what).unwrap_or_else(|| strip(what, &["the ", "my "]).to_string());
            tool("files.zip", with_place(json!({ "name": name }), place))
        }
        "unzip" | "extract" => {
            let (what, place) = split_place(rest);
            let l = what.to_ascii_lowercase();
            let what = l.strip_suffix(" zip").map_or(what, |x| &what[..x.len()]);
            let name = match named(what) {
                Some(n) => n,
                None if verb == "unzip" => strip(what, &["the ", "my "]).to_string(),
                None if l.ends_with(" zip") => strip(what, &["the ", "my "]).to_string(),
                None => return None,
            };
            tool("files.unzip", with_place(json!({ "name": name }), place))
        }
        "rename" => {
            let i = rest.to_ascii_lowercase().rfind(" to ")?;
            let (what, place) = split_place(&rest[..i]);
            let name = named(what).unwrap_or_else(|| strip(what, &["the ", "my "]).to_string());
            let args = json!({ "name": name, "new_name": rest[i + 4..].trim() });
            tool("files.rename", with_place(args, place))
        }
        "copy" | "move" => {
            let l = rest.to_ascii_lowercase();
            let (i, n) = [" into ", " to "]
                .iter()
                .find_map(|w| Some((l.rfind(w)?, w.len())))?;
            let (what, place) = split_place(&rest[..i]);
            let to = strip(&rest[i + n..], &["my ", "the "]);
            let to = strip(to, &["folder called ", "folder "]);
            let to = to.strip_suffix(" folder").unwrap_or(to);
            if to.is_empty() || to.to_ascii_lowercase().ends_with("clipboard") {
                return None;
            }
            let args = with_place(json!({ "name": named(what)?, "to": to }), place);
            if verb == "copy" {
                return tool("files.copy", args);
            }
            let mut args = args;
            args["from"] = args["name"].take();
            args.as_object_mut()?.remove("name");
            tool("files.move", args)
        }
        _ => None,
    }
}

/// Which document is meant.
#[derive(Debug, PartialEq, Clone)]
pub enum Which {
    /// The one Neo read last: "it".
    Last,
    /// The one open in front, else the one read last: "this document".
    Current,
    Named {
        name: String,
        ext: &'static str,
        folder: Option<String>,
    },
}

/// A request to read a document. An empty `question` asks for a summary.
#[derive(Debug, PartialEq, Clone)]
pub struct DocAsk {
    pub which: Which,
    pub question: String,
}

fn which(s: &str) -> Option<Which> {
    let s = s.trim();
    if matches!(
        s,
        "this document"
            | "that document"
            | "the document"
            | "this file"
            | "that file"
            | "this pdf"
            | "that pdf"
            | "the pdf"
            | "the document i have open"
            | "the open document"
            | "the pdf i have open"
            | "the open pdf"
            | "this doc"
            | "the file i have open"
    ) {
        return Some(Which::Current);
    }
    let (what, folder) = split_place(s);
    let mut what = strip(what, &["the ", "my ", "this ", "that ", "a "]).to_string();
    let mut folder = folder.map(String::from);
    let mut newest = false;
    for (p, down) in [
        ("latest downloaded ", true),
        ("last downloaded ", true),
        ("most recent ", false),
        ("latest ", false),
        ("newest ", false),
        ("last ", false),
        ("recent ", false),
    ] {
        if let Some(r) = what.strip_prefix(p) {
            newest = true;
            if down {
                folder.get_or_insert("downloads".into());
            }
            what = r.to_string();
            break;
        }
    }
    let mut ext = "";
    let mut noun = has_ext(&what);
    for (n, e) in DOC_NOUNS {
        let cut = [
            what.strip_prefix(&format!("{n} called ")),
            what.strip_prefix(&format!("{n} named ")),
            what.strip_suffix(&format!(" {n}")),
        ]
        .into_iter()
        .flatten()
        .next()
        .map(str::to_string)
        .or_else(|| (what == *n).then(String::new));
        if let Some(rest) = cut {
            (what, ext, noun) = (rest, e, true);
            break;
        }
    }
    // Bare "summarise the file" names nothing; "the latest file" does.
    (noun && (newest || !what.is_empty())).then(|| Which::Named {
        name: what.trim().to_string(),
        ext,
        folder,
    })
}

/// "Summarise my latest PDF", "what does the lease document say about pets". `has_last`: a
/// document was read recently, so "it" can mean that one.
pub fn doc_ask(text: &str, has_last: bool) -> Option<DocAsk> {
    let u = clean(text);
    let current = |s: &str| has_last && matches!(s.trim(), "it" | "that" | "this");
    let find = |s: &str| {
        if current(s) {
            Some(Which::Last)
        } else {
            which(s)
        }
    };
    // What does X say (about Q)
    for p in ["what does ", "does "] {
        if let Some(r) = u.strip_prefix(p) {
            for verb in [" say about ", " mention ", " say on "] {
                if let Some((x, q)) = r.split_once(verb) {
                    return find(x).map(|which| DocAsk {
                        which,
                        question: q.trim().to_string(),
                    });
                }
            }
            if let Some(x) = r.strip_suffix(" say") {
                return find(x).map(|which| DocAsk {
                    which,
                    question: String::new(),
                });
            }
        }
    }
    // According to X, Q / in X, Q
    for p in ["according to ", "in "] {
        if let Some((x, q)) = u.strip_prefix(p).and_then(|r| r.split_once(", ")) {
            return find(x).map(|which| DocAsk {
                which,
                question: q.trim().to_string(),
            });
        }
    }
    for p in [
        "summarise ",
        "summarize ",
        "sum up ",
        "give me a summary of ",
        "give a summary of ",
        "read ",
        "read me ",
        "what's in ",
        "what is in ",
        "what's ",
        "tell me what's in ",
    ] {
        let Some(x) = u.strip_prefix(p) else { continue };
        let x = match p {
            "what's " => match x.strip_suffix(" about") {
                Some(x) => x,
                None => continue,
            },
            // "read it", "what's in it" may be about the screen.
            _ if !p.contains("sum") && matches!(x, "it" | "that" | "this") => return None,
            _ => x,
        };
        if let Some(which) = find(x) {
            return Some(DocAsk {
                which,
                question: String::new(),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn got(t: &str) -> Option<(&'static str, Value)> {
        match crate::parse_intent(t) {
            Some(Intent::Tool { name, args }) if name.starts_with("files.") => Some((name, args)),
            _ => None,
        }
    }

    #[test]
    fn file_commands() {
        for (t, name, args) in [
            (
                "Create a folder called Tax Papers on my desktop.",
                "files.create",
                json!({"kind": "folder", "name": "Tax Papers", "folder": "desktop"}),
            ),
            (
                "Neo, please make a new text file named ideas in the Work folder",
                "files.create",
                json!({"kind": "file", "name": "ideas", "folder": "Work"}),
            ),
            (
                "make a new folder",
                "files.create",
                json!({"kind": "folder", "name": "New folder"}),
            ),
            (
                "delete the file Old Notes from downloads",
                "files.delete",
                json!({"name": "Old Notes", "folder": "downloads"}),
            ),
            (
                "delete report.txt",
                "files.delete",
                json!({"name": "report.txt"}),
            ),
            (
                "delete the test folder",
                "files.delete",
                json!({"name": "test"}),
            ),
            (
                "rename draft.docx to Final Report",
                "files.rename",
                json!({"name": "draft.docx", "new_name": "Final Report"}),
            ),
            (
                "rename the folder stuff on my desktop to Old Projects",
                "files.rename",
                json!({"name": "stuff", "new_name": "Old Projects", "folder": "desktop"}),
            ),
            (
                "copy the budget file to documents",
                "files.copy",
                json!({"name": "budget", "to": "documents"}),
            ),
            (
                "make a copy of the resume file",
                "files.copy",
                json!({"name": "resume"}),
            ),
            (
                "move the file invoice from downloads to my documents folder",
                "files.move",
                json!({"from": "invoice", "to": "documents", "folder": "downloads"}),
            ),
            (
                "zip the photos folder",
                "files.zip",
                json!({"name": "photos"}),
            ),
            (
                "unzip photos.zip in downloads",
                "files.unzip",
                json!({"name": "photos.zip", "folder": "downloads"}),
            ),
            (
                "extract the photos zip",
                "files.unzip",
                json!({"name": "photos"}),
            ),
        ] {
            assert_eq!(got(t), Some((name, args)), "{t}");
        }
        // Editing text, windows and everything else stays what it was.
        for t in [
            "delete the last word",
            "delete that",
            "remove the last three words",
            "copy this",
            "copy the text",
            "copy that to the clipboard",
            "move chrome to the left",
            "move this window to the right",
            "make a note that the file is late",
            "make the screen brighter",
            "create a routine called movie time that dims the screen",
            "extract the main idea",
            "delete the reminder to call mom",
            "make a file with my shopping list in it",
        ] {
            assert_eq!(got(t), None, "{t}");
        }
    }

    #[test]
    fn document_questions() {
        let named = |name: &str, ext: &'static str, folder: Option<&str>| Which::Named {
            name: name.into(),
            ext,
            folder: folder.map(Into::into),
        };
        for (t, w, q) in [
            (
                "Summarise the rental contract PDF.",
                named("rental contract", "pdf", None),
                "",
            ),
            ("summarize my latest pdf", named("", "pdf", None), ""),
            (
                "what's in the last downloaded document",
                named("", "", Some("downloads")),
                "",
            ),
            (
                "read the meeting notes file on my desktop",
                named("meeting notes", "", Some("desktop")),
                "",
            ),
            (
                "what does report.docx say about sales",
                named("report.docx", "", None),
                "sales",
            ),
            (
                "what does the lease document say about pets?",
                named("lease", "", None),
                "pets",
            ),
            ("what does this pdf say", Which::Current, ""),
            (
                "what's the budget spreadsheet about",
                named("budget", "xlsx", None),
                "",
            ),
            (
                "In the lease document, who pays for repairs?",
                named("lease", "", None),
                "who pays for repairs",
            ),
            ("summarize this document", Which::Current, ""),
        ] {
            let want = DocAsk {
                which: w,
                question: q.into(),
            };
            assert_eq!(doc_ask(t, false), Some(want), "{t}");
        }
        let it = doc_ask("what does it say about rent", true).unwrap();
        assert_eq!((it.which, it.question.as_str()), (Which::Last, "rent"));
        for t in [
            "what does it say about rent",
            "read the screen",
            "read this",
            "what's in the file menu",
            "what's the weather",
            "summarise this page",
            "summarise the news",
            "what does photosynthesis mean",
            "in the morning, what should i do",
            "summarise the file",
        ] {
            assert_eq!(doc_ask(t, false), None, "{t}");
        }
        assert_eq!(doc_ask("read it", true), None);
    }
}
