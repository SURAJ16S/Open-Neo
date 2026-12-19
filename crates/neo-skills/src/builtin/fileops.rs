//! Create, copy, rename, delete, zip and unzip, by name ("the file budget on my desktop").
//!
//! A spoken name is turned into one exact path in [`Tool::prepare`], before the permission check,
//! so the approval card and the audit log show what will really be touched. Nothing is ever
//! overwritten, and "delete" only means the Recycle Bin, which Undo can bring things back from.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::files::{MAX_DEPTH, MAX_VISITED, SKIP_DIRS, checked, normalize, within_roots};
use super::spec;
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

/// Most that one copy, zip or unzip may handle.
const MAX_BYTES: u64 = 4 << 30;
const MAX_ENTRIES: usize = 20_000;
/// Text files Neo may create. Anything else needs its own program to be a valid file.
const TEXT_EXT: &[&str] = &["txt", "md", "csv"];

fn failed(e: impl std::fmt::Display) -> ToolError {
    ToolError::Failed(e.to_string())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Want {
    File,
    Folder,
    Any,
}

/// Letters and digits only, so "budget 2026" finds "Budget_2026.xlsx".
fn norm(s: &str) -> String {
    let s: String = s
        .to_lowercase()
        .replace(" dot ", ".")
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .unwrap_or(p.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Every file and folder below `start` (shallowest first), without links and build folders.
fn walk(start: &[PathBuf]) -> Vec<(PathBuf, bool, SystemTime)> {
    let mut out = Vec::new();
    let mut queue: std::collections::VecDeque<(PathBuf, usize)> =
        start.iter().map(|r| (r.clone(), 0)).collect();
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if out.len() >= MAX_VISITED {
                return out;
            }
            let (Ok(ft), name) = (e.file_type(), e.file_name().to_string_lossy().into_owned())
            else {
                continue;
            };
            if ft.is_symlink() || name.starts_with('.') || name.starts_with("~$") {
                continue;
            }
            let time = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if ft.is_dir()
                && depth < MAX_DEPTH
                && !SKIP_DIRS.iter().any(|s| s.eq_ignore_ascii_case(&name))
            {
                queue.push_back((e.path(), depth + 1));
            }
            out.push((e.path(), ft.is_dir(), time));
        }
    }
    out
}

/// "desktop", "my documents folder", or any folder by name inside the allowed ones.
pub fn folder(name: &str, ctx: &ToolCtx) -> ToolResult<PathBuf> {
    if Path::new(name).is_absolute() {
        let p = checked(name, ctx)?;
        return if p.is_dir() {
            Ok(p)
        } else {
            Err(failed("there is no such folder"))
        };
    }
    let n = norm(name);
    let n = n.strip_prefix("my ").unwrap_or(&n);
    let n = n.strip_prefix("the ").unwrap_or(n);
    let n = n.strip_suffix(" folder").unwrap_or(n);
    let root = |r: &&PathBuf| norm(&file_name(r)).trim_end_matches('s') == n.trim_end_matches('s');
    match ctx.fs_read_roots.iter().find(root) {
        Some(r) => Ok(r.clone()),
        None => find(n, None, &ctx.fs_read_roots, Want::Folder, false),
    }
}

/// The one file or folder called `name`. With `newest`, the most recent of several; otherwise
/// several matches are an error, because the caller is about to change something.
fn find(
    name: &str,
    ext: Option<&str>,
    within: &[PathBuf],
    want: Want,
    newest: bool,
) -> ToolResult<PathBuf> {
    let n = norm(name);
    let words: Vec<&str> = n.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() && ext.is_none() && !newest {
        return Err(ToolError::InvalidArgs("which one?".into()));
    }
    let mut exact = Vec::new();
    let mut near = Vec::new();
    for (p, is_dir, time) in walk(within) {
        if (want == Want::File && is_dir) || (want == Want::Folder && !is_dir) {
            continue;
        }
        let has = p
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if ext.is_some_and(|e| !has.starts_with(e)) {
            continue;
        }
        let full = norm(&file_name(&p));
        let stem = norm(&p.file_stem().unwrap_or_default().to_string_lossy());
        if full == n || stem == n {
            exact.push((p, time));
        } else if words
            .iter()
            .all(|w| full.split(' ').any(|f| f.starts_with(w)))
        {
            near.push((p, time));
        }
    }
    let mut hits = if exact.is_empty() { near } else { exact };
    if newest {
        hits.sort_by_key(|h| std::cmp::Reverse(h.1));
        hits.truncate(1);
    }
    match hits.len() {
        0 => Err(failed(format!(
            "I couldn't find {} in Documents, Downloads or Desktop",
            if words.is_empty() {
                "one".into()
            } else {
                format!("“{name}”")
            }
        ))),
        1 => Ok(hits.remove(0).0),
        // Only the main folders are named: file names can be anyone's text (downloads).
        k => {
            let mut places: Vec<String> = within
                .iter()
                .filter(|r| hits.iter().any(|h| h.0.starts_with(r)))
                .map(|r| file_name(r))
                .collect();
            places.dedup();
            Err(failed(format!(
                "{k} things match “{name}”, in {}. Say its full name, or the folder it's in",
                places.join(" and ")
            )))
        }
    }
}

/// A name (with an optional folder) or a full path → one existing path Neo may touch.
pub fn resolve(
    name: &str,
    in_folder: Option<&str>,
    ext: Option<&str>,
    want: Want,
    newest: bool,
    ctx: &ToolCtx,
) -> ToolResult<PathBuf> {
    if Path::new(name).is_absolute() {
        let p = checked(name, ctx)?;
        return if p.exists() {
            Ok(p)
        } else {
            Err(failed(format!("`{}` doesn't exist", file_name(&p))))
        };
    }
    let within = match in_folder.filter(|f| !f.trim().is_empty()) {
        Some(f) => vec![folder(f, ctx)?],
        None => ctx.fs_read_roots.clone(),
    };
    find(name, ext, &within, want, newest)
}

/// Refuse to move, rename or delete Documents itself, or a folder Neo runs from.
pub(super) fn changeable(p: &Path, ctx: &ToolCtx) -> ToolResult<()> {
    let holds = |x: &Path| within_roots(x, &[p.to_path_buf()]);
    if ctx.fs_read_roots.iter().any(|r| holds(r)) {
        return Err(ToolError::Denied(format!(
            "{} is one of your main folders; I won't change it",
            file_name(p)
        )));
    }
    if holds(&ctx.data_dir) || std::env::current_exe().is_ok_and(|e| holds(&e)) {
        return Err(ToolError::Denied("Neo itself is in there".into()));
    }
    Ok(())
}

/// A name that can be typed into Explorer, with no way to point somewhere else.
pub(super) fn valid_name(name: &str) -> ToolResult<String> {
    let n = name.trim().trim_end_matches('.').trim();
    let stem = n.split('.').next().unwrap_or("").trim().to_lowercase();
    let reserved = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    let bad = |c: char| c.is_control() || "<>:\"/\\|?*".contains(c);
    if n.is_empty() || n.chars().count() > 120 || reserved || n.contains(bad) {
        return Err(ToolError::InvalidArgs(format!(
            "“{name}” can't be used as a file name"
        )));
    }
    Ok(n.to_string())
}

/// `p`, or "p (2)" and so on if that is taken.
fn free(p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let stem = p
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|i| p.with_file_name(format!("{stem} ({i}){ext}")))
        .find(|q| !q.exists())
        .expect("endless")
}

