//! Reading documents: PDF, Word, PowerPoint, Excel and plain text, on this PC only.
//!
//! `doc.read` gives the model the parts that fit a question. The agent uses [`text_of`] for the
//! whole text when it summarises. Text from a file is other people's content: untrusted.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::fileops::{Want, resolve};
use super::files::checked;
use super::spec;
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

const MAX_FILE: u64 = 60 << 20;
/// Most text kept from one document (about 200 pages).
pub const MAX_CHARS: usize = 400_000;
/// What fits in one tool result next to its wrapper.
const PASSAGE_BUDGET: usize = 3_200;

const TEXT: &[&str] = &[
    "txt", "md", "csv", "log", "json", "xml", "ini", "toml", "yaml", "yml", "py", "rs", "js", "ts",
    "html", "css", "c", "cpp", "h", "java", "ps1", "bat", "sql", "srt",
];

fn failed(e: impl std::fmt::Display) -> ToolError {
    ToolError::Failed(e.to_string())
}

type Cached = (PathBuf, SystemTime, Arc<str>);
static LAST: Mutex<Option<Cached>> = Mutex::new(None);

/// All the text of a document. The last one is kept, so follow-up questions are instant.
pub fn text_of(path: &Path) -> ToolResult<Arc<str>> {
    let meta = fs::metadata(path).map_err(|_| failed("that file doesn't exist"))?;
    if meta.len() > MAX_FILE {
        return Err(failed("that file is too big for me to read (over 60 MB)"));
    }
    let time = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    if let Some((p, t, text)) = &*LAST.lock().unwrap()
        && p == path
        && *t == time
    {
        return Ok(text.clone());
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let raw = match ext.as_str() {
        "pdf" => pdf(path)?,
        "docx" | "docm" => office(path, |n| n == "word/document.xml")?,
        "pptx" | "pptm" => office(path, |n| {
            n.starts_with("ppt/slides/slide") && n.ends_with(".xml")
        })?,
        "xlsx" | "xlsm" => sheets(path)?,
        "doc" | "ppt" | "xls" => {
            return Err(failed(format!(
                "that's an old .{ext} file; save it as .{ext}x and I can read it"
            )));
        }
        e if TEXT.contains(&e) => plain(&fs::read(path).map_err(failed)?),
        "" => return Err(failed("I can't tell what kind of file that is")),
        e => return Err(failed(format!("I can't read .{e} files"))),
    };
    let text = tidy(&raw);
    if text.chars().filter(|c| c.is_alphanumeric()).count() < 20 {
        return Err(failed(if ext == "pdf" {
            "that PDF has no text in it; it looks like scanned pages, which I can't read yet"
        } else {
            "there's hardly any text in that file"
        }));
    }
    let text: Arc<str> = text.into();
    *LAST.lock().unwrap() = Some((path.to_path_buf(), time, text.clone()));
    Ok(text)
}

/// The PDF reader can panic, or recurse deeply, on damaged files: give it its own thread.
fn pdf(path: &Path) -> ToolResult<String> {
    let path = path.to_path_buf();
    std::thread::Builder::new()
        .name("pdf".into())
        .stack_size(64 << 20)
        .spawn(move || pdf_extract::extract_text(&path).map_err(|e| e.to_string()))
        .map_err(failed)?
        .join()
        .map_err(|_| failed("that PDF is damaged or uses something I can't read"))?
        .map_err(|e| {
            let locked = e.to_lowercase();
            if locked.contains("encrypt") || locked.contains("password") {
                failed("that PDF is locked with a password")
            } else {
                failed("that PDF is damaged or uses something I can't read")
            }
        })
}

fn plain(b: &[u8]) -> String {
    match b {
        [0xFF, 0xFE, rest @ ..] => {
            let u: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            String::from_utf16_lossy(&u)
        }
        _ => String::from_utf8_lossy(b)
            .trim_start_matches('\u{feff}')
            .to_string(),
    }
}

type Zip = zip::ZipArchive<std::io::BufReader<fs::File>>;

fn open_zip(path: &Path) -> ToolResult<Zip> {
    zip::ZipArchive::new(std::io::BufReader::new(
        fs::File::open(path).map_err(failed)?,
    ))
    .map_err(|_| failed("that file is damaged or locked with a password"))
}

fn part(z: &mut Zip, name: &str) -> ToolResult<String> {
    let mut s = Vec::new();
    z.by_name(name)
        .map_err(failed)?
        .take(MAX_FILE) // whatever size it claims to be
        .read_to_end(&mut s)
        .map_err(failed)?;
    Ok(String::from_utf8_lossy(&s).into_owned())
}

/// Names of the parts that match, in number order (slide2 before slide10).
fn parts(z: &Zip, want: impl Fn(&str) -> bool) -> Vec<String> {
    let mut names: Vec<String> = z
        .file_names()
        .flatten()
        .filter(|n| want(n))
        .map(|n| n.into_owned())
        .collect();
    names.sort_by_key(|n| (n.len(), n.clone()));
    names
}

/// Word and PowerPoint: the text between the tags, one line per paragraph.
fn office(path: &Path, want: impl Fn(&str) -> bool) -> ToolResult<String> {
    let mut z = open_zip(path)?;
    let mut out = String::new();
    for name in parts(&z, want) {
        let xml = part(&mut z, &name)?;
        let mut rest = xml.as_str();
        let mut in_text = false;
        while let Some(i) = rest.find('<') {
            if in_text {
                out.push_str(&unescape(&rest[..i]));
            }
            let Some(end) = rest[i..].find('>') else {
                break;
            };
            let tag = &rest[i + 1..i + end];
            let word = tag
                .split([' ', '/'])
                .find(|w| !w.is_empty())
                .unwrap_or_default();
            match word.rsplit(':').next().unwrap_or_default() {
                "t" => in_text = !tag.starts_with('/') && !tag.ends_with('/'),
                "p" if tag.starts_with('/') => out.push('\n'),
                "br" => out.push('\n'),
                "tab" | "tc" => out.push('\t'),
                _ => {}
            }
            rest = &rest[i + end + 1..];
            if out.len() > MAX_CHARS {
                return Ok(out);
            }
        }
        out.push('\n');
    }
    Ok(out)
}

/// Excel: one line per row, cells separated by tabs.
fn sheets(path: &Path) -> ToolResult<String> {
    let mut z = open_zip(path)?;
    let texts = |xml: &str| -> String {
        let mut s = String::new();
        for t in xml.split("<t").skip(1) {
            if t.starts_with('>') || t.starts_with(' ') {
                let body = t.split_once('>').map_or("", |x| x.1);
                s.push_str(&unescape(body.split('<').next().unwrap_or("")));
            }
        }
        s
    };
    let shared: Vec<String> = part(&mut z, "xl/sharedStrings.xml")
        .unwrap_or_default()
        .split("<si")
        .skip(1)
        .map(texts)
        .collect();
    let mut out = String::new();
    for name in parts(&z, |n| {
        n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml")
    }) {
        let xml = part(&mut z, &name)?;
        for row in xml.split("<row").skip(1) {
            let mut cells = Vec::new();
            for c in row.split("<c ").skip(1) {
                let (head, body) = c.split_once('>').unwrap_or((c, ""));
                let value = body
                    .split_once("<v>")
                    .and_then(|(_, v)| v.split('<').next())
                    .unwrap_or("");
                cells.push(if head.contains("t=\"s\"") {
                    let i: Option<usize> = value.parse().ok();
                    i.and_then(|i| shared.get(i).cloned()).unwrap_or_default()
                } else if head.contains("t=\"inlineStr\"") {
                    texts(body)
                } else {
                    unescape(value)
                });
            }
            out.push_str(&cells.join("\t"));
            out.push('\n');
            if out.len() > MAX_CHARS {
                return Ok(out);
            }
        }
        out.push('\n');
    }
    Ok(out)
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// One space between words, at most one empty line, and never more than [`MAX_CHARS`].
fn tidy(raw: &str) -> String {
    let (mut out, mut count, mut blank) = (String::new(), 0, true);
    for line in raw.lines() {
        let line = line
            .split(|c: char| c.is_whitespace() || (c.is_control() && c != '\t'))
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if line.is_empty() {
            if !blank {
                out.push('\n');
            }
            blank = true;
            continue;
        }
        blank = false;
        count += line.chars().count() + 1;
        if count > MAX_CHARS {
            break;
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.trim().to_string()
}

/// Cut into pieces of at most `size` characters, at line ends or spaces where possible.
pub fn pieces(text: &str, size: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut len = 0;
    for word in text.split_inclusive([' ', '\n']) {
        let n = word.chars().count();
        if len > 0 && (len + n > size || (len > size * 3 / 4 && word.ends_with('\n'))) {
            out.push(String::new());
            len = 0;
        }
        out.last_mut().expect("never empty").push_str(word);
        len += n;
    }
    out.retain(|p| !p.trim().is_empty());
    out
}

/// The passages that share the most words with the question, in document order.
/// `None` when no word of the question appears anywhere.
pub fn passages(text: &str, question: &str, budget: usize) -> Option<String> {
    const COMMON: &[&str] = &[
        "the", "and", "what", "does", "say", "about", "this", "that", "with", "for", "from", "who",
        "when", "where", "how", "many", "much", "are", "was", "there", "any", "tell", "file",
        "document", "pdf", "which", "why", "have", "has", "our", "your", "you",
    ];
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 2 && !COMMON.contains(w))
            // "payments" and "payment" are the same word here
            .map(|w| w.strip_suffix('s').unwrap_or(w).to_string())
            .collect()
    };
    let want = words(question);
    let parts = pieces(text, 700);
    let found: Vec<Vec<String>> = parts.iter().map(|p| words(p)).collect();
    // A word that is everywhere says little; a rare one says a lot.
    let weight = |w: &String| {
        let n = found.iter().filter(|f| f.contains(w)).count();
        if n == 0 {
            0.0
        } else {
            (1.0 + parts.len() as f32 / n as f32).ln()
        }
    };
    let weights: Vec<(&String, f32)> = want.iter().map(|w| (w, weight(w))).collect();
    let mut scored: Vec<(f32, usize)> = found
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let s = weights.iter().filter(|(w, _)| f.contains(w));
            (s.map(|(_, x)| x).sum(), i)
        })
        .filter(|(s, _)| *s > 0.0)
        .collect();
    if scored.is_empty() {
        return None;
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let (mut keep, mut len) = (Vec::new(), 0);
    for (_, i) in scored {
        let n = parts[i].chars().count();
        if len > 0 && len + n > budget {
            break;
        }
        len += n;
        keep.push(i);
    }
    keep.sort_unstable();
    let text: Vec<&str> = keep.iter().map(|i| parts[*i].trim()).collect();
    Some(text.join("\n[...]\n"))
}

pub struct DocRead(ToolSpec);
impl DocRead {
    pub fn new() -> Self {
        let mut s = spec(
            "doc.read",
            Tier::Reversible,
            "Read a document on this PC (PDF, Word, PowerPoint, Excel, text) by name, to summarise it or answer a question about it.",
            json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "words from the file name, or its full path; empty for the newest"},
                    "ext": {"type": "string", "description": "only this type, e.g. pdf"},
                    "folder": {"type": "string", "description": "only if the user says where it is"},
                    "question": {"type": "string", "description": "what the user wants to know from it"}
                },
                "required": ["name"]
            }),
            &[
                "summarise the rental contract pdf",
                "what does my resume say about python",
                "what's in the latest document",
            ],
        );
        s.timeout_ms = 60_000;
        Self(s)
    }
}

