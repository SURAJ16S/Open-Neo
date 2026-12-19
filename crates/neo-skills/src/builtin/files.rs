//! File search/open/move (MVP stories 7 and 8). Every path is checked against the
//! configured read roots, so the model can't wander into system folders.

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::spec;
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

pub(super) const MAX_VISITED: usize = 50_000;
pub(super) const MAX_DEPTH: usize = 8;
pub(super) const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    "AppData",
    "$RECYCLE.BIN",
    "__pycache__",
    ".venv",
];

/// Lexically normalise (resolve `.`/`..`) without touching the filesystem.
pub(super) fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn lower(p: &Path) -> String {
    p.to_string_lossy().to_lowercase().replace('\\', "/")
}

/// Is `p` inside one of `roots`? Case-insensitive (Windows paths).
pub fn within_roots(p: &Path, roots: &[PathBuf]) -> bool {
    let p = lower(&normalize(p));
    roots.iter().any(|r| {
        let r = lower(&normalize(r));
        let r = r.trim_end_matches('/');
        p == r || p.starts_with(&format!("{r}/"))
    })
}

pub(super) fn checked(path: &str, ctx: &ToolCtx) -> ToolResult<PathBuf> {
    let p = normalize(Path::new(path));
    if !p.is_absolute() {
        return Err(ToolError::InvalidArgs(format!(
            "`{path}` must be an absolute path"
        )));
    }
    if !within_roots(&p, &ctx.fs_read_roots) {
        return Err(ToolError::Denied(format!(
            "`{}` is outside the folders Neo may access",
            p.display()
        )));
    }
    Ok(p)
}

pub struct FilesSearch(ToolSpec);
impl FilesSearch {
    pub fn new() -> Self {
        Self(spec(
            "files.search",
            Tier::Reversible,
            "Find files by words in their name, newest first, in the user's Documents, Downloads and Desktop. \
             Optionally filter by extension (e.g. pdf).",
            json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "words in the file name; may be empty when ext is given"},
                    "ext": {"type": "string", "description": "extension without dot, e.g. pdf"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 25}
                },
                "required": ["query"]
            }),
            &[
                "find my latest PDF about taxes",
                "where is the resume file",
                "search files",
            ],
        ))
    }
}

pub fn search(
    roots: &[PathBuf],
    query: &str,
    ext: Option<&str>,
    limit: usize,
) -> Vec<(PathBuf, SystemTime)> {
    let words: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let ext = ext.map(|e| e.trim_start_matches('.').to_lowercase());
    let mut hits = Vec::new();
    let mut visited = 0;
    let mut stack: Vec<(PathBuf, usize)> = roots.iter().map(|r| (r.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            if visited > MAX_VISITED {
                break;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if depth < MAX_DEPTH
                    && !name.starts_with('.')
                    && !SKIP_DIRS.iter().any(|s| s.eq_ignore_ascii_case(&name))
                {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if let Some(e) = &ext
                && path.extension().map(|x| x.to_string_lossy().to_lowercase()) != Some(e.clone())
            {
                continue;
            }
            if words.iter().all(|w| name.contains(w.as_str())) {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                hits.push((path, mtime));
            }
        }
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.1));
    hits.truncate(limit);
    hits
}

#[async_trait]
impl Tool for FilesSearch {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let query = arg_str(&args, "query")?.to_string();
        let ext = args["ext"].as_str().map(str::to_string);
        if query.trim().is_empty() && ext.is_none() {
            return Err(ToolError::InvalidArgs(
                "give a query or an extension".into(),
            ));
        }
        let limit = args["limit"].as_u64().unwrap_or(5) as usize;
        let roots = ctx.fs_read_roots.clone();
        let hits =
            tokio::task::spawn_blocking(move || search(&roots, &query, ext.as_deref(), limit))
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;
        if hits.is_empty() {
            return Ok(ToolOutput::text("No matching files."));
        }
        let paths: Vec<String> = hits.iter().map(|(p, _)| p.display().to_string()).collect();
        Ok(ToolOutput {
            summary: format!(
                "Found {} file(s); newest first:\n{}",
                paths.len(),
                paths.join("\n")
            ),
            data: json!({ "paths": paths }),
            untrusted: true, // file names are external content
            undo: None,
        })
    }
}

pub struct FilesOpen(ToolSpec);
impl FilesOpen {
    pub fn new() -> Self {
        Self(spec(
            "files.open",
            Tier::Reversible,
            "Open a file with its default app. Use a full path from files.search.",
            json!({"type": "object", "properties": {"path": {"type": "string", "minLength": 3}}, "required": ["path"]}),
            &["open it", "open that PDF"],
        ))
    }
}

#[async_trait]
impl Tool for FilesOpen {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let p = checked(arg_str(&args, "path")?, ctx)?;
        if !p.is_file() {
            return Err(ToolError::Failed(format!(
                "`{}` doesn't exist",
                p.display()
            )));
        }
        if !ctx.dry_run {
            super::system::launch(&p.to_string_lossy()).await?;
        }
        Ok(ToolOutput::text(format!(
            "Opening {}.",
            p.file_name().unwrap_or_default().to_string_lossy()
        )))
    }
}

pub struct FilesMove(ToolSpec);
impl FilesMove {
    pub fn new() -> Self {
        let mut s = spec(
            "files.move",
            Tier::Destructive,
            "Move a file or folder into another folder. Never overwrites. Always asks the user first and can be undone.",
            json!({
                "type": "object",
                "properties": {
                    "from": {"type": "string", "minLength": 1, "description": "name of the file or folder, or its full path"},
                    "folder": {"type": "string", "description": "where it is now, only if the user says so"},
                    "to": {"type": "string", "minLength": 1, "description": "destination folder, or a full new path"}
                },
                "required": ["from", "to"]
            }),
            &[
                "move the invoice to Documents",
                "move that file to the desktop",
            ],
        );
        s.undoable = true;
        Self(s)
    }
}