fn taken(p: &Path) -> ToolResult<()> {
    if p.exists() {
        return Err(failed(format!("{} already exists there", file_name(p))));
    }
    Ok(())
}

/// Where a path is, for speech: "Desktop".
pub(super) fn place(p: &Path) -> String {
    p.parent().map(file_name).unwrap_or_default()
}

/// To the Recycle Bin (never a permanent delete).
fn recycle(p: &Path) -> ToolResult<()> {
    trash::delete(p).map_err(|e| failed(format!("couldn't move it to the Recycle Bin: {e}")))
}

#[cfg(any(windows, target_os = "linux"))]
fn unrecycle(p: &Path) -> ToolResult<()> {
    taken(p)?;
    let same = |a: &Path| {
        a.to_string_lossy().to_lowercase() == normalize(p).to_string_lossy().to_lowercase()
    };
    let item = trash::os_limited::list()
        .map_err(failed)?
        .into_iter()
        .filter(|i| same(&i.original_path()))
        .max_by_key(|i| i.time_deleted)
        .ok_or_else(|| failed("it's no longer in the Recycle Bin"))?;
    trash::os_limited::restore_all([item]).map_err(failed)
}
#[cfg(not(any(windows, target_os = "linux")))]
fn unrecycle(_: &Path) -> ToolResult<()> {
    Err(ToolError::NotUndoable)
}

