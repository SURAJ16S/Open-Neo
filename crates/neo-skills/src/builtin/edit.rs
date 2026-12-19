//! Editing text in the box the cursor is in, by parts a person would name: "the last sentence",
//! "everything after hello", "the second paragraph".
//!
//! The Windows helper reads the text and the cursor; the code here works out exactly which
//! characters are meant (pure and tested); the helper selects exactly those, checks that the
//! selection is the expected text, and only then changes it. If anything doesn't match, nothing is
//! touched. Every change can be undone with "undo".

use std::sync::Mutex;

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::spec;
use super::winhelper::request;
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

type Span = (usize, usize);

/// The text of the focused box, as characters, with the selection (equal ends = just a cursor).
#[derive(Debug, Clone, Default)]
pub struct Doc {
    t: Vec<char>,
    sel: Span,
    /// What Neo typed last, if it still sits right before the cursor.
    typed: usize,
}

fn is_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{b}' | '\u{2028}' | '\u{2029}')
}

/// Shortened words that end in a full stop without ending a sentence.
const SHORT: &[&str] = &[
    "mr", "mrs", "ms", "dr", "st", "vs", "etc", "e.g", "i.e", "no", "prof", "jr", "sr", "approx",
];

fn lower(c: char) -> char {
    match c {
        '’' | '‘' => '\'',
        '“' | '”' => '"',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

impl Doc {
    pub fn new(text: &str, sel: Span) -> Self {
        let t: Vec<char> = text.chars().collect();
        let n = t.len();
        Self {
            sel: (sel.0.min(n), sel.1.min(n)),
            t,
            typed: 0,
        }
    }

    /// From the helper: offsets there count UTF-16 units, as Windows does.
    fn from_helper(v: &Value) -> Self {
        let text = v["text"].as_str().unwrap_or("");
        let at = |k: &str| from_utf16(text, v[k].as_u64().unwrap_or(0) as usize);
        let mut d = Self::new(text, (at("start"), at("end")));
        let typed: Vec<char> = v["typed"].as_str().unwrap_or("").chars().collect();
        d.typed = ends_like(&d.t[..d.sel.0], &typed).unwrap_or(0);
        d
    }

    pub fn slice(&self, s: Span) -> String {
        self.t[s.0..s.1].iter().collect()
    }

    fn at(&self, i: usize) -> Option<char> {
        self.t.get(i).copied()
    }

    fn blank(&self, s: Span) -> bool {
        self.t[s.0..s.1].iter().all(|c| c.is_whitespace())
    }

    fn trim(&self, (mut a, mut b): Span) -> Span {
        while a < b && self.t[a].is_whitespace() {
            a += 1;
        }
        while b > a && self.t[b - 1].is_whitespace() {
            b -= 1;
        }
        (a, b)
    }

    /// Every line, without its line break ("\r\n" is one break).
    fn lines(&self) -> Vec<Span> {
        let (mut out, mut a, mut i) = (Vec::new(), 0, 0);
        while i < self.t.len() {
            if is_break(self.t[i]) {
                out.push((a, i));
                i += usize::from(self.t[i] == '\r' && self.at(i + 1) == Some('\n'));
                a = i + 1;
            }
            i += 1;
        }
        out.push((a, self.t.len()));
        out
    }

    /// Blocks between empty lines; where there are no empty lines, every line is a paragraph.
    fn paragraphs(&self) -> Vec<Span> {
        let lines = self.lines();
        let filled: Vec<&Span> = lines.iter().filter(|l| !self.blank(**l)).collect();
        let last = filled.last().map_or(0, |l| l.1);
        let gaps = lines
            .iter()
            .any(|l| self.blank(*l) && l.0 > filled.first().map_or(0, |f| f.0) && l.1 < last);
        if !gaps {
            return filled.into_iter().copied().collect();
        }
        let mut out: Vec<Span> = Vec::new();
        let mut open = false;
        for l in lines {
            if self.blank(l) {
                open = false;
            } else if open {
                out.last_mut().expect("open").1 = l.1;
            } else {
                out.push(l);
                open = true;
            }
        }
        out
    }

    fn sentences(&self) -> Vec<Span> {
        let mut out = Vec::new();
        for (a, b) in self.lines() {
            let (mut from, mut i) = (a, a);
            while i < b {
                let c = self.t[i];
                i += 1;
                if !matches!(c, '.' | '!' | '?' | '…' | '।') {
                    continue;
                }
                while i < b && matches!(self.t[i], '.' | '!' | '?' | '"' | '”' | '\'' | '’' | ')')
                {
                    i += 1;
                }
                let ends = i >= b || self.t[i].is_whitespace();
                let word: String = self.t[from..i - 1]
                    .iter()
                    .rev()
                    .take_while(|c| !c.is_whitespace())
                    .map(|c| lower(*c))
                    .collect();
                let word: String = word.chars().rev().collect();
                if ends && !(c == '.' && SHORT.contains(&word.as_str())) {
                    out.push(self.trim((from, i)));
                    from = i;
                }
            }
            out.push(self.trim((from, b)));
        }
        out.retain(|s| s.0 < s.1);
        out
    }

    /// Words with the punctuation that touches them.
    fn words(&self) -> Vec<Span> {
        let (mut out, mut a) = (Vec::new(), None);
        for i in 0..=self.t.len() {
            let gap = self.at(i).is_none_or(char::is_whitespace);
            match (a, gap) {
                (None, false) => a = Some(i),
                (Some(s), true) => {
                    out.push((s, i));
                    a = None;
                }
                _ => {}
            }
        }
        out
    }

    /// Where `what` appears, as whole words if it does so anywhere, else inside words.
    fn find(&self, what: &str) -> Vec<Span> {
        let w: Vec<char> = what.trim().chars().map(lower).collect();
        if w.is_empty() || w.len() > self.t.len() {
            return vec![];
        }
        let low: Vec<char> = self.t.iter().map(|c| lower(*c)).collect();
        let (mut all, mut i) = (Vec::new(), 0);
        while i + w.len() <= low.len() {
            if low[i..i + w.len()] == w[..] {
                all.push((i, i + w.len()));
                i += w.len();
            } else {
                i += 1;
            }
        }
        let alnum = |i: Option<usize>| {
            i.and_then(|i| self.at(i))
                .is_some_and(char::is_alphanumeric)
        };
        let whole: Vec<Span> = all
            .iter()
            .copied()
            .filter(|(a, b)| {
                !(w[0].is_alphanumeric() && alnum(a.checked_sub(1)))
                    && !(w[w.len() - 1].is_alphanumeric() && alnum(Some(*b)))
            })
            .collect();
        if whole.is_empty() { all } else { whole }
    }

    /// The last match before the cursor, else the last one anywhere.
    fn find_one(&self, what: &str) -> Result<Span, String> {
        let all = self.find(what);
        all.iter()
            .rev()
            .find(|s| s.1 <= self.sel.1)
            .or(all.last())
            .copied()
            .ok_or_else(|| format!("I can't find “{}” in that text", what.trim()))
    }

    fn units(&self, unit: &str) -> Vec<Span> {
        match unit {
            "word" => self.words(),
            "sentence" => self.sentences(),
            "line" => self.lines(),
            _ => self.paragraphs(),
        }
    }

    /// The characters a part means. `part` as in the `text.edit` schema.
    pub fn part(&self, p: &Value) -> Result<Vec<Span>, String> {
        let n = self.t.len();
        let one = |s: Span| Ok(vec![s]);
        let word = |k: &str| p[k].as_str().unwrap_or("").trim().to_string();
        let kind = p["part"].as_str().unwrap_or("selection");
        match kind {
            "selection" if self.sel.0 < self.sel.1 => one(self.sel),
            "selection" if self.typed > 0 => one((self.sel.0 - self.typed, self.sel.0)),
            "selection" => Err(
                "nothing is selected. Say which part, like “the last word” or “the first line”"
                    .into(),
            ),
            "all" if self.blank((0, n)) => Err("that text box is empty".into()),
            "all" => one((0, n)),
            "text" if p["every"] == true => match self.find(&word("text")) {
                v if v.is_empty() => Err(format!("I can't find “{}” in that text", word("text"))),
                v => Ok(v),
            },
            "text" => one(self.find_one(&word("text"))?),
            "after" => one((self.find_one(&word("text"))?.1, n)),
            "before" => {
                let all = self.find(&word("text"));
                let hit = all
                    .first()
                    .ok_or_else(|| format!("I can't find “{}” in that text", word("text")))?;
                one((0, hit.0))
            }
            "between" => {
                let (from, to) = (word("text"), word("to"));
                let ends = self.find(&to);
                let hit = self
                    .find(&from)
                    .into_iter()
                    .rev()
                    .find_map(|a| ends.iter().find(|b| b.0 >= a.1).map(|b| (a.0, b.1)));
                one(hit.ok_or_else(|| format!("I can't find “{from}” followed by “{to}”"))?)
            }
            "spaces" => {
                let mut out: Vec<Span> = Vec::new();
                for i in 1..n {
                    if self.t[i] == ' ' && self.t[i - 1] == ' ' {
                        match out.last_mut() {
                            Some(l) if l.1 == i => l.1 = i + 1,
                            _ => out.push((i, i + 1)),
                        }
                    }
                }
                if out.is_empty() {
                    return Err("there are no extra spaces".into());
                }
                Ok(out)
            }
            unit @ ("word" | "sentence" | "line" | "paragraph") => {
                let all = self.units(unit);
                let count = p["count"].as_u64().unwrap_or(1).clamp(1, 500) as usize;
                let cur = self.sel.1;
                let Some(nth) = p["nth"].as_i64() else {
                    // "this sentence": the one the cursor is in or just after.
                    let hit = all.iter().rev().find(|s| s.0 <= cur).or(all.first());
                    return one(*hit.ok_or("there's no text there")?);
                };
                let filled: Vec<Span> = all.into_iter().filter(|s| !self.blank(*s)).collect();
                if filled.is_empty() {
                    return Err("that text box is empty".into());
                }
                if nth < 0 {
                    // Counted back from the cursor, or from the end when nothing is before it.
                    let mut before = filled.iter().filter(|s| s.0 < cur).count();
                    if before == 0 {
                        before = filled.len();
                    }
                    let last = before
                        .checked_sub((-nth) as usize)
                        .ok_or(format!("there aren't that many {unit}s"))?;
                    let first = (last + 1).saturating_sub(count);
                    let end = filled[last].1;
                    // Mid-word or mid-sentence: the part before the cursor and after it are one.
                    return one((filled[first].0, end));
                }
                let first = (nth as usize).max(1) - 1;
                if first >= filled.len() {
                    let s = if filled.len() == 1 { "" } else { "s" };
                    return Err(format!(
                        "there {} only {} {unit}{s}",
                        if filled.len() == 1 { "is" } else { "are" },
                        filled.len()
                    ));
                }
                let last = (first + count - 1).min(filled.len() - 1);
                one((filled[first].0, filled[last].1))
            }
            k => Err(format!("I don't know the part `{k}`")),
        }
    }

    /// Without the punctuation around a word: "select the last word" of "Hello, world." is "world".
    fn bare(&self, (mut a, mut b): Span) -> Span {
        let edge =
            |c: char| !c.is_alphanumeric() && !matches!(c, '%' | '$' | '₹' | '€' | '#' | '@');
        while a < b && edge(self.t[a]) {
            a += 1;
        }
        while b > a && edge(self.t[b - 1]) {
            b -= 1;
        }
        (a, b)
    }

    /// Widen a part so that deleting it leaves no double space or empty line behind. At the very
    /// end the space before it stays, ready for the next word.
    fn to_delete(&self, part: &str, (mut a, mut b): Span) -> Span {
        let space = |i: usize| self.at(i).is_some_and(|c| c == ' ' || c == '\t');
        match part {
            "line" | "paragraph" => {
                let mut breaks = 0;
                while b < self.t.len()
                    && is_break(self.t[b])
                    && (part == "paragraph" || breaks == 0)
                {
                    b += if self.t[b] == '\r' && self.at(b + 1) == Some('\n') {
                        2
                    } else {
                        1
                    };
                    breaks += 1;
                }
                if breaks == 0 {
                    // the last one: take the break before it instead
                    while a > 0 && is_break(self.t[a - 1]) && (part == "paragraph" || breaks == 0) {
                        a -= if a > 1 && self.t[a - 1] == '\n' && self.t[a - 2] == '\r' {
                            2
                        } else {
                            1
                        };
                        breaks += 1;
                    }
                }
            }
            "word" | "text" | "sentence" | "between" => {
                let starts = a == 0 || is_break(self.t[a - 1]) || space(a - 1);
                if starts && space(b) {
                    b += 1;
                } else if a > 0
                    && space(a - 1)
                    && self
                        .at(b)
                        .is_some_and(|c| is_break(c) || ",.;:!?)".contains(c))
                {
                    a -= 1;
                }
            }
            _ => {}
        }
        (a, b)
    }

    /// A place for the cursor.
    pub fn place(&self, p: &Value) -> Result<usize, String> {
        let text = p["text"].as_str().unwrap_or("");
        Ok(match p["where"].as_str().unwrap_or("end") {
            "start" => 0,
            "before" => self.find_one(text)?.0,
            "after" => self.find_one(text)?.1,
            "cursor" => self.sel.1,
            "line" => {
                let (k, lines) = (p["nth"].as_u64().unwrap_or(1).max(1) as usize, self.lines());
                let l = lines.get(k - 1);
                l.ok_or_else(|| format!("there are only {} lines", lines.len()))?
                    .0
            }
            _ => {
                let mut e = self.t.len();
                while e > 0 && is_break(self.t[e - 1]) && self.t.len() - e < 4 {
                    e -= 1; // rich text boxes end in a hidden line break
                }
                e
            }
        })
    }

    /// `new` with the spaces it needs when put at `i`.
    fn fitted(&self, i: usize, new: &str) -> String {
        let mut s = new.to_string();
        let first = new.chars().next().unwrap_or(' ');
        let joins = ",.;:!?)%".contains(first) || first.is_whitespace();
        if i > 0 && !joins && !self.t[i - 1].is_whitespace() && !"([“\"'".contains(self.t[i - 1])
        {
            s.insert(0, ' ');
        }
        let next = self.at(i);
        if next.is_some_and(char::is_alphanumeric) && !new.ends_with(char::is_whitespace) {
            s.push(' ');
        }
        s
    }

    fn utf16(&self, i: usize) -> usize {
        self.t[..i].iter().map(|c| c.len_utf16()).sum()
    }
}

/// How many characters at the end of `t` are `typed`, whatever kind of line break the app uses.
fn ends_like(t: &[char], typed: &[char]) -> Option<usize> {
    let mut i = t.len();
    for &c in typed.iter().rev().filter(|c| **c != '\r') {
        i = i.checked_sub(1)?;
        if c == '\n' && is_break(t[i]) {
            if t[i] == '\n' && i > 0 && t[i - 1] == '\r' {
                i -= 1;
            }
        } else if t[i] != c {
            return None;
        }
    }
    Some(t.len() - i)
}

/// UTF-16 offset → character offset.
fn from_utf16(text: &str, units: usize) -> usize {
    let mut left = units;
    text.chars()
        .take_while(|c| {
            let fits = left >= c.len_utf16();
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .count()
}

/// The text in capitals, small letters, Title Case, or with a capital first letter.
fn recase(how: &str, s: &str) -> String {
    let first_up = |w: &str| {
        let mut c = w.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    };
    match how {
        "upper" => s.to_uppercase(),
        "lower" => s.to_lowercase(),
        "title" => s
            .split_inclusive(char::is_whitespace)
            .map(first_up)
            .collect(),
        _ => first_up(s),
    }
}

/// "Monday" replaced by "tuesday" becomes "Tuesday".
fn like(old: &str, new: &str) -> String {
    let mut c = old.chars();
    let (first, second) = (c.next(), c.next());
    let name = first.is_some_and(char::is_uppercase) && !second.is_some_and(char::is_uppercase);
    if name && new.chars().all(|c| !c.is_uppercase()) {
        recase("capitalize", new)
    } else {
        new.to_string()
    }
}

/// Words that continue a sentence: dictation writes them small after a comma or a plain word.
const CONTINUES: &[&str] = &[
    "and", "but", "or", "so", "because", "the", "a", "an", "to", "of", "in", "on", "at", "for",
    "with", "from", "that", "which", "who", "when", "where", "if", "then", "than", "as", "by",
    "is", "are", "was", "were", "it", "this", "these", "those", "my", "your", "our", "their",
    "not", "also", "until", "after", "before", "about", "into",
];

/// Spoken words as they should continue the text before the cursor: one space, and a capital only
/// where a sentence starts.
pub fn flow(before: &str, new: &str) -> String {
    let new = new.trim_matches(' ');
    let last = before.trim_end_matches(' ').chars().last();
    let starts = last.is_none_or(|c| is_break(c) || matches!(c, '.' | '!' | '?' | '…' | '।'));
    let first = new
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or("");
    let mut s = if starts {
        recase("capitalize", new)
    } else if CONTINUES.contains(&first.to_lowercase().as_str()) {
        let mut c = new.chars();
        c.next()
            .map(|f| f.to_lowercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    } else {
        new.to_string()
    };
    let joined = new.starts_with(|c: char| ",.;:!?)".contains(c) || is_break(c));
    let gap = before
        .chars()
        .last()
        .is_none_or(|c| c.is_whitespace() || "([“\"".contains(c));
    if !joined && !gap {
        s.insert(0, ' ');
    }
    s
}

/// The part read last for a rewrite, kept in memory so the rewrite replaces exactly that.
static LAST_READ: Mutex<Option<(String, Span)>> = Mutex::new(None);

pub(super) async fn read_box(target: Option<&str>) -> ToolResult<(Doc, Value)> {
    let mut req = json!({"cmd": "edit", "op": "state"});
    if let Some(t) = target {
        req["target"] = t.into();
    }
    let v = request(req).await?;
    Ok((Doc::from_helper(&v), v))
}

/// What to do with the chosen characters.
enum Act {
    /// Replace each span with its text (empty = delete).
    Write(Vec<(Span, String)>),
    /// Select one span, then do this.
    With(Span, &'static str),
    Format(Option<Span>, String),
}

const FORMATS: &[&str] = &[
    "bold",
    "italic",
    "underline",
    "bigger",
    "smaller",
    "center",
    "left",
    "right",
    "justify",
    "bullets",
    "heading",
];

fn plan(doc: &Doc, args: &Value) -> Result<Act, String> {
    let action = args["action"].as_str().unwrap_or("");
    let kind = args["part"].as_str().unwrap_or("selection");
    let with = args["with"].as_str().unwrap_or("");
    let spans = || doc.part(args);
    // For anything but deleting, a word is the word, not the comma after it.
    let bare = |s: Span| if kind == "word" { doc.bare(s) } else { s };
    Ok(match action {
        "delete" => Act::Write(
            spans()?
                .into_iter()
                .map(|s| (doc.to_delete(kind, s), String::new()))
                .collect(),
        ),
        "replace" if kind == "last_read" => {
            let last = LAST_READ.lock().unwrap().clone();
            let (old, s) = last.ok_or("I haven't read that text yet")?;
            if s.1 > doc.t.len() || doc.slice(s) != old {
                return Err("the text changed meanwhile, so I left it alone".into());
            }
            Act::Write(vec![(s, with.to_string())])
        }
        "replace" => Act::Write(
            spans()?
                .into_iter()
                .map(|s| (bare(s), like(&doc.slice(bare(s)), with)))
                .collect(),
        ),
        "upper" | "lower" | "title" | "capitalize" => Act::Write(
            spans()?
                .into_iter()
                .map(|s| (s, recase(action, &doc.slice(s))))
                .collect(),
        ),
        "insert" => {
            let i = doc.place(args)?;
            Act::Write(vec![((i, i), doc.fitted(i, with))])
        }
        "move" => {
            let i = doc.place(args)?;
            Act::With((i, i), "select")
        }
        "paste" => {
            let i = doc.place(args)?;
            Act::With((i, i), "paste")
        }
        "select" | "copy" | "cut" => {
            let s = bare(spans()?[0]);
            let act = match action {
                "select" => "select",
                "copy" => "copy",
                _ => "cut",
            };
            Act::With(s, act)
        }
        f if FORMATS.contains(&f) => {
            let part = args["part"].as_str().is_some_and(|p| p != "selection");
            // Nothing chosen: the keys switch the look on for what is typed next.
            let s = if part {
                Some(bare(spans()?[0]))
            } else {
                spans().ok().map(|v| v[0])
            };
            Act::Format(s, f.to_string())
        }
        a => return Err(format!("I don't know how to `{a}` text")),
    })
}

/// "the last two words", for the spoken answer.
fn named(args: &Value) -> String {
    let text = args["text"].as_str().unwrap_or("").trim();
    let kind = args["part"].as_str().unwrap_or("selection");
    match kind {
        "all" => "all the text".into(),
        "text" if args["every"] == true => format!("every “{text}”"),
        "text" => format!("“{text}”"),
        "after" => format!("everything after “{text}”"),
        "before" => format!("everything before “{text}”"),
        "between" => format!("from “{text}” to “{}”", args["to"].as_str().unwrap_or("")),
        "spaces" => "the extra spaces".into(),
        "word" | "sentence" | "line" | "paragraph" => {
            let n = args["count"].as_u64().unwrap_or(1);
            let which = match args["nth"].as_i64() {
                None => "this".to_string(),
                Some(-1) => "the last".into(),
                Some(1) => "the first".into(),
                Some(k) => return format!("{kind} {k}"),
            };
            if n == 1 {
                format!("{which} {kind}")
            } else {
                format!("{which} {n} {kind}s")
            }
        }
        _ => "that text".into(),
    }
}

async fn apply(doc: &Doc, state: &Value, act: Act, stay: bool) -> ToolResult<Value> {
    let range = |s: Span| json!([doc.utf16(s.0), doc.utf16(s.1)]);
    let mut req =
        json!({"cmd": "edit", "op": "apply", "length": state["length"], "window": state["hwnd"]});
    match act {
        Act::Write(all) => {
            let all: Vec<_> = all
                .into_iter()
                .filter(|(s, w)| doc.slice(*s) != *w || s.0 == s.1)
                .collect();
            if all.is_empty() {
                return Err(ToolError::Failed("it already looks like that".into()));
            }
            if all.len() > 60 {
                return Err(ToolError::Failed(format!(
                    "that's {} places, more than I change at once",
                    all.len()
                )));
            }
            req["act"] = "write".into();
            // Last first, so the earlier offsets stay true.
            req["edits"] = all
                .iter()
                .rev()
                .map(|(s, w)| json!({"range": range(*s), "expect": doc.slice(*s), "with": w}))
                .collect();
            let mut want = doc.t.clone();
            for (s, w) in all.iter().rev() {
                want.splice(s.0..s.1, w.chars());
            }
            let cur = doc.sel.1;
            if stay && all.iter().all(|(s, w)| s.1 <= cur && !w.contains('\n')) {
                let cut: usize = all.iter().map(|(s, _)| s.1 - s.0).sum();
                let put: usize = all.iter().map(|(_, w)| w.chars().count()).sum();
                let at = want[..cur + put - cut].iter().map(|c| c.len_utf16());
                req["caret"] = at.sum::<usize>().into();
            }
            req["want"] = want.into_iter().collect::<String>().into();
        }
        Act::With(s, what) => {
            req["act"] = what.into();
            req["edits"] = json!([{"range": range(s), "expect": doc.slice(s)}]);
        }
        Act::Format(s, how) => {
            req["act"] = "format".into();
            req["format"] = how.into();
            if let Some(s) = s {
                req["edits"] = json!([{"range": range(s), "expect": doc.slice(s)}]);
            }
        }
    }
    request(req).await
}

pub(super) fn undo_receipt(v: &Value) -> Option<Value> {
    v["edit"].as_u64().map(|id| json!({ "edit": id }))
}

pub(super) async fn undo_edit(receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
    if ctx.dry_run {
        return Ok(());
    }
    request(json!({"cmd": "edit", "op": "undo", "edit": receipt["edit"]}))
        .await
        .map(|_| ())
}

/// `input.erase` of a phrase goes through here first. `None`: this box can't be edited exactly, so
/// the older way should try.
pub(super) async fn try_edit(args: &Value) -> Option<ToolResult<Value>> {
    let (doc, state) = read_box(args["target"].as_str()).await.ok()?;
    let act = plan(&doc, args).ok()?;
    Some(apply(&doc, &state, act, false).await)
}

pub struct TextEdit(ToolSpec);
impl TextEdit {
    pub fn new() -> Self {
        let mut s = spec(
            "text.edit",
            Tier::Sensitive,
            "Edit, select, copy, format or read part of the text in the box the cursor is in, in any app. \
             part says which: word, sentence, line or paragraph (nth: 1 first, 2 second, -1 last, none = the one \
             at the cursor; count for several), text (an exact phrase in text), after / before (everything after \
             or before text), between (from text to to), all, or selection. insert, move and paste use where \
             (start, end, before or after text, or line with nth). replace and insert put in with.",
            json!({"type": "object", "properties": {
                "action": {"enum": ["delete", "replace", "insert", "select", "copy", "cut", "paste", "move", "read",
                    "upper", "lower", "title", "capitalize", "bold", "italic", "underline", "bigger", "smaller",
                    "center", "left", "right", "justify", "bullets", "heading", "find"]},
                "part": {"enum": ["word", "sentence", "line", "paragraph", "text", "after", "before", "between",
                    "all", "selection", "spaces", "last_read"]},
                "nth": {"type": "integer"},
                "count": {"type": "integer", "minimum": 1, "maximum": 500},
                "text": {"type": "string"},
                "to": {"type": "string"},
                "every": {"type": "boolean", "description": "every place the text appears"},
                "with": {"type": "string", "description": "the new words"},
                "where": {"enum": ["start", "end", "before", "after", "line", "cursor"]},
                "stay": {"type": "boolean", "description": "put the cursor back where it was"},
                "target": {"type": "string"}
            }, "required": ["action"]}),
            &[
                "delete the last sentence",
                "select the second paragraph",
                "change Monday to Tuesday in this text",
                "insert very before good",
                "make the last word uppercase",
                "make it bold",
            ],
        );
        (s.undoable, s.timeout_ms) = (true, 60_000);
        Self(s)
    }
}

#[async_trait]
impl Tool for TextEdit {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let action = arg_str(&args, "action")?.to_string();
        let what = named(&args);
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!("Would {action} {what}.")));
        }
        let failed = ToolError::Failed;
        if action == "find" {
            let mut req = json!({"cmd": "edit", "op": "find", "text": arg_str(&args, "text")?});
            if let Some(t) = args["target"].as_str() {
                req["target"] = t.into();
            }
            request(req).await?;
            return Ok(ToolOutput::text(format!(
                "Searched for {what} in this window."
            )));
        }
        let (doc, state) = read_box(args["target"].as_str()).await?;
        let place = state["window"].as_str().unwrap_or("the window");
        if action == "read" {
            let s = match doc.part(&args) {
                Ok(v) => v[0],
                // "fix the grammar" with nothing selected: the whole box.
                Err(_) if args["part"].as_str().is_none_or(|p| p == "selection") => {
                    doc.part(&json!({"part": "all"})).map_err(failed)?[0]
                }
                Err(e) => return Err(failed(e)),
            };
            let s = doc.trim(s);
            let text = doc.slice(s);
            *LAST_READ.lock().unwrap() = Some((text.clone(), s));
            return Ok(ToolOutput {
                summary: format!("Read {} characters.", text.chars().count()),
                data: json!({ "text": text }),
                untrusted: true,
                undo: None,
            });
        }
        let act = plan(&doc, &args).map_err(failed)?;
        let places = match &act {
            Act::Write(all) => all.len(),
            _ => 1,
        };
        let v = apply(&doc, &state, act, args["stay"] == true).await?;
        let n = if places > 1 {
            format!(", {places} places")
        } else {
            String::new()
        };
        let with = args["with"].as_str().unwrap_or("");
        let summary = match action.as_str() {
            "delete" => format!("Deleted {what}{n}."),
            "replace" if args["part"] == "last_read" => "Changed the text.".into(),
            "replace" => format!("Replaced {what} with “{with}”{n}."),
            "insert" => format!("Added “{with}”."),
            "select" => format!("Selected {what}."),
            "copy" => format!("Copied {what}."),
            "cut" => format!("Cut {what}."),
            "paste" => "Pasted.".into(),
            "move" => "Moved the cursor.".into(),
            f if FORMATS.contains(&f) && v["looks"] == true => format!("Changed the look: {f}."),
            f if FORMATS.contains(&f) => {
                format!("Pressed the keys for {f} in {place}, but I can't confirm how it looks.")
            }
            _ => format!("Changed the capitals of {what}."),
        };
        Ok(ToolOutput {
            summary,
            undo: undo_receipt(&v),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        undo_edit(receipt, ctx).await
    }
}

// ---------------------------------------------------------------- dictation

/// Types what the user dictates. Starting asks once (as the Settings say); the agent then lets
/// the following pieces through until dictation ends. Never offered to the model.
pub struct Dictate(ToolSpec);
impl Dictate {
    pub fn new() -> Self {
        let mut s = spec(
            "input.dictate",
            Tier::Sensitive,
            "Type what the user dictates (used by Neo itself).",
            json!({"type": "object", "properties": {
                "action": {"enum": ["start", "write"]},
                "text": {"type": "string"}
            }, "required": ["action"]}),
            &["start dictation"],
        );
        (s.undoable, s.timeout_ms) = (true, 30_000);
        Self(s)
    }
}

#[async_trait]
impl Tool for Dictate {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    fn ask(&self, args: &Value) -> Option<String> {
        Some(match args["text"].as_str() {
            Some(t) => format!("Type “{t}”"),
            None => {
                "Type everything you say, wherever the cursor is, until you say “stop dictation”"
                    .into()
            }
        })
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        if ctx.dry_run {
            return Ok(ToolOutput::text("Would type what you dictate."));
        }
        if args["action"] == "start" {
            return Ok(ToolOutput::text(
                "Go ahead, I'm typing. Say stop dictation when you're done.",
            ));
        }
        let said = arg_str(&args, "text")?;
        let text = match read_box(None).await {
            Ok((doc, _)) => flow(&doc.slice((0, doc.sel.0)), said),
            Err(_) => format!("{said} "), // an app that doesn't show its text
        };
        let v = request(json!({"cmd": "input", "action": "type", "text": text})).await?;
        Ok(ToolOutput {
            summary: format!("Typed {} characters.", text.chars().count()),
            undo: undo_receipt(&v),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        undo_edit(receipt, ctx).await
    }
}

// ---------------------------------------------------------------- save as

pub struct SaveAs(ToolSpec);
impl SaveAs {
    pub fn new() -> Self {
        let mut s = spec(
            "input.save_as",
            Tier::Sensitive,
            "Save the document in the front window under a new name, in Documents unless the user names another folder.",
            json!({"type": "object", "properties": {
                "name": {"type": "string", "minLength": 1},
                "folder": {"type": "string"}
            }, "required": ["name"]}),
            &["save this as report", "save as budget on the desktop"],
        );
        s.timeout_ms = 30_000;
        Self(s)
    }
}

#[async_trait]
impl Tool for SaveAs {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn prepare(&self, args: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        let name = super::fileops::valid_name(arg_str(&args, "name")?)?;
        let at = args["folder"].as_str().unwrap_or("documents");
        let folder = super::fileops::folder(at, ctx)?;
        // The app adds its own file type, so look for the name with any type.
        let taken = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                let p = e.path();
                let is = |s: Option<&std::ffi::OsStr>| {
                    s.is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(&name))
                };
                p.is_file() && (is(p.file_stem()) || is(p.file_name()))
            });
        if taken {
            return Err(ToolError::Failed(format!(
                "there's already a file called {name} there, so pick another name"
            )));
        }
        Ok(json!({ "name": name, "folder": folder }))
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let (name, folder) = (arg_str(&args, "name")?, arg_str(&args, "folder")?);
        let path = std::path::Path::new(folder).join(name);
        if !ctx.dry_run {
            // Save windows don't understand the long form of a path and fall back to another folder.
            let full = path.to_string_lossy();
            let full = full.strip_prefix(r"\\?\").unwrap_or(&full);
            request(json!({"cmd": "edit", "op": "save_as", "path": full})).await?;
        }
        let place = super::fileops::place(&path);
        Ok(ToolOutput::text(format!("Saved as {name} in {place}.")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` marks the cursor; `[` and `]` a selection.
    fn doc(s: &str) -> Doc {
        let find = |c: char| {
            s.chars()
                .filter(|x| *x == c || !"|[]".contains(*x))
                .position(|x| x == c)
        };
        let text: String = s.chars().filter(|c| !"|[]".contains(*c)).collect();
        let n = text.chars().count();
        let sel = match (find('['), find(']')) {
            (Some(a), Some(b)) => (a, b),
            _ => {
                let c = find('|').unwrap_or(n);
                (c, c)
            }
        };
        Doc::new(&text, sel)
    }

    fn after(s: &str, args: Value) -> String {
        let d = doc(s);
        match plan(&d, &args) {
            Ok(Act::Write(all)) => {
                let mut t = d.t.clone();
                for (s, w) in all.iter().rev() {
                    t.splice(s.0..s.1, w.chars());
                }
                t.into_iter().collect()
            }
            Ok(Act::With(s, how)) => format!("{how}<{}>@{}", d.slice(s), s.0),
            Ok(Act::Format(s, how)) => {
                format!("{how}<{}>", s.map_or(String::new(), |s| d.slice(s)))
            }
            Err(e) => format!("error: {e}"),
        }
    }

    #[test]
    fn deletes_parts_cleanly() {
        let two = "Dr. Rao paid 3.5 lakh. It was late! Was it?";
        for (s, p, want) in [
            (
                two,
                json!({"part": "sentence", "nth": -1}),
                "Dr. Rao paid 3.5 lakh. It was late! ",
            ),
            (
                two,
                json!({"part": "sentence", "nth": 1}),
                "It was late! Was it?",
            ),
            (
                two,
                json!({"part": "sentence", "nth": 2}),
                "Dr. Rao paid 3.5 lakh. Was it?",
            ),
            (
                two,
                json!({"part": "word", "nth": 1}),
                "Rao paid 3.5 lakh. It was late! Was it?",
            ),
            ("a big| cat", json!({"part": "word", "nth": -1}), "a cat"),
            ("|one two", json!({"part": "word", "nth": -1}), "one "),
            (
                "one two three four",
                json!({"part": "word", "nth": -1, "count": 3}),
                "one ",
            ),
            ("a\r\nb\r\nc", json!({"part": "line", "nth": 1}), "b\r\nc"),
            ("a\nb\nc", json!({"part": "line", "nth": -1}), "a\nb"),
            ("a\rb|\rc", json!({"part": "line"}), "a\rc"),
            (
                "P one.\nmore\n\nP two.\n\nP three.",
                json!({"part": "paragraph", "nth": 2}),
                "P one.\nmore\n\nP three.",
            ),
            (
                "P one.\n\nP two.",
                json!({"part": "paragraph", "nth": -1}),
                "P one.",
            ),
            (
                "first\nsecond\nthird",
                json!({"part": "paragraph", "nth": 1}),
                "second\nthird",
            ),
            (
                "hello big world, bye",
                json!({"part": "after", "text": "Hello"}),
                "hello",
            ),
            (
                "hello big world, bye",
                json!({"part": "before", "text": "world"}),
                "world, bye",
            ),
            (
                "say hello my friend goodbye now",
                json!({"part": "between", "text": "hello", "to": "goodbye"}),
                "say now",
            ),
            (
                "one cat, and dog",
                json!({"part": "text", "text": "cat"}),
                "one, and dog",
            ),
            ("a  b   c", json!({"part": "spaces"}), "a b c"),
            (
                "keep [this part] here",
                json!({"part": "selection"}),
                "keep  here",
            ),
        ] {
            let mut args = p.clone();
            args["action"] = "delete".into();
            assert_eq!(after(s, args), want, "{s:?} {p}");
        }
    }

    #[test]
    fn replaces_and_inserts() {
        let go = |s: &str, a: Value| after(s, a);
        assert_eq!(
            go(
                "Monday or monday, not Mondays",
                json!({"action": "replace", "part": "text", "text": "monday", "with": "tuesday", "every": true})
            ),
            "Tuesday or tuesday, not Mondays",
            "whole words only, capitals kept"
        );
        assert_eq!(
            go(
                "the last word.",
                json!({"action": "replace", "part": "word", "nth": -1, "with": "one"})
            ),
            "the last one."
        );
        for (at, with, want) in [
            (
                json!({"where": "before", "text": "good"}),
                "very",
                "It is very good",
            ),
            (json!({"where": "after", "text": "It"}), ",", "It, is good"),
            (json!({"where": "start"}), "Well,", "Well, It is good"),
            (json!({"where": "end"}), "now", "It is good now"),
        ] {
            let mut a = at.clone();
            a["action"] = "insert".into();
            a["with"] = with.into();
            assert_eq!(go("It is good", a), want, "{at}");
        }
        assert_eq!(
            go("hello big world", json!({"action": "title", "part": "all"})),
            "Hello Big World"
        );
        assert_eq!(
            go(
                "hello world",
                json!({"action": "upper", "part": "word", "nth": -1})
            ),
            "hello WORLD"
        );
    }

    #[test]
    fn selects_moves_and_formats() {
        let go = |s: &str, a: Value| after(s, a);
        assert_eq!(
            go(
                "Hi, world.",
                json!({"action": "select", "part": "word", "nth": -1})
            ),
            "select<world>@4"
        );
        assert_eq!(
            go(
                "a\r\nbb\r\nc",
                json!({"action": "move", "where": "line", "nth": 3})
            ),
            "select<>@7"
        );
        assert_eq!(
            go(
                "one two",
                json!({"action": "move", "where": "after", "text": "one"})
            ),
            "select<>@3"
        );
        assert_eq!(go("x y", json!({"action": "bold"})), "bold<>");
        assert_eq!(
            go("x y", json!({"action": "bold", "part": "word", "nth": 1})),
            "bold<x>"
        );
        for (s, a, why) in [
            (
                "x",
                json!({"action": "select", "part": "paragraph", "nth": 4}),
                "only 1 paragraph",
            ),
            (
                "x",
                json!({"action": "delete", "part": "text", "text": "zebra"}),
                "can't find",
            ),
            ("x", json!({"action": "delete"}), "nothing is selected"),
            (
                "",
                json!({"action": "upper", "part": "word", "nth": -1}),
                "empty",
            ),
            (
                "one two",
                json!({"action": "delete", "part": "word", "nth": -5}),
                "aren't that many",
            ),
        ] {
            let e = go(s, a);
            assert!(e.starts_with("error") && e.contains(why), "{e}");
        }
    }

    #[test]
    fn emoji_offsets_survive_both_ways() {
        let v = json!({"text": "hi 😀 there", "start": 5, "end": 5, "typed": "hi 😀"});
        let d = Doc::from_helper(&v);
        assert_eq!((d.sel.0, d.typed), (4, 4));
        assert_eq!(d.utf16(4), 5);
        assert_eq!(d.part(&json!({"part": "selection"})).unwrap(), [(0, 4)]);
    }

    #[test]
    fn dictation_flows_on() {
        for (before, said, want) in [
            ("", "hello there.", "Hello there."),
            ("Hello there.", "how are you?", " How are you?"),
            ("I went", "To the shop", " to the shop"),
            ("I met", "Priya today", " Priya today"),
            ("Hello", ", world", ", world"),
            ("Line\n", "next", "Next"),
            ("Dear ", "Sam", "Sam"),
        ] {
            assert_eq!(flow(before, said), want, "{before:?} + {said:?}");
        }
    }
}