#[async_trait]
impl Tool for DocRead {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn prepare(&self, mut args: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        let get = |k: &str| args[k].as_str().filter(|s| !s.trim().is_empty());
        let name = arg_str(&args, "name")?;
        let path = resolve(name, get("folder"), get("ext"), Want::File, true, ctx)?;
        args["name"] = json!(path);
        Ok(args)
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let path = checked(arg_str(&args, "name")?, ctx)?;
        let p = path.clone();
        let text = tokio::task::spawn_blocking(move || text_of(&p))
            .await
            .map_err(failed)??;
        let question = args["question"].as_str().unwrap_or("");
        let (part, note) = match passages(&text, question, PASSAGE_BUDGET) {
            Some(p) => (p, "the parts that fit the question"),
            None if text.chars().count() <= PASSAGE_BUDGET => (text.to_string(), "all of it"),
            None => (text.chars().take(PASSAGE_BUDGET).collect(), "the beginning"),
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Ok(ToolOutput {
            // No document text here: this line goes to the screen and the audit log.
            summary: format!("Read {name} ({} words).", text.split_whitespace().count()),
            data: json!({ "path": path, "showing": note, "text": part }),
            untrusted: true,
            undo: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_with(path: &Path, parts: &[(&str, &str)]) {
        let mut z = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (n, t) in parts {
            z.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(t.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    /// A minimal one-page PDF with a correct cross-reference table.
    fn tiny_pdf(line: &str) -> Vec<u8> {
        let stream = format!("BT /F1 18 Tf 72 720 Td ({line}) Tj ET");
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string(),
        ];
        let mut out = String::from("%PDF-1.4\n");
        let mut at = vec![];
        for (i, o) in objs.iter().enumerate() {
            at.push(out.len());
            out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
        }
        let xref = out.len();
        out += "xref\n0 6\n0000000000 65535 f \n";
        for a in at {
            out += &format!("{a:010} 00000 n \n");
        }
        out += &format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n");
        out.into_bytes()
    }

    #[test]
    fn reads_each_kind() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        zip_with(
            &p("a.docx"),
            &[(
                "word/document.xml",
                "<w:body><w:p><w:r><w:t>Rent is due</w:t></w:r><w:r><w:t xml:space=\"preserve\"> on the 5th &amp; late fees apply.</w:t></w:r></w:p><w:p><w:tab/><w:t>Second line</w:t></w:p></w:body>",
            )],
        );
        assert_eq!(
            &*text_of(&p("a.docx")).unwrap(),
            "Rent is due on the 5th & late fees apply.\nSecond line"
        );
        zip_with(
            &p("a.pptx"),
            &[
                (
                    "ppt/slides/slide10.xml",
                    "<a:p><a:t>The tenth slide</a:t></a:p>",
                ),
                (
                    "ppt/slides/slide2.xml",
                    "<a:p><a:t>The second slide</a:t></a:p>",
                ),
            ],
        );
        let t = text_of(&p("a.pptx")).unwrap();
        assert!(t.find("second").unwrap() < t.find("tenth").unwrap());
        zip_with(
            &p("a.xlsx"),
            &[
                (
                    "xl/sharedStrings.xml",
                    "<sst><si><t>Electricity</t></si><si><r><t>Water</t></r><r><t xml:space=\"preserve\"> bill</t></r></si></sst>",
                ),
                (
                    "xl/worksheets/sheet1.xml",
                    "<sheetData><row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\"><v>1200</v></c></row><row r=\"2\"><c r=\"A2\" t=\"s\"><v>1</v></c><c r=\"B2\"><v>300</v></c></row></sheetData>",
                ),
            ],
        );
        assert_eq!(
            &*text_of(&p("a.xlsx")).unwrap(),
            "Electricity 1200\nWater bill 300"
        );
        fs::write(p("a.pdf"), tiny_pdf("The deposit is two thousand rupees")).unwrap();
        assert!(
            text_of(&p("a.pdf"))
                .unwrap()
                .contains("deposit is two thousand")
        );
    }

    #[test]
    fn bad_files_give_a_plain_reason() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        fs::write(p("broken.pdf"), "%PDF-1.4 rubbish").unwrap();
        fs::write(p("blank.pdf"), tiny_pdf("")).unwrap();
        fs::write(p("old.doc"), "x").unwrap();
        fs::write(p("fake.docx"), "x").unwrap();
        fs::write(p("song.mp3"), "x").unwrap();
        for (n, why) in [
            ("broken.pdf", "damaged"),
            ("blank.pdf", "scanned"),
            ("old.doc", "docx"),
            ("fake.docx", "damaged"),
            ("song.mp3", ".mp3"),
            ("gone.txt", "doesn't exist"),
        ] {
            let e = text_of(&p(n)).unwrap_err().to_string();
            assert!(e.contains(why), "{n}: {e}");
        }
    }

    #[test]
    fn finds_the_passage_for_a_question() {
        let mut text = String::new();
        for i in 0..200 {
            text += &format!("Clause {i} covers ordinary matters between the parties in full.\n");
        }
        text.insert_str(6_000, "\nPets are allowed with a deposit of 500 rupees.\n");
        let p = passages(&text, "what does it say about a pet", 1_500).unwrap();
        assert!(p.contains("Pets are allowed") && p.len() < 1_800);
        assert!(passages(&text, "helicopter", 1_500).is_none());
        let all: String = pieces(&text, 700).concat();
        assert_eq!(all, text, "nothing lost between pieces");
        assert!(pieces(&text, 700).iter().all(|p| p.chars().count() <= 700));
    }

    #[tokio::test]
    async fn the_tool_marks_text_as_untrusted_and_keeps_it_out_of_the_log_line() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("Documents");
        fs::create_dir(&root).unwrap();
        let secret = "The locker code is under the plant pot by the door.";
        fs::write(root.join("house notes.txt"), secret).unwrap();
        let ctx = ToolCtx {
            data_dir: d.path().into(),
            fs_read_roots: vec![root],
            dry_run: false,
        };
        let t = DocRead::new();
        let args = t
            .prepare(json!({"name": "house notes"}), &ctx)
            .await
            .unwrap();
        let o = t.call(args, &ctx).await.unwrap();
        assert!(o.untrusted && o.data["text"] == secret);
        assert_eq!(o.summary, "Read house notes.txt (11 words).");
    }
}