/// Undo for anything that made a new file or folder.
fn undo_created(receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
    let p = PathBuf::from(receipt["created"].as_str().unwrap_or_default());
    if ctx.dry_run {
        return Ok(());
    }
    if !p.exists() {
        return Err(failed("it's already gone"));
    }
    recycle(&p)
}

/// Files and folders below `from` as (relative path, is folder), refusing too much.
fn tree(from: &Path) -> ToolResult<Vec<(PathBuf, bool)>> {
    if from.is_file() {
        return Ok(vec![(PathBuf::from(file_name(from)), false)]);
    }
    let (mut out, mut bytes, mut stack) = (Vec::new(), 0u64, vec![from.to_path_buf()]);
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir).map_err(failed)? {
            let e = e.map_err(failed)?;
            let ft = e.file_type().map_err(failed)?;
            if ft.is_symlink() {
                continue;
            }
            let path = e.path();
            let rel = path.strip_prefix(from).map_err(failed)?.to_path_buf();
            if ft.is_dir() {
                stack.push(path);
            } else {
                bytes += e.metadata().map_err(failed)?.len();
            }
            out.push((rel, ft.is_dir()));
            if bytes > MAX_BYTES || out.len() > MAX_ENTRIES {
                return Err(failed(
                    "that folder is too big for me (over 4 GB or 20,000 files)",
                ));
            }
        }
    }
    out.sort(); // parents before children
    Ok(out)
}

fn copy_to(from: &Path, to: &Path) -> ToolResult<()> {
    if from.is_file() {
        return fs::copy(from, to).map(|_| ()).map_err(failed);
    }
    let items = tree(from)?; // listed first, so a copy into itself can't go round in circles
    fs::create_dir(to).map_err(failed)?;
    for (rel, is_dir) in items {
        if is_dir {
            fs::create_dir_all(to.join(&rel)).map_err(failed)?;
        } else {
            fs::copy(from.join(&rel), to.join(&rel)).map_err(failed)?;
        }
    }
    Ok(())
}

fn zip_to(from: &Path, to: &Path) -> ToolResult<usize> {
    let items = tree(from)?;
    let base = if from.is_file() {
        from.parent().unwrap_or(from)
    } else {
        from
    };
    let mut z = zip::ZipWriter::new(fs::File::create_new(to).map_err(failed)?);
    let opt = zip::write::SimpleFileOptions::default().large_file(true);
    let mut files = 0;
    for (rel, is_dir) in items {
        let name = rel.to_string_lossy().replace('\\', "/");
        if is_dir {
            z.add_directory(name, opt).map_err(failed)?;
        } else {
            z.start_file(name, opt).map_err(failed)?;
            let mut f = fs::File::open(base.join(&rel)).map_err(failed)?;
            io::copy(&mut f, &mut z).map_err(failed)?;
            files += 1;
        }
    }
    z.finish().map_err(failed)?;
    Ok(files)
}

fn unzip_to(from: &Path, to: &Path) -> ToolResult<usize> {
    let mut z = zip::ZipArchive::new(io::BufReader::new(fs::File::open(from).map_err(failed)?))
        .map_err(|_| failed("that isn't a zip file I can open"))?;
    if z.len() > MAX_ENTRIES {
        return Err(failed("that zip has too many files for me"));
    }
    fs::create_dir(to).map_err(failed)?;
    let (mut files, mut left) = (0, MAX_BYTES);
    for i in 0..z.len() {
        let f = z.by_index(i).map_err(failed)?;
        // A zip can hold paths like "..\..\evil": those are skipped, never written.
        let Some(rel) = f.enclosed_name().filter(|_| !f.is_symlink()) else {
            continue;
        };
        let path = to.join(rel);
        if !within_roots(&path, &[to.to_path_buf()]) {
            continue;
        }
        if f.is_dir() {
            fs::create_dir_all(&path).map_err(failed)?;
            continue;
        }
        if let Some(d) = path.parent() {
            fs::create_dir_all(d).map_err(failed)?;
        }
        let mut out = fs::File::create_new(&path).map_err(failed)?;
        // Counted while unpacking: the sizes written in a zip can lie.
        let n = io::copy(&mut io::Read::take(f, left + 1), &mut out).map_err(failed)?;
        if n > left {
            return Err(failed("that zip unpacks to more than 4 GB"));
        }
        left -= n;
        files += 1;
    }
    Ok(files)
}