fn do_move(from: &Path, to: &Path) -> ToolResult<()> {
    if to.exists() {
        return Err(ToolError::Failed(format!(
            "`{}` already exists; not overwriting",
            to.display()
        )));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ToolError::Failed(e.to_string()))?;
    }
    std::fs::rename(from, to).map_err(|e| ToolError::Failed(format!("move failed: {e}")))
}

#[async_trait]
impl Tool for FilesMove {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    fn ask(&self, args: &Value) -> Option<String> {
        let (from, to) = (arg_str(args, "from").ok()?, arg_str(args, "to").ok()?);
        let name = Path::new(from).file_name()?.to_string_lossy();
        Some(format!(
            "Move “{name}” to {}\n{from}",
            super::fileops::place(Path::new(to))
        ))
    }
    async fn prepare(&self, args: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        use super::fileops::{Want, changeable, folder, resolve};
        let place = args["folder"].as_str();
        let from = resolve(arg_str(&args, "from")?, place, None, Want::Any, false, ctx)?;
        changeable(&from, ctx)?;
        let to = arg_str(&args, "to")?;
        let mut to = if Path::new(to).is_absolute() {
            checked(to, ctx)?
        } else {
            folder(to, ctx)?
        };
        if to.is_dir() {
            to = to.join(from.file_name().unwrap_or_default());
        }
        if from.is_dir() && within_roots(&to, std::slice::from_ref(&from)) {
            return Err(ToolError::Failed("a folder can't go inside itself".into()));
        }
        Ok(json!({ "from": from, "to": to }))
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let from = checked(arg_str(&args, "from")?, ctx)?;
        let mut to = checked(arg_str(&args, "to")?, ctx)?;
        if !from.exists() {
            return Err(ToolError::Failed(format!(
                "`{}` doesn't exist",
                from.display()
            )));
        }
        if to.is_dir() {
            to = to.join(from.file_name().unwrap_or_default());
        }
        if !ctx.dry_run {
            do_move(&from, &to)?;
        }
        Ok(ToolOutput {
            summary: format!(
                "Moved {} to {}.",
                from.file_name().unwrap_or_default().to_string_lossy(),
                super::fileops::place(&to)
            ),
            data: json!({ "path": to }),
            undo: Some(json!({ "from": from, "to": to })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        let from = PathBuf::from(receipt["from"].as_str().unwrap_or_default());
        let to = PathBuf::from(receipt["to"].as_str().unwrap_or_default());
        if ctx.dry_run {
            Ok(())
        } else {
            do_move(&to, &from)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_checks() {
        let roots = vec![PathBuf::from("C:/Users/me/Documents")];
        assert!(within_roots(
            Path::new("C:\\Users\\me\\documents\\a.pdf"),
            &roots
        ));
        assert!(!within_roots(
            Path::new("C:/Users/me/Documents/../../../Windows/x"),
            &roots
        ));
        assert!(!within_roots(
            Path::new("C:/Users/me/DocumentsEvil/a"),
            &roots
        ));
    }

    fn setup() -> (tempfile::TempDir, ToolCtx) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("Docs");
        std::fs::create_dir_all(root.join("tax/2025")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("tax/2025/Tax Return 2025.pdf"), "a").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(root.join("tax/tax-notes.txt"), "b").unwrap();
        std::fs::write(root.join("node_modules/tax.pdf"), "c").unwrap();
        let ctx = ToolCtx {
            data_dir: d.path().into(),
            fs_read_roots: vec![root],
            dry_run: false,
        };
        (d, ctx)
    }

    #[test]
    fn search_filters_and_skips() {
        let (_d, ctx) = setup();
        let hits = search(&ctx.fs_read_roots, "tax", None, 10);
        assert_eq!(hits.len(), 2, "node_modules skipped: {hits:?}");
        assert!(hits[0].0.ends_with("tax-notes.txt"), "newest first");
        let pdfs = search(&ctx.fs_read_roots, "tax 2025", Some("PDF"), 10);
        assert_eq!(pdfs.len(), 1);
    }

    #[tokio::test]
    async fn move_and_undo() {
        let (_d, ctx) = setup();
        let root = ctx.fs_read_roots[0].clone();
        let from = root.join("tax/tax-notes.txt");
        let out = FilesMove::new()
            .call(
                json!({"from": from, "to": root.join("archive/notes.txt")}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!from.exists() && root.join("archive/notes.txt").exists());
        FilesMove::new()
            .undo(out.undo.as_ref().unwrap(), &ctx)
            .await
            .unwrap();
        assert!(from.exists());
    }

    #[tokio::test]
    async fn move_refuses_outside_roots_and_overwrite() {
        let (d, ctx) = setup();
        let root = ctx.fs_read_roots[0].clone();
        let outside = d.path().join("evil.txt");
        let r = FilesMove::new()
            .call(
                json!({"from": root.join("tax/tax-notes.txt"), "to": outside}),
                &ctx,
            )
            .await;
        assert!(matches!(r, Err(ToolError::Denied(_))));
        std::fs::write(root.join("x.txt"), "").unwrap();
        let r = FilesMove::new()
            .call(
                json!({"from": root.join("tax/tax-notes.txt"), "to": root.join("x.txt")}),
                &ctx,
            )
            .await;
        assert!(r.unwrap_err().to_string().contains("not overwriting"));
    }
}