/// Run `make`, which creates `to`; if it fails half-way, what it made goes to the Recycle Bin.
fn make<T>(to: &Path, make: impl FnOnce() -> ToolResult<T>) -> ToolResult<T> {
    taken(to)?;
    make().inspect_err(|_| {
        if to.exists() {
            let _ = recycle(to);
        }
    })
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> ToolResult<T> + Send + 'static,
) -> ToolResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(failed)?
}

fn opt<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().filter(|s| !s.trim().is_empty())
}

fn path_of(args: &Value, key: &str) -> PathBuf {
    PathBuf::from(args[key].as_str().unwrap_or_default())
}

fn target_schema(extra: Value, required: &[&str]) -> Value {
    let mut props = json!({
        "name": {"type": "string", "minLength": 1, "description": "name of the file or folder, or its full path"},
        "folder": {"type": "string", "description": "only if the user says where it is, e.g. desktop"}
    });
    for (k, v) in extra.as_object().into_iter().flatten() {
        props[k] = v.clone();
    }
    json!({"type": "object", "properties": props, "required": required})
}

// ---------------------------------------------------------------- create

pub struct FilesCreate(ToolSpec);
impl FilesCreate {
    pub fn new() -> Self {
        let mut s = spec(
            "files.create",
            Tier::Reversible,
            "Create a new folder, or a new text file (txt, md, csv) with optional content. On the Desktop unless the user names a folder.",
            json!({
                "type": "object",
                "properties": {
                    "kind": {"type": "string", "enum": ["folder", "file"]},
                    "name": {"type": "string", "minLength": 1},
                    "folder": {"type": "string", "description": "where, e.g. documents"},
                    "content": {"type": "string", "description": "text to put in the file"}
                },
                "required": ["kind", "name"]
            }),
            &[
                "create a folder called invoices on my desktop",
                "make a text file called ideas in documents",
            ],
        );
        s.undoable = true;
        Self(s)
    }
}

#[async_trait]
impl Tool for FilesCreate {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn prepare(&self, mut args: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        let mut name = valid_name(arg_str(&args, "name")?)?;
        if args["kind"] == "file" {
            match Path::new(&name).extension() {
                None => name += ".txt",
                Some(e) if TEXT_EXT.iter().any(|t| e.eq_ignore_ascii_case(t)) => {}
                Some(e) => {
                    return Err(failed(format!(
                        "I can only make text files (txt, md, csv), not .{}",
                        e.to_string_lossy()
                    )));
                }
            }
        }
        let home = match opt(&args, "folder") {
            Some(f) => folder(f, ctx)?,
            None => folder("desktop", ctx).or_else(|_| {
                let first = ctx.fs_read_roots.first().cloned();
                first.ok_or_else(|| failed("no folder is open to me"))
            })?,
        };
        taken(&home.join(&name))?;
        args["name"] = json!(name);
        args["folder"] = json!(home);
        Ok(args)
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let p = checked(
            &path_of(&args, "folder")
                .join(arg_str(&args, "name")?)
                .to_string_lossy(),
            ctx,
        )?;
        let is_folder = args["kind"] == "folder";
        if !ctx.dry_run {
            taken(&p)?;
            if is_folder {
                fs::create_dir(&p).map_err(failed)?;
            } else {
                let mut f = fs::File::create_new(&p).map_err(failed)?;
                io::Write::write_all(&mut f, opt(&args, "content").unwrap_or("").as_bytes())
                    .map_err(failed)?;
            }
        }
        let what = if is_folder { "the folder " } else { "" };
        Ok(ToolOutput {
            summary: format!("Created {what}{} in {}.", file_name(&p), place(&p)),
            data: json!({ "path": p }),
            undo: Some(json!({ "created": p })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        undo_created(receipt, ctx)
    }
}

// ---------------------------------------------------------------- copy

pub struct FilesCopy(ToolSpec);
impl FilesCopy {
    pub fn new() -> Self {
        let mut s = spec(
            "files.copy",
            Tier::Reversible,
            "Copy a file or folder, into another folder or beside itself. Never overwrites.",
            target_schema(
                json!({"to": {"type": "string", "description": "destination folder; leave out to make a copy beside it"}}),
                &["name"],
            ),
            &[
                "copy the budget file to documents",
                "make a copy of my resume",
            ],
        );
        (s.undoable, s.timeout_ms) = (true, 300_000);
        Self(s)
    }
}

#[async_trait]
impl Tool for FilesCopy {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn prepare(&self, args: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        let name = arg_str(&args, "name")?;
        let from = resolve(name, opt(&args, "folder"), None, Want::Any, false, ctx)?;
        let to = match opt(&args, "to") {
            Some(t) => folder(t, ctx)?,
            None => from.parent().unwrap_or(&from).to_path_buf(),
        };
        if from.is_dir() && within_roots(&to, std::slice::from_ref(&from)) {
            return Err(failed("a folder can't be copied into itself"));
        }
        let mut target = to.join(file_name(&from));
        if target == from {
            target = free(target);
        }
        taken(&target)?;
        Ok(json!({ "name": from, "to": target }))
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let from = checked(arg_str(&args, "name")?, ctx)?;
        let to = checked(arg_str(&args, "to")?, ctx)?;
        if !ctx.dry_run {
            let (a, b) = (from.clone(), to.clone());
            blocking(move || make(&b, || copy_to(&a, &b))).await?;
        }
        let as_name = if file_name(&from) == file_name(&to) {
            String::new()
        } else {
            format!(", as {}", file_name(&to))
        };
        Ok(ToolOutput {
            summary: format!("Copied {} to {}{as_name}.", file_name(&from), place(&to)),
            data: json!({ "path": to }),
            undo: Some(json!({ "created": to })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        undo_created(receipt, ctx)
    }
}

// ---------------------------------------------------------------- rename

pub struct FilesRename(ToolSpec);
impl FilesRename {
    pub fn new() -> Self {
        let mut s = spec(
            "files.rename",
            Tier::Destructive,
            "Rename a file or folder; it stays where it is. Always asks the user first and can be undone.",
            target_schema(
                json!({"new_name": {"type": "string", "minLength": 1}}),
                &["name", "new_name"],
            ),
            &[
                "rename the file draft to final report",
                "rename the folder stuff to old projects",
            ],
        );
        s.undoable = true;
        Self(s)
    }
}

#[async_trait]
impl Tool for FilesRename {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    fn ask(&self, args: &Value) -> Option<String> {
        let from = path_of(args, "name");
        let (dir, new) = (place(&from), arg_str(args, "new_name").ok()?);
        Some(format!(
            "Rename “{}” to “{new}” (in {dir})",
            file_name(&from)
        ))
    }
    async fn prepare(&self, args: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        let name = arg_str(&args, "name")?;
        let from = resolve(name, opt(&args, "folder"), None, Want::Any, false, ctx)?;
        changeable(&from, ctx)?;
        let mut new = valid_name(arg_str(&args, "new_name")?)?;
        // Keep the type: "rename draft.docx to final" → final.docx.
        if from.is_file()
            && let Some(ext) = from.extension().map(|e| e.to_string_lossy().into_owned())
            && !new
                .to_lowercase()
                .ends_with(&format!(".{}", ext.to_lowercase()))
        {
            new = format!("{new}.{ext}");
        }
        let to = from.with_file_name(&new);
        // Only the capitals changed: the same file, so it isn't "taken".
        if to.to_string_lossy().to_lowercase() != from.to_string_lossy().to_lowercase() {
            taken(&to)?;
        }
        Ok(json!({ "name": from, "new_name": new }))
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let from = checked(arg_str(&args, "name")?, ctx)?;
        let to = from.with_file_name(valid_name(arg_str(&args, "new_name")?)?);
        if !ctx.dry_run {
            fs::rename(&from, &to).map_err(|e| failed(format!("rename failed: {e}")))?;
        }
        Ok(ToolOutput {
            summary: format!("Renamed {} to {}.", file_name(&from), file_name(&to)),
            data: json!({ "path": to }),
            undo: Some(json!({ "from": from, "to": to })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, r: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        let (from, to) = (path_of(r, "from"), path_of(r, "to"));
        if ctx.dry_run {
            return Ok(());
        }
        taken(&from)?;
        fs::rename(to, from).map_err(failed)
    }
}

// ---------------------------------------------------------------- delete

pub struct FilesDelete(ToolSpec);
impl FilesDelete {
    pub fn new() -> Self {
        let mut s = spec(
            "files.delete",
            Tier::Destructive,
            "Move a file or folder to the Recycle Bin. Always asks the user first and can be undone.",
            target_schema(json!({}), &["name"]),
            &[
                "delete the file old notes",
                "delete the folder test from my desktop",
            ],
        );
        (s.undoable, s.timeout_ms) = (true, 120_000);
        Self(s)
    }
}

#[async_trait]
impl Tool for FilesDelete {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    fn ask(&self, args: &Value) -> Option<String> {
        let p = path_of(args, "name");
        let what = match tree(&p) {
            Ok(t) if p.is_dir() => {
                let n = t.iter().filter(|x| !x.1).count();
                format!("the folder “{}” and the {n} files in it", file_name(&p))
            }
            Err(_) if p.is_dir() => format!("the whole folder “{}” (very big)", file_name(&p)),
            _ => format!("“{}”", file_name(&p)),
        };
        Some(format!(
            "Move {what} to the Recycle Bin\n{}",
            p.to_string_lossy()
        ))
    }
    async fn prepare(&self, args: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        let name = arg_str(&args, "name")?;
        let p = resolve(name, opt(&args, "folder"), None, Want::Any, false, ctx)?;
        changeable(&p, ctx)?;
        Ok(json!({ "name": p }))
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let p = checked(arg_str(&args, "name")?, ctx)?;
        changeable(&p, ctx)?;
        if !ctx.dry_run {
            let q = p.clone();
            blocking(move || recycle(&q)).await?;
            if p.exists() {
                return Err(failed("Windows didn't delete it; it may be open in an app"));
            }
        }
        Ok(ToolOutput {
            summary: format!("{} is in the Recycle Bin.", file_name(&p)),
            undo: Some(json!({ "deleted": p })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, r: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        let p = path_of(r, "deleted");
        if ctx.dry_run {
            return Ok(());
        }
        blocking(move || unrecycle(&p)).await
    }
}

// ---------------------------------------------------------------- zip / unzip

pub struct FilesZip(ToolSpec);
impl FilesZip {
    pub fn new() -> Self {
        let mut s = spec(
            "files.zip",
            Tier::Reversible,
            "Compress a file or folder into a zip file beside it.",
            target_schema(json!({}), &["name"]),
            &["zip the folder photos", "compress the project folder"],
        );
        (s.undoable, s.timeout_ms) = (true, 600_000);
        Self(s)
    }
}

#[async_trait]
impl Tool for FilesZip {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn prepare(&self, args: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        let name = arg_str(&args, "name")?;
        let p = resolve(name, opt(&args, "folder"), None, Want::Any, false, ctx)?;
        if ctx.fs_read_roots.contains(&p) {
            return Err(failed(
                "that's one of your main folders; pick one inside it",
            ));
        }
        Ok(json!({ "name": p }))
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let from = checked(arg_str(&args, "name")?, ctx)?;
        let stem = if from.is_dir() {
            file_name(&from)
        } else {
            from.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        let to = free(from.with_file_name(format!("{stem}.zip")));
        let mut n = 0;
        if !ctx.dry_run {
            let (a, b) = (from.clone(), to.clone());
            n = blocking(move || make(&b, || zip_to(&a, &b))).await?;
        }
        let count = match n {
            0 | 1 => String::new(),
            n => format!(" with {n} files"),
        };
        Ok(ToolOutput {
            summary: format!("Made {}{count} in {}.", file_name(&to), place(&to)),
            data: json!({ "path": to }),
            undo: Some(json!({ "created": to })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        undo_created(receipt, ctx)
    }
}

pub struct FilesUnzip(ToolSpec);
impl FilesUnzip {
    pub fn new() -> Self {
        let mut s = spec(
            "files.unzip",
            Tier::Reversible,
            "Extract a zip file into a new folder beside it.",
            target_schema(json!({}), &["name"]),
            &["unzip photos", "extract the downloaded zip"],
        );
        (s.undoable, s.timeout_ms) = (true, 600_000);
        Self(s)
    }
}

#[async_trait]
impl Tool for FilesUnzip {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn prepare(&self, args: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        let name = arg_str(&args, "name")?;
        let p = resolve(
            name,
            opt(&args, "folder"),
            Some("zip"),
            Want::File,
            false,
            ctx,
        )?;
        Ok(json!({ "name": p }))
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let from = checked(arg_str(&args, "name")?, ctx)?;
        let to = free(from.with_extension(""));
        let mut n = 0;
        if !ctx.dry_run {
            let (a, b) = (from.clone(), to.clone());
            n = blocking(move || make(&b, || unzip_to(&a, &b))).await?;
        }
        Ok(ToolOutput {
            summary: format!(
                "Extracted {n} file{} into the folder {} in {}.",
                if n == 1 { "" } else { "s" },
                file_name(&to),
                place(&to)
            ),
            data: json!({ "path": to }),
            undo: Some(json!({ "created": to })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        undo_created(receipt, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, ToolCtx) {
        let d = tempfile::tempdir().unwrap();
        let root = |n: &str| d.path().join(n);
        for p in ["Desktop/Photos/Trip", "Documents/Work", "Downloads", "neo"] {
            fs::create_dir_all(root(p)).unwrap();
        }
        for (p, t) in [
            ("Desktop/Photos/a.jpg", "aaa"),
            ("Desktop/Photos/Trip/b.jpg", "bb"),
            ("Documents/Budget_2026.csv", "x,1"),
            ("Documents/Work/draft.docx", "doc"),
            ("Documents/notes.txt", "one"),
            ("Downloads/notes.txt", "two"),
        ] {
            fs::write(root(p), t).unwrap();
        }
        let ctx = ToolCtx {
            data_dir: root("neo"),
            fs_read_roots: vec![root("Documents"), root("Downloads"), root("Desktop")],
            dry_run: false,
        };
        (d, ctx)
    }

    async fn go(t: &dyn Tool, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let args = t.prepare(args, ctx).await?;
        t.call(args, ctx).await
    }

    #[test]
    fn a_spoken_name_finds_one_file_or_asks() {
        let (d, ctx) = setup();
        let get = |n: &str, f: Option<&str>| resolve(n, f, None, Want::Any, false, &ctx);
        let doc = d.path().join("Documents");
        assert_eq!(
            get("budget 2026", None).unwrap(),
            doc.join("Budget_2026.csv")
        );
        assert_eq!(get("budget", None).unwrap(), doc.join("Budget_2026.csv"));
        assert_eq!(
            get("notes dot txt", Some("my documents folder")).unwrap(),
            doc.join("notes.txt")
        );
        let e = get("notes", None).unwrap_err().to_string();
        assert!(
            e.contains("2 things match") && e.contains("Documents and Downloads"),
            "{e}"
        );
        assert!(get("unicorn", None).is_err());
        assert!(
            get("C:/Windows/notepad.exe", None).is_err(),
            "outside the allowed folders"
        );
        assert!(
            get("", None).is_err(),
            "nothing named must never pick something"
        );
        assert_eq!(folder("desktop", &ctx).unwrap(), d.path().join("Desktop"));
        assert_eq!(folder("the work folder", &ctx).unwrap(), doc.join("Work"));
        let newest = resolve("", None, Some("csv"), Want::File, true, &ctx).unwrap();
        assert_eq!(newest, doc.join("Budget_2026.csv"));
    }

    #[tokio::test]
    async fn creates_without_overwriting_or_escaping() {
        let (d, ctx) = setup();
        let t = FilesCreate::new();
        let o = go(&t, json!({"kind": "folder", "name": "Invoices"}), &ctx)
            .await
            .unwrap();
        assert_eq!(o.summary, "Created the folder Invoices in Desktop.");
        assert!(d.path().join("Desktop/Invoices").is_dir());
        let again = go(&t, json!({"kind": "folder", "name": "invoices"}), &ctx).await;
        assert!(again.is_err());
        go(
            &t,
            json!({"kind": "file", "name": "ideas", "folder": "documents", "content": "hi"}),
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(
            fs::read_to_string(d.path().join("Documents/ideas.txt")).unwrap(),
            "hi"
        );
        for bad in [
            "..\\evil", "a/b", "con", "x?.txt", "run.bat", "c:evil", " . ",
        ] {
            let r = go(&t, json!({"kind": "file", "name": bad}), &ctx).await;
            assert!(r.is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn copies_and_renames() {
        let (d, ctx) = setup();
        let at = |p: &str| d.path().join(p);
        go(
            &FilesCopy::new(),
            json!({"name": "photos", "to": "documents"}),
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(
            fs::read_to_string(at("Documents/Photos/Trip/b.jpg")).unwrap(),
            "bb"
        );
        assert!(at("Desktop/Photos/a.jpg").exists(), "the original stays");
        let o = go(&FilesCopy::new(), json!({"name": "budget"}), &ctx)
            .await
            .unwrap();
        assert!(
            o.summary.contains("as Budget_2026 (2).csv"),
            "{}",
            o.summary
        );
        let into_itself = json!({"name": at("Desktop/Photos"), "to": "trip"});
        fs::remove_dir_all(at("Documents/Photos")).unwrap();
        assert!(go(&FilesCopy::new(), into_itself, &ctx).await.is_err());

        let r = FilesRename::new();
        let o = go(&r, json!({"name": "draft", "new_name": "Final"}), &ctx)
            .await
            .unwrap();
        assert!(at("Documents/Work/Final.docx").exists(), "keeps its type");
        r.undo(&o.undo.unwrap(), &ctx).await.unwrap();
        assert!(at("Documents/Work/draft.docx").exists());
        let over = json!({"name": at("Documents/notes.txt"), "new_name": "budget_2026.csv.txt"});
        fs::write(at("Documents/budget_2026.csv.txt"), "").unwrap();
        assert!(go(&r, over, &ctx).await.is_err(), "never overwrites");
        assert!(
            go(&r, json!({"name": "documents", "folder": at("")}), &ctx)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn main_folders_and_neos_own_are_safe() {
        let (d, ctx) = setup();
        let t = FilesDelete::new();
        for p in ["Documents", "neo", ""] {
            let args = json!({"name": d.path().join(p)});
            assert!(t.prepare(args, &ctx).await.is_err(), "{p}");
        }
        let ctx2 = ToolCtx {
            data_dir: d.path().join("Documents/Work/neo"),
            ..ctx
        };
        let args = json!({"name": "work"});
        assert!(
            t.prepare(args, &ctx2)
                .await
                .unwrap_err()
                .to_string()
                .contains("Neo itself")
        );
        let args = t.prepare(json!({"name": "photos"}), &ctx2).await.unwrap();
        let ask = t.ask(&args).unwrap();
        assert!(ask.contains("“Photos” and the 2 files in it"), "{ask}");
    }

    #[tokio::test]
    async fn zips_and_unzips() {
        let (d, ctx) = setup();
        let at = |p: &str| d.path().join(p);
        let o = go(&FilesZip::new(), json!({"name": "photos"}), &ctx)
            .await
            .unwrap();
        assert_eq!(o.summary, "Made Photos.zip with 2 files in Desktop.");
        let o = go(&FilesUnzip::new(), json!({"name": "photos"}), &ctx)
            .await
            .unwrap();
        assert!(
            o.summary.contains("into the folder Photos (2)"),
            "{}",
            o.summary
        );
        assert_eq!(
            fs::read_to_string(at("Desktop/Photos (2)/Trip/b.jpg")).unwrap(),
            "bb"
        );

        // A hostile zip can't write outside its folder; a fake one is refused cleanly.
        let mut z = zip::ZipWriter::new(fs::File::create(at("Downloads/bad.zip")).unwrap());
        let opt = zip::write::SimpleFileOptions::default();
        for n in ["../../evil.txt", "ok.txt"] {
            z.start_file(n, opt).unwrap();
            io::Write::write_all(&mut z, b"x").unwrap();
        }
        z.finish().unwrap();
        go(&FilesUnzip::new(), json!({"name": "bad"}), &ctx)
            .await
            .unwrap();
        assert!(at("Downloads/bad/ok.txt").exists());
        assert!(!at("evil.txt").exists() && !at("Downloads/evil.txt").exists());
        fs::write(at("Downloads/fake.zip"), "not a zip").unwrap();
        assert!(
            go(&FilesUnzip::new(), json!({"name": "fake"}), &ctx)
                .await
                .is_err()
        );
        assert!(!at("Downloads/fake").exists());
    }

    /// Uses the real Recycle Bin for one throwaway file and puts it back:
    /// `cargo test -p neo-skills recycle_bin -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn recycle_bin_round_trip() {
        let (d, ctx) = setup();
        let t = FilesDelete::new();
        let args = json!({"name": "notes", "folder": "downloads"});
        let o = go(&t, args, &ctx).await.unwrap();
        let p = d.path().join("Downloads/notes.txt");
        assert!(!p.exists());
        t.undo(&o.undo.unwrap(), &ctx).await.unwrap();
        assert_eq!(fs::read_to_string(p).unwrap(), "two");
    }
}
