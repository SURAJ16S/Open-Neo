//! Spoken text editing: punctuation said as words, "select the last sentence", "make the title
//! bold", dictation, and requests to rework text. As in `commands`, only certain phrases count;
//! anything else returns `None` and the model decides.

use serde_json::{Value, json};

use crate::commands::{number, ordinal, times};
use crate::intent::Intent;

fn tool(name: &'static str, args: Value) -> Option<Intent> {
    Some(Intent::Tool { name, args })
}

fn key(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// The rest of `text` after any of these beginnings.
fn after<'a>(text: &'a str, starts: &[&str]) -> Option<&'a str> {
    starts.iter().find_map(|p| {
        text.get(..p.len())
            .filter(|h| h.eq_ignore_ascii_case(p))
            .map(|_| text[p.len()..].trim())
    })
}

fn without<'a>(text: &'a str, ends: &[&str]) -> Option<&'a str> {
    ends.iter().find_map(|p| {
        let at = text.len().checked_sub(p.len())?;
        text.get(at..)
            .filter(|t| t.eq_ignore_ascii_case(p))
            .map(|_| text[..at].trim())
    })
}

/// Cut at the last `sep`, ignoring capitals.
fn cut<'a>(text: &'a str, sep: &str) -> Option<(&'a str, &'a str)> {
    let i = text.to_ascii_lowercase().rfind(sep)?;
    Some((text[..i].trim(), text[i + sep.len()..].trim()))
}

fn cut_first<'a>(text: &'a str, sep: &str) -> Option<(&'a str, &'a str)> {
    let i = text.to_ascii_lowercase().find(sep)?;
    Some((text[..i].trim(), text[i + sep.len()..].trim()))
}

// ---------------------------------------------------------------- spoken punctuation

enum Mark {
    /// Sits against the word before: "hello," "why?"
    Close(&'static str),
    /// Sits against the word after: "(" "“"
    Open(&'static str),
    /// No space on either side: "/" "-"
    Join(&'static str),
    /// Spaces on both sides: " - "
    Free(&'static str),
    Break(&'static str),
}
use Mark::{Break, Close, Free, Join, Open};

fn mark(words: &[String]) -> Option<(usize, Mark)> {
    let w = |i: usize| words.get(i).map_or("", String::as_str);
    Some(match (w(0), w(1), w(2)) {
        ("question", "mark", _) => (2, Close("?")),
        ("exclamation", "mark" | "point", _) => (2, Close("!")),
        ("full", "stop", _) => (2, Close(".")),
        ("new", "line", _) => (2, Break("\n")),
        ("newline", ..) => (1, Break("\n")),
        ("new", "paragraph", _) => (2, Break("\n\n")),
        ("open", "bracket" | "brackets" | "parenthesis" | "parentheses", _) => (2, Open("(")),
        ("close" | "closed", "bracket" | "brackets" | "parenthesis" | "parentheses", _) => {
            (2, Close(")"))
        }
        ("open", "quote" | "quotes", _) => (2, Open("\"")),
        ("close" | "closed" | "end", "quote" | "quotes", _) => (2, Close("\"")),
        ("open", "inverted", "commas") => (3, Open("\"")),
        ("close" | "closed", "inverted", "commas") => (3, Close("\"")),
        ("comma", ..) => (1, Close(",")),
        ("semicolon", ..) => (1, Close(";")),
        ("semi", "colon", _) => (2, Close(";")),
        ("colon", n, _) if !matches!(n, "cancer" | "cleanse" | "health" | "surgery") => {
            (1, Close(":"))
        }
        ("hyphen", ..) => (1, Join("-")),
        ("dash", n, _) if !matches!(n, "of" | "board" | "cam") => (1, Free("-")),
        ("forward", "slash", _) => (2, Join("/")),
        ("underscore", ..) => (1, Join("_")),
        ("hashtag", ..) => (1, Open("#")),
        ("ellipsis", ..) => (1, Close("…")),
        ("then", "tab", "then") => (3, Break("\t")),
        ("tab", "key", _) => (2, Break("\t")),
        ("period", "" | "new", _) => (1, Close(".")),
        _ => return None,
    })
}

/// Words before a mark's name that make it a word and not a mark: "a comma", "this long period".
const TALKS_ABOUT: &[&str] = &[
    "a", "an", "the", "this", "that", "no", "every", "each", "word", "words", "any", "one", "my",
    "with", "without", "of", "trial", "long", "short", "time", "same", "notice", "first", "last",
    "free", "grace", "called", "another",
];

const ENDINGS: &[&str] = &[
    "com", "org", "net", "in", "co", "io", "uk", "edu", "gov", "ai", "app", "dev", "us", "info",
];
/// "look at example.com", "meet me at …": a place, not somebody's address.
const NOT_A_NAME: &[&str] = &[
    "me",
    "us",
    "him",
    "her",
    "them",
    "it",
    "look",
    "is",
    "are",
    "available",
    "find",
    "order",
    "online",
    "shop",
    "meet",
    "up",
    "page",
    "site",
    "website",
    "visit",
    "or",
    "and",
    "here",
    "back",
    "more",
];

/// "sam at example dot com" → "sam@example.com", "example dot com" → "example.com".
fn addresses(words: Vec<String>) -> Vec<String> {
    let mut w = words;
    // "example dot co dot in"
    let mut i = 1;
    while i + 1 < w.len() {
        let after_dot = key(&w[i + 1]);
        let chain = w[i - 1].contains('.') || ENDINGS.contains(&after_dot.as_str()) || {
            key(w.get(i + 2).map_or("", String::as_str)) == "dot"
                && ENDINGS.contains(&key(w.get(i + 3).map_or("", String::as_str)).as_str())
        };
        let host = w[i - 1]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
        if key(&w[i]) == "dot" && chain && host && ENDINGS.contains(&after_dot.as_str()) {
            let tail: String = w[i + 1]
                .chars()
                .skip_while(|c| c.is_alphanumeric())
                .collect();
            let joined = format!("{}.{after_dot}{tail}", w[i - 1].to_lowercase());
            w.splice(i - 1..i + 2, [joined]);
        } else {
            i += 1;
        }
    }
    let is_host = |s: &str| {
        let s = s.trim_end_matches(|c: char| !c.is_alphanumeric());
        s.rsplit_once('.').is_some_and(|(a, b)| {
            !a.is_empty() && ENDINGS.contains(&b.to_lowercase().as_str()) && !a.contains('@')
        })
    };
    let mut i = 1;
    while i < w.len() {
        let rate = key(&w[i]) == "at"
            && w.get(i + 1).is_some_and(|x| key(x) == "the")
            && w.get(i + 2).is_some_and(|x| key(x) == "rate");
        let host = i + if rate { 3 } else { 1 };
        let name = key(&w[i - 1]);
        if key(&w[i]) == "at"
            && w.get(host).is_some_and(|h| is_host(h))
            && (rate || !NOT_A_NAME.contains(&name.as_str()))
        {
            let mut from = i - 1;
            let mut local = w[i - 1].clone();
            while from >= 2 {
                let sep = match key(&w[from - 1]).as_str() {
                    "dot" => '.',
                    "underscore" => '_',
                    "hyphen" => '-',
                    _ => break,
                };
                from -= 2;
                local = format!("{}{sep}{local}", w[from]);
            }
            let joined = format!("{local}@{}", w[host]).to_lowercase();
            w.splice(from..=host, [joined]);
            i = from + 1;
        } else {
            i += 1;
        }
    }
    w
}

/// Punctuation said as words, written as marks. Text without any comes back untouched.
pub fn spoken(text: &str) -> String {
    let before: Vec<String> = text.split_whitespace().map(String::from).collect();
    let words = addresses(before.clone());
    let keys: Vec<String> = words.iter().map(|w| key(w)).collect();
    let (mut out, mut i, mut changed) = (String::new(), 0, words != before);
    let (mut glue, mut capital) = (true, false);
    while i < words.len() {
        let about = i > 0 && TALKS_ABOUT.contains(&keys[i - 1].as_str());
        match mark(&keys[i..]).filter(|_| !about) {
            Some((n, m)) => {
                changed = true;
                i += n;
                // The recognizer adds its own marks around the word: "Hello, comma, how".
                let tidy = |s: &mut String| {
                    s.truncate(s.trim_end_matches([',', '.', ' ']).len());
                };
                match m {
                    Close(s) => {
                        tidy(&mut out);
                        out += s;
                        glue = false;
                        capital |= matches!(s, "." | "?" | "!");
                    }
                    Open(s) => {
                        if !glue {
                            out.push(' ');
                        }
                        out += s;
                        glue = true;
                    }
                    Join(s) => {
                        tidy(&mut out);
                        out += s;
                        glue = true;
                    }
                    Free(s) => {
                        tidy(&mut out);
                        out.push(' ');
                        out += s;
                        glue = false;
                    }
                    Break(s) => {
                        if out.ends_with(',') {
                            out.pop();
                        }
                        out += s;
                        glue = true;
                        capital = s != "\t";
                    }
                }
            }
            None => {
                if !glue {
                    out.push(' ');
                }
                glue = false;
                if std::mem::take(&mut capital) && !words[i].contains('@') {
                    let mut c = words[i].chars();
                    out.extend(c.next().into_iter().flat_map(char::to_uppercase));
                    out += c.as_str();
                } else {
                    out += &words[i];
                }
                i += 1;
            }
        }
    }
    if changed {
        out
    } else {
        text.trim().to_string()
    }
}

const CAPS: &[&str] = &[
    "in capital letters ",
    "in all capital letters ",
    "in block letters ",
    "in capitals ",
    "in all caps ",
    "in uppercase ",
];

/// "in capital letters important notice"
pub(crate) fn asks_capitals(text: &str) -> bool {
    after(text, CAPS).is_some()
}

/// What to write for "today's date", "IMPORTANT in capitals", "the email address sam at …".
pub fn to_write(text: &str, now: chrono::DateTime<chrono::Local>) -> String {
    let t = text.trim();
    let day = |d: i64| {
        (now + chrono::Duration::days(d))
            .format("%-d %B %Y")
            .to_string()
    };
    match t.to_lowercase().replace('’', "'").as_str() {
        "today's date" | "todays date" | "the date" | "the date today" | "the current date"
        | "current date" => return day(0),
        "tomorrow's date" | "tomorrows date" => return day(1),
        "yesterday's date" | "yesterdays date" => return day(-1),
        "the time" | "the current time" | "current time" | "the time now" => {
            return now.format("%-I:%M %p").to_string();
        }
        "the date and time" | "today's date and time" | "the current date and time" => {
            return format!("{}, {}", day(0), now.format("%-I:%M %p"));
        }
        _ => {}
    }
    if let Some(r) = after(t, CAPS) {
        return spoken(r).to_uppercase();
    }
    let ends: Vec<String> = CAPS.iter().map(|c| format!(" {}", c.trim())).collect();
    let ends: Vec<&str> = ends.iter().map(String::as_str).collect();
    if let Some(r) = without(t, &ends) {
        return spoken(r).to_uppercase();
    }
    if let Some(r) = after(t, &["the email address ", "the email ", "email address "]) {
        let a = spoken(r);
        if a.contains('@') {
            return a;
        }
    }
    spoken(t)
}

/// "a comma" → ",".
fn symbol(s: &str) -> Option<&'static str> {
    let keys: Vec<String> = s
        .split_whitespace()
        .map(key)
        .skip_while(|w| matches!(w.as_str(), "a" | "an" | "the"))
        .collect();
    match mark(&keys) {
        Some((n, Close(m) | Open(m) | Join(m) | Free(m) | Break(m))) if n == keys.len() => Some(m),
        _ => match keys.join(" ").as_str() {
            "space" => Some(" "),
            "dot" => Some("."),
            _ => None,
        },
    }
}

/// New words as they should be written: "a full stop", "the word hello", "hello comma".
fn wanted(s: &str) -> String {
    let s = s.trim().trim_matches(['"', '“', '”']);
    if let Some(m) = symbol(s) {
        return m.to_string();
    }
    let s = after(s, &["the words ", "the word ", "the text ", "the phrase "]).unwrap_or(s);
    spoken(s)
}

// ---------------------------------------------------------------- parts

const UNITS: &[&str] = &["word", "sentence", "line", "paragraph"];

/// "the last two sentences", "everything after hello", "paragraph 3", "the word good".
fn part(s: &str) -> Option<Value> {
    let s = s.trim().trim_end_matches(['.', '!', ',']);
    let s = [
        " of the document",
        " of the text",
        " of this text",
        " in the text",
        " in this text",
        " here",
    ]
    .iter()
    .find_map(|e| without(s, &[e]))
    .unwrap_or(s);
    let low = s.to_ascii_lowercase();
    let o = low
        .trim_start_matches("all of ")
        .trim_start_matches("the ")
        .trim_start_matches("my ");
    match o {
        "this" | "that" | "it" | "selection" | "selected text" | "selected part"
        | "selected words" | "this text" | "that text" | "this part" | "that part"
        | "what i selected" | "what you typed" => return Some(json!({ "part": "selection" })),
        "everything" | "all" | "all the text" | "all text" | "text" | "whole text"
        | "entire text" | "whole thing" | "whole document" | "entire document" | "document" => {
            return Some(json!({ "part": "all" }));
        }
        "title" | "heading" => return Some(json!({ "part": "line", "nth": 1 })),
        "extra spaces" | "double spaces" => return Some(json!({ "part": "spaces" })),
        _ => {}
    }
    let phrase = |t: &str| {
        let t = t.trim().trim_matches(['"', '“', '”', '\'']);
        let t = after(t, &["the word ", "the words "]).unwrap_or(t);
        let t = symbol(t).map_or_else(|| t.to_string(), String::from);
        (1..=8).contains(&t.split_whitespace().count()).then_some(t)
    };
    let whole = after(
        s,
        &[
            "everything ",
            "all the text ",
            "all text ",
            "the text ",
            "text ",
        ],
    );
    let rest = whole.unwrap_or(s);
    for (w, kind) in [("after ", "after"), ("before ", "before")] {
        if whole.is_some()
            && let Some(t) = after(rest, &[w])
        {
            return Some(json!({ "part": kind, "text": phrase(t)? }));
        }
    }
    if let Some(r) = after(rest, &["from "])
        && let Some((a, b)) = cut(r, " to ").or_else(|| cut(r, " till "))
    {
        if matches!(b.to_lowercase().as_str(), "the end" | "end") {
            return Some(json!({ "part": "after", "text": phrase(a)? }));
        }
        return Some(json!({ "part": "between", "text": phrase(a)?, "to": phrase(b)? }));
    }
    let w: Vec<&str> = o.split_whitespace().collect();
    let unit = |x: &str| {
        UNITS
            .iter()
            .copied()
            .find(|u| *u == x || x.strip_suffix('s') == Some(u))
    };
    let many = |n: i64| (n > 1).then_some(n);
    let found = match w.as_slice() {
        [u] | ["this" | "current" | "whole" | "entire", u] | ["this", "whole", u] => {
            unit(u).filter(|x| x == u).map(|u| json!({ "part": u }))
        }
        [u, n] if unit(u).is_some() && *u != "word" && *u != "words" => {
            number(n).map(|n| json!({ "part": unit(u), "nth": n }))
        }
        [which, n @ .., u] if unit(u).is_some() => {
            let nth = match *which {
                "previous" | "final" => Some(-1),
                w => ordinal(w),
            };
            let count = match n {
                [] => Some(1),
                ["few"] => Some(3),
                n => number(&n.join(" ")),
            };
            nth.zip(count).map(|(nth, c)| {
                let mut v = json!({ "part": unit(u), "nth": nth });
                if let Some(c) = many(c) {
                    v["count"] = c.into();
                }
                v
            })
        }
        _ => None,
    };
    if found.is_some() {
        return found;
    }
    let t = after(
        s,
        &[
            "the word ",
            "the words ",
            "word ",
            "words ",
            "the phrase ",
            "phrase ",
            "the text ",
        ],
    )?;
    Some(json!({ "part": "text", "text": phrase(t)? }))
}

fn edit(action: &str, part: Value) -> Option<Intent> {
    let mut v = part;
    v["action"] = action.into();
    if v["part"] == "selection" {
        v.as_object_mut()?.remove("part");
    }
    tool("text.edit", v)
}

fn format_word(w: &str) -> Option<&'static str> {
    Some(match w.trim() {
        "bold" => "bold",
        "italic" | "italics" | "italicized" => "italic",
        "underlined" | "underline" => "underline",
        "bigger" | "larger" => "bigger",
        "smaller" => "smaller",
        "centered" | "centred" | "in the center" | "in the centre" => "center",
        "a heading" | "heading" | "into a heading" => "heading",
        "uppercase" | "upper case" | "in uppercase" | "capital" | "capitals" | "in capitals"
        | "all caps" | "in capital letters" | "capital letters" => "upper",
        "lowercase" | "lower case" | "in lowercase" | "small letters" | "in small letters" => {
            "lower"
        }
        "title case" | "in title case" => "title",
        _ => return None,
    })
}

/// Settings and things that aren't words in a text: "change the volume to 50".
const NOT_TEXT: &[&str] = &[
    "volume",
    "brightness",
    "wallpaper",
    "theme",
    "voice",
    "name",
    "time",
    "alarm",
    "timer",
    "reminder",
    "password",
    "language",
    "font",
    "size",
    "color",
    "colour",
    "background",
    "mode",
    "settings",
    "setting",
    "resolution",
    "routine",
    "my",
    "your",
    "the",
    "tab",
    "window",
    "it",
    "song",
    "track",
    "channel",
    "file",
    "folder",
    "speed",
    "quality",
    "device",
    "output",
];

/// Every phrase that edits the text in front. `text` keeps the user's capitals.
pub fn parse(text: &str) -> Option<Intent> {
    let t = text.trim().trim_end_matches(['.', '!']).trim();
    let low = t.to_ascii_lowercase();
    let keys = |k: &str| tool("input.keys", json!({ "keys": k }));

    // Whole sentences with one meaning.
    match low.as_str() {
        "copy that" => return keys("ctrl+c"),
        "cut that" => return keys("ctrl+x"),
        "paste without formatting"
        | "paste as plain text"
        | "paste as text only"
        | "paste only the text"
        | "paste it without formatting" => return keys("ctrl+shift+v"),
        "show clipboard history"
        | "open clipboard history"
        | "show my clipboard history"
        | "clipboard history" => return keys("win+v"),
        "find next" | "find the next one" | "next match" => return keys("f3"),
        "find previous" | "find the previous one" | "previous match" => return keys("shift+f3"),
        "print"
        | "print this"
        | "print it"
        | "print the document"
        | "print this page"
        | "print the page"
        | "print this document" => return keys("ctrl+p"),
        "new document"
        | "open a new document"
        | "create a new document"
        | "start a new document" => {
            return keys("ctrl+n");
        }
        "increase the font size"
        | "increase font size"
        | "make the font bigger"
        | "make the text bigger"
        | "bigger font" => return edit("bigger", json!({})),
        "decrease the font size"
        | "decrease font size"
        | "reduce the font size"
        | "make the font smaller"
        | "make the text smaller"
        | "smaller font" => {
            return edit("smaller", json!({}));
        }
        "make a heading" => return edit("heading", json!({})),
        "add a bullet point"
        | "add bullet points"
        | "add bullets"
        | "make a bullet list"
        | "make it a bullet list"
        | "make this a bullet list" => {
            return edit("bullets", json!({}));
        }
        "new line" | "go to a new line" | "insert a new line" | "add a new line"
        | "start a new line" => return tool("input.type", json!({ "text": "\n" })),
        "new paragraph" | "start a new paragraph" | "insert a new paragraph" => {
            return tool("input.type", json!({ "text": "\n\n" }));
        }
        "remove extra spaces" => return edit("delete", json!({ "part": "spaces" })),
        _ => {}
    }
    for (side, k) in [
        ("center", "center"),
        ("centre", "center"),
        ("left", "left"),
        ("right", "right"),
    ] {
        let forms = [
            format!("align {side}"),
            format!("align it {side}"),
            format!("align this {side}"),
            format!("align the text {side}"),
            format!("align to the {side}"),
            format!("align the text to the {side}"),
            format!("{side} align"),
            format!("{side} align this"),
            format!("{side} the text"),
            format!("{side} this text"),
        ];
        if forms.contains(&low) {
            return edit(k, json!({}));
        }
    }

    // Moving the cursor.
    if let Some(r) = after(
        &low,
        &[
            "move the cursor ",
            "put the cursor ",
            "place the cursor ",
            "take the cursor ",
            "move cursor ",
            "put cursor ",
            "cursor ",
        ],
    ) {
        for (w, at) in [("after ", "after"), ("before ", "before")] {
            if let Some(x) = after(r, &[w]) {
                let from = t.len() - x.len(); // the same words with their capitals
                return tool(
                    "text.edit",
                    json!({ "action": "move", "where": at, "text": wanted(&t[from..]) }),
                );
            }
        }
        return place(r).or_else(|| steps_of_cursor(r, true));
    }
    if let Some(r) = after(&low, &["go to ", "jump to ", "move to "])
        && let Some(i) = place(&format!("to {r}"))
    {
        return Some(i);
    }
    if let Some(i) = after(&low, &["move ", "go "]).and_then(|r| steps_of_cursor(r, false)) {
        return Some(i);
    }

    if let Some(r) = after(t, &["select ", "highlight "]) {
        let p = part(r)?;
        // "select this", "highlight that": nothing to find.
        return (!matches!(p["part"].as_str()?, "selection" | "spaces" | "all"))
            .then(|| edit("select", p))
            .flatten();
    }
    for (verb, act) in [("copy ", "copy"), ("cut ", "cut")] {
        let Some(r) = after(t, &[verb]) else {
            continue;
        };
        // "copy the text hello world to my clipboard" gives the words to copy.
        let tails = [" to my clipboard", " to the clipboard", " to clipboard"];
        let given = without(r, &tails);
        if let Some(p) = part(given.unwrap_or(r))
            && !(given.is_some() && p["part"] == "text")
            && p["part"] != "selection"
            && p["part"] != "spaces"
        {
            return edit(act, p);
        }
    }
    if let Some(r) = after(&low, &["paste it ", "paste that ", "paste this ", "paste "]) {
        let at = match r {
            "at the end" | "at the bottom" => json!({ "where": "end" }),
            "at the beginning" | "at the start" | "at the top" => json!({ "where": "start" }),
            _ => {
                let (w, x) = ["after ", "before "]
                    .iter()
                    .find_map(|w| Some((w.trim(), after(r, &[w])?)))?;
                json!({ "where": w, "text": wanted(&t[t.len() - x.len()..]) })
            }
        };
        return edit("paste", at);
    }

    // Deleting the parts `commands::erase` doesn't know.
    if let Some(r) = after(t, &["delete ", "erase ", "remove ", "clear ", "cut out "]) {
        let p = part(r);
        if let Some(p) = p {
            let nth = p["nth"].as_i64();
            let mine = match p["part"].as_str()? {
                "sentence" | "paragraph" | "after" | "before" | "between" | "spaces" => true,
                "word" | "line" => {
                    nth.is_some_and(|n| n != -1) || p["count"].is_u64() && p["part"] == "line"
                }
                _ => false,
            };
            return mine.then(|| edit("delete", p)).flatten();
        }
        return None;
    }

    // Replacing.
    if let Some(r) = after(t, &["replace ", "change ", "swap "]) {
        let changing = low.starts_with("change");
        let (a, b) = if changing {
            cut_first(r, " to ").or_else(|| cut_first(r, " into "))?
        } else {
            cut_first(r, " with ").or_else(|| cut_first(r, " by "))?
        };
        let (mut a, mut b) = (a, b);
        let mut every = false;
        for end in [" everywhere", " in the whole document", " in all places"] {
            for s in [&mut a, &mut b] {
                if let Some(x) = without(s, &[end]) {
                    (*s, every) = (x, true);
                }
            }
        }
        for s in [&mut a, &mut b] {
            *s = without(
                s,
                &[
                    " in this text",
                    " in the text",
                    " in this document",
                    " in the document",
                ],
            )
            .unwrap_or(s);
        }
        if let Some(x) = after(a, &["all the ", "every ", "all ", "each "])
            && !x.is_empty()
            && x != "text"
        {
            (a, every) = (x, true);
        }
        let with = wanted(b);
        if with.trim().is_empty() && symbol(b).is_none() || with.split_whitespace().count() > 40 {
            return None;
        }
        if !every && let Some(mut p) = part(a) {
            if p["part"] == "selection" && (changing && a.eq_ignore_ascii_case("it")) {
                return None;
            }
            p["with"] = with.into();
            return edit("replace", p);
        }
        let named = after(a, &["the word ", "the words ", "word ", "words "]);
        let words: Vec<String> = a.split_whitespace().map(key).collect();
        let plain = !words.iter().any(|w| NOT_TEXT.contains(&w.as_str())) && words.len() <= 3;
        if changing && named.is_none() && !plain || words.len() > 8 {
            return None;
        }
        if !changing && !every && symbol(a).is_none() && symbol(b).is_none() {
            return None; // `commands::erase` has this one
        }
        let a = wanted(named.unwrap_or(a));
        let mut v = json!({ "part": "text", "text": a, "with": with });
        if every {
            v["every"] = true.into();
        }
        return edit("replace", v);
    }

    // Inserting.
    if let Some(r) = after(t, &["insert ", "add ", "put "]) {
        let sure = low.starts_with("insert");
        if let Some(i) = list(r) {
            return Some(i);
        }
        let at = [
            (" at the beginning", "start"),
            (" at the start", "start"),
            (" at the top", "start"),
            (" at the end", "end"),
            (" at the bottom", "end"),
        ];
        let r2 = without(r, &[" of the text", " of the document", " of this text"]).unwrap_or(r);
        for (tail, place) in at {
            if let Some(x) = without(r2, &[tail]) {
                let ok =
                    sure || symbol(x).is_some() || after(x, &["the word", "the text "]).is_some();
                return ok
                    .then(|| edit("insert", json!({ "where": place, "with": wanted(x) })))
                    .flatten();
            }
        }
        for at in ["before", "after"] {
            if let Some((x, y)) = cut(r, &format!(" {at} ")) {
                let ok = sure || symbol(x).is_some() || after(x, &["the word"]).is_some();
                let y = wanted(y);
                return (ok && (1..=8).contains(&y.split_whitespace().count()))
                    .then(|| {
                        edit(
                            "insert",
                            json!({ "where": at, "text": y, "with": wanted(x) }),
                        )
                    })
                    .flatten();
            }
        }
        return (sure && symbol(r).is_some())
            .then(|| tool("input.type", json!({ "text": wanted(r) })))
            .flatten();
    }

    // Capitals and looks.
    let direct = [
        ("capitalize ", "capitalize"),
        ("capitalise ", "capitalize"),
        ("uppercase ", "upper"),
        ("lowercase ", "lower"),
        ("bold ", "bold"),
        ("underline ", "underline"),
        ("italicize ", "italic"),
        ("italicise ", "italic"),
    ];
    for (verb, act) in direct {
        if let Some(r) = after(t, &[verb]) {
            let p = part(r).or_else(|| {
                let n = r.split_whitespace().count();
                (1..=3)
                    .contains(&n)
                    .then(|| json!({ "part": "text", "text": r }))
            })?;
            return edit(act, p);
        }
    }
    if let Some(r) = after(t, &["make ", "turn ", "put ", "convert "]) {
        let l = r.to_ascii_lowercase();
        // The looks are at the end: "the title bold and bigger".
        let cutat = l
            .char_indices()
            .filter(|(_, c)| *c == ' ')
            .map(|(i, _)| i)
            .find(|i| l[i + 1..].split(" and ").all(|w| format_word(w).is_some()))?;
        let looks: Vec<&str> = l[cutat + 1..]
            .split(" and ")
            .filter_map(format_word)
            .collect();
        let what = part(&r[..cutat])?;
        // "make it bigger" is about a window as often as about text.
        if what["part"] == "selection"
            && looks
                .iter()
                .all(|w| matches!(*w, "bigger" | "smaller" | "center"))
            && !l.contains("text")
        {
            return None;
        }
        let mut steps: Vec<(&'static str, Value)> = looks
            .iter()
            .filter_map(|w| match edit(w, what.clone())? {
                Intent::Tool { name, args } => Some((name, args)),
                _ => None,
            })
            .collect();
        return if steps.len() == 1 {
            let (name, args) = steps.remove(0);
            tool(name, args)
        } else {
            Some(Intent::Steps(steps))
        };
    }

    // "undo three times"
    if let Some(n) = after(&low, &["undo that ", "undo it ", "undo "]).and_then(times) {
        return keys(&vec!["ctrl+z"; n.clamp(1, 30) as usize].join(" "));
    }
    if let Some(r) = after(t, &["find ", "look for ", "search for "]) {
        let word = after(r, &["the word ", "the words ", "the text ", "the phrase "])
            .filter(|_| low.starts_with("find"));
        let tails = [
            " in this document",
            " in the document",
            " on this page",
            " on the page",
            " in this page",
            " in this file",
            " in the text",
            " in this text",
        ];
        let x = without(word.unwrap_or(r), &tails).or(word)?;
        return (1..=8)
            .contains(&x.split_whitespace().count())
            .then(|| tool("text.edit", json!({ "action": "find", "text": x })))
            .flatten();
    }
    save_as(t)
}

/// "to the end of the line", "at the beginning", "to line 20".
fn place(r: &str) -> Option<Intent> {
    let keys = |k: &str| tool("input.keys", json!({ "keys": k }));
    let r = after(r, &["to ", "at "])?.trim_start_matches("the ");
    if let Some(n) = after(r, &["line number ", "line "]) {
        let n = n
            .parse::<i64>()
            .ok()
            .or_else(|| number(n))
            .filter(|n| *n > 0)?;
        return tool(
            "text.edit",
            json!({ "action": "move", "where": "line", "nth": n }),
        );
    }
    let (end, of) = match r.split_once(" of ") {
        Some((e, of)) => (e, of.trim_start_matches("the ").trim_start_matches("this ")),
        None => (r, ""),
    };
    let first = match end {
        "start" | "beginning" => true,
        "top" if !of.is_empty() && of != "page" => true,
        "end" => false,
        "bottom" if !of.is_empty() && of != "page" => false,
        _ => return None,
    };
    match of {
        "line" => keys(if first { "home" } else { "end" }),
        "" | "document" | "text" | "file" | "box" => {
            keys(if first { "ctrl+home" } else { "ctrl+end" })
        }
        _ => None,
    }
}

/// "left three words", "down two lines", and with "the cursor" also plain "left".
fn steps_of_cursor(r: &str, cursor: bool) -> Option<Intent> {
    let (dir, rest) = r.split_once(' ').unwrap_or((r, ""));
    let dir = match dir {
        "left" | "back" | "backward" | "backwards" => "left",
        "right" | "forward" | "forwards" => "right",
        "up" => "up",
        "down" => "down",
        _ => return None,
    };
    let rest = rest.trim_start_matches("by ").trim_start_matches("a ");
    let (n, unit) = match rest.rsplit_once(' ') {
        Some((n, u)) => (number(n)?, u),
        None => (1, rest),
    };
    let k = match (unit.trim_end_matches('s'), dir) {
        ("word", "left") => "ctrl+left",
        ("word", "right") => "ctrl+right",
        ("letter" | "character" | "space", d) => d,
        ("line", "up") => "up",
        ("line", "down") => "down",
        ("", d) if cursor => d,
        _ => return None,
    };
    tool(
        "input.keys",
        json!({ "keys": vec![k; n.clamp(1, 60) as usize].join(" ") }),
    )
}

/// "a bullet list with milk, eggs and bread".
fn list(r: &str) -> Option<Intent> {
    let (items, numbered) = [
        ("a bullet list with ", false),
        ("a bullet list of ", false),
        ("a bulleted list with ", false),
        ("a numbered list with ", true),
        ("a numbered list of ", true),
    ]
    .iter()
    .find_map(|(p, n)| Some((after(r, &[p])?, *n)))?;
    if !items.contains(',') {
        return None; // "milk eggs and bread": the model can tell the items apart
    }
    let all: Vec<&str> = items
        .split(',')
        .flat_map(|x| x.split(" and "))
        .map(|x| x.trim().trim_start_matches("and "))
        .filter(|x| !x.is_empty())
        .collect();
    let text: Vec<String> = all
        .iter()
        .enumerate()
        .map(|(i, x)| match numbered {
            true => format!("{}. {x}", i + 1),
            false => format!("• {x}"),
        })
        .collect();
    tool("input.type", json!({ "text": text.join("\n") }))
}

fn save_as(t: &str) -> Option<Intent> {
    let name = after(
        t,
        &[
            "save as ",
            "save this as ",
            "save it as ",
            "save the file as ",
            "save this file as ",
            "save the document as ",
            "save this document as ",
        ],
    )?;
    let name = after(name, &["a file called ", "a file named "]).unwrap_or(name);
    let spot = [
        " on the ", " in the ", " in my ", " to the ", " on my ", " in ", " on ",
    ]
    .iter()
    .find_map(|p| {
        let (n, f) = cut(name, p)?;
        let f = f.to_lowercase();
        let f = f.trim_end_matches(" folder").to_string();
        matches!(
            f.as_str(),
            "desktop" | "documents" | "downloads" | "pictures" | "music" | "videos"
        )
        .then(|| (n.to_string(), f))
    });
    let (name, folder) = match spot {
        Some((n, f)) => (n, Some(f)),
        None => (name.to_string(), None),
    };
    if name.is_empty() || name.split_whitespace().count() > 8 {
        return None;
    }
    let mut v = json!({ "name": name });
    if let Some(f) = folder {
        v["folder"] = f.into();
    }
    tool("input.save_as", v)
}

/// "type Sam in the first name box", "fill in the city field with Pune".
pub fn named_box(orig: &str, now: chrono::DateTime<chrono::Local>) -> Option<Intent> {
    const BOXES: &[&str] = &[" box", " field", " bar", " textbox", " input"];
    let name_of = |s: &str| -> Option<String> {
        let s = s.trim();
        let n = after(s, &["the ", "my "]).unwrap_or(s);
        let full = n.to_lowercase();
        let n = without(&full, &[" text box"]).or_else(|| without(&full, BOXES))?;
        (!n.is_empty() && n != "text" && n.split_whitespace().count() <= 5).then(|| n.to_string())
    };
    let go = |name: String, text: &str, replace: bool| {
        let mut v = json!({ "text": to_write(text, now), "box": name });
        if replace {
            v["replace"] = true.into();
        }
        (!text.trim().is_empty())
            .then(|| tool("input.type", v))
            .flatten()
    };
    if let Some(r) = after(orig, &["fill in ", "fill out ", "fill "])
        && let Some((b, text)) = cut_first(r, " with ").or_else(|| cut_first(r, " as "))
    {
        return go(name_of(b)?, text, true);
    }
    let r = after(orig, &["type ", "write ", "enter ", "put "])?;
    for prep in [" into ", " in ", " on "] {
        if let Some((text, b)) = cut(r, prep)
            && let Some(name) = name_of(b)
        {
            return go(name, text, false);
        }
    }
    None
}

// ---------------------------------------------------------------- dictation and reworking

/// Requests the agent handles itself, because they take more than one step or keep a state.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// Type everything said from now on, in this app if one was named.
    Dictate(Option<String>),
    /// Say the text out loud.
    ReadAloud(Value),
    /// Change the text the way this says.
    Rework { part: Value, how: String },
    /// Carry on from where the text stops.
    Continue,
    /// Write something new, into an app or (None) at the cursor.
    Draft { what: String, app: Option<String> },
}

pub fn ends_dictation(u: &str) -> bool {
    let u: Vec<String> = u.split_whitespace().map(key).collect();
    matches!(
        u.join(" ").as_str(),
        "stop dictation"
            | "stop the dictation"
            | "end dictation"
            | "end the dictation"
            | "finish dictation"
            | "stop dictating"
            | "dictation off"
            | "exit dictation"
            | "close dictation"
            | "turn off dictation"
            | "stop typing"
            | "stop writing"
            | "stop"
            | "neo stop"
    )
}

const TONES: &[(&str, &str)] = &[
    ("polite", "politer"),
    ("politer", "politer"),
    ("politely", "politer"),
    ("formal", "more formal"),
    ("formally", "more formal"),
    ("professional", "more professional"),
    ("professionally", "more professional"),
    ("casual", "more casual"),
    ("friendly", "friendlier"),
    ("friendlier", "friendlier"),
    ("shorter", "clearly shorter, keeping the main point"),
    ("short", "clearly shorter, keeping the main point"),
    ("concise", "clearly shorter, keeping the main point"),
    ("longer", "a little longer, without inventing facts"),
    ("simpler", "simpler, with easy words"),
    ("simple", "simpler, with easy words"),
    ("clearer", "clearer"),
    ("clear", "clearer"),
    ("better", "better written"),
];

fn tone(s: &str) -> Option<String> {
    let w: Vec<&str> = s
        .split_whitespace()
        .filter(|w| {
            !matches!(
                *w,
                "more"
                    | "a"
                    | "in"
                    | "tone"
                    | "way"
                    | "to"
                    | "be"
                    | "sound"
                    | "and"
                    | "much"
                    | "bit"
                    | "little"
                    | "style"
            )
        })
        .collect();
    let all: Option<Vec<&str>> = w
        .iter()
        .map(|x| TONES.iter().find(|(k, _)| k == x).map(|(_, v)| *v))
        .collect();
    all.filter(|a| (1..=2).contains(&a.len()))
        .map(|a| format!("Rewrite the text so it is {}.", a.join(" and ")))
}

pub fn ask(utterance: &str) -> Option<Ask> {
    let u = crate::intent::unaddressed(utterance);
    let u = u.trim().trim_end_matches(['.', '!', '?']).trim();
    let low = u.to_ascii_lowercase();
    let (say, app) = match cut(&low, " in ") {
        Some((s, a)) if crate::intent::type_app(a).is_some() => (s, Some(a.to_string())),
        _ => (low.as_str(), None),
    };
    if matches!(
        say,
        "start dictation"
            | "take dictation"
            | "dictation mode"
            | "start dictation mode"
            | "start dictating"
            | "turn on dictation"
            | "dictation on"
            | "dictate"
            | "type what i say"
            | "type everything i say"
            | "write what i say"
            | "write everything i say"
            | "write down what i say"
            | "take a dictation"
            | "start a dictation"
    ) {
        return Some(Ask::Dictate(app));
    }
    if matches!(
        low.as_str(),
        "continue writing" | "keep writing" | "write more" | "finish this paragraph"
    ) {
        return Some(Ask::Continue);
    }
    if let Some(r) = after(u, &["read out ", "read aloud ", "read "]) {
        let r = without(r, &[" out loud", " aloud", " to me", " out"]).unwrap_or(r);
        // "read this", "read the document" belong to the screen and document readers.
        let p = part(r)
            .filter(|p| p["part"] != "all" && p["part"] != "spaces" && p["part"] != "text")?;
        let chosen = r.to_ascii_lowercase().contains("select");
        return (p["part"] != "selection" || chosen).then_some(Ask::ReadAloud(p));
    }
    let whole = || json!({ "part": "selection" });
    if let Some(r) = after(&low, &["correct ", "fix ", "check ", "correct all "]) {
        let (what, p) = match r.split_once(" in ").or_else(|| r.split_once(" of ")) {
            Some((w, p)) => (w, part(p)?),
            None => (r, whole()),
        };
        let words: Vec<&str> = what
            .split([' ', ','])
            .filter(|w| {
                !matches!(
                    *w,
                    "" | "the" | "my" | "all" | "and" | "any" | "this" | "for"
                )
            })
            .collect();
        let known = [
            "spelling",
            "spellings",
            "grammar",
            "grammatical",
            "typos",
            "typo",
            "mistakes",
            "errors",
            "punctuation",
            "text",
        ];
        let about = words
            .iter()
            .any(|w| *w != "text" && *w != "mistakes" && *w != "errors");
        return (about && words.iter().all(|w| known.contains(w))).then(|| Ask::Rework {
            part: p,
            how: if words
                .iter()
                .all(|w| w.starts_with("spell") || w.starts_with("typo"))
            {
                "Correct only the spelling mistakes. Change nothing else.".into()
            } else {
                "Correct the spelling, grammar and punctuation. Keep the wording otherwise.".into()
            },
        });
    }
    if let Some(r) = after(&low, &["make "]) {
        // "it more polite", "the last sentence shorter"
        let at = r.char_indices().filter(|(_, c)| *c == ' ').map(|(i, _)| i);
        return at
            .filter_map(|i| Some((part(&r[..i])?, tone(&r[i + 1..])?)))
            .next()
            .map(|(part, how)| Ask::Rework { part, how });
    }
    if let Some(r) = after(
        &low,
        &[
            "rewrite ",
            "rephrase ",
            "reword ",
            "paraphrase ",
            "shorten ",
        ],
    ) {
        let plain = if low.starts_with("shorten") {
            "Rewrite the text so it is clearly shorter, keeping the main point."
        } else {
            "Say the same thing in other, better words."
        };
        if let Some(p) = part(r) {
            return Some(Ask::Rework {
                part: p,
                how: plain.into(),
            });
        }
        let at = r.char_indices().filter(|(_, c)| *c == ' ').map(|(i, _)| i);
        return at
            .filter_map(|i| Some((part(&r[..i])?, tone(&r[i + 1..])?)))
            .next()
            .map(|(part, how)| Ask::Rework { part, how });
    }
    if let Some(r) = after(u, &["translate "]) {
        let (what, lang) = cut(r, " to ").or_else(|| cut(r, " into "))?;
        let one = lang.split_whitespace().count() == 1 && lang.chars().all(char::is_alphabetic);
        return one.then_some(()).and_then(|_| {
            Some(Ask::Rework {
                part: part(what)?,
                how: format!("Translate the text into {lang}."),
            })
        });
    }
    let r = after(u, &["write me ", "write ", "draft ", "compose "])?;
    let l = r.to_ascii_lowercase();
    let (body, app) = [" in ", " into "]
        .iter()
        .find_map(|p| {
            let (b, a) = cut(r, p)?;
            Some((
                b,
                crate::intent::type_app(&a.to_ascii_lowercase())?.to_string(),
            ))
        })
        .map_or((r, None), |(b, a)| (b, Some(a)));
    let here = without(body, &[" here", " in this box", " in the box"]);
    if app
        .as_deref()
        .is_some_and(|a| !matches!(a, "notepad" | "wordpad"))
        || l.contains("whatsapp")
    {
        return None;
    }
    let letter = [
        "email",
        "mail",
        "letter",
        "application",
        "invitation",
        "complaint",
        "apology",
        "resignation",
    ];
    let other = [
        "paragraph",
        "essay",
        "story",
        "poem",
        "haiku",
        "speech",
        "description",
        "caption",
        "post",
        "message",
        "reply",
        "article",
        "report",
        "summary",
        "few",
        "short",
    ];
    let head: Vec<&str> = l.split_whitespace().take(5).collect();
    let is = |set: &[&str]| head.iter().any(|w| set.contains(w));
    let starts = matches!(head.first(), Some(&"a" | &"an" | &"the" | &"my"));
    let go = starts && (is(&letter) || (is(&other) && (app.is_some() || here.is_some())));
    go.then(|| Ask::Draft {
        what: here.unwrap_or(body).to_string(),
        app: if here.is_some() {
            None
        } else {
            app.or(Some("notepad".into()))
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn got(u: &str) -> (&'static str, Value) {
        match crate::intent::parse(u) {
            Some(Intent::Tool { name, args }) => (name, args),
            i => panic!("{u}: {i:?}"),
        }
    }

    #[test]
    fn punctuation_said_as_words() {
        for (said, want) in [
            (
                "hello comma how are you question mark",
                "hello, how are you?",
            ),
            (
                "Hello, comma, how are you, question mark?",
                "Hello, how are you?",
            ),
            (
                "my name is Sam new line I live in Pune",
                "my name is Sam\nI live in Pune",
            ),
            (
                "dear sir new paragraph i am writing",
                "dear sir\n\nI am writing",
            ),
            ("open bracket draft close bracket", "(draft)"),
            (
                "he said open quote yes close quote full stop thanks",
                "he said \"yes\". Thanks",
            ),
            ("wait exclamation mark", "wait!"),
            ("sam at example dot com", "sam@example.com"),
            (
                "John dot Smith at mail.example dot co dot in",
                "john.smith@mail.example.co.in",
            ),
            ("Sam at example.com", "sam@example.com"),
            ("sam at the rate gmail dot com", "sam@gmail.com"),
            ("look at example dot com", "look at example.com"),
            ("well hyphen known", "well-known"),
            // about the marks, not the marks
            ("put a comma there", "put a comma there"),
            ("a long period of time", "a long period of time"),
            (
                "the question mark is missing",
                "the question mark is missing",
            ),
            ("five  spaces stay", "five  spaces stay"),
            ("connect the dots", "connect the dots"),
            ("a dash of salt", "a dash of salt"),
            ("see you at noon", "see you at noon"),
            ("it's over period", "it's over."),
            ("Sam then tab then Lee", "Sam\tLee"),
        ] {
            assert_eq!(spoken(said), want, "{said}");
        }
    }

    #[test]
    fn dates_capitals_and_addresses() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 31)
            .and_then(|d| d.and_hms_opt(15, 5, 0))
            .and_then(|d| d.and_local_timezone(chrono::Local).single())
            .unwrap();
        for (said, want) in [
            ("today's date", "31 December 2026"),
            ("tomorrow’s date", "1 January 2027"),
            ("the time", "3:05 PM"),
            ("in capital letters important notice", "IMPORTANT NOTICE"),
            ("important notice in all caps", "IMPORTANT NOTICE"),
            (
                "the email address sam at example dot com",
                "sam@example.com",
            ),
            ("the email was late", "the email was late"),
        ] {
            assert_eq!(to_write(said, now), want, "{said}");
        }
    }

    #[test]
    fn typing_goes_where_it_is_told() {
        let t = |text: &str| ("input.type", json!({ "text": text }));
        assert_eq!(
            got("type hello comma how are you question mark"),
            t("hello, how are you?")
        );
        assert_eq!(got("type in capital letters notice"), t("NOTICE"));
        assert_eq!(got("type see you after lunch"), t("see you after lunch"));
        assert_eq!(got("type ipconfig command"), t("ipconfig"));
        for (u, want) in [
            (
                "type Sam in the first name box",
                json!({"text": "Sam", "box": "first name"}),
            ),
            (
                "Type cats in the search bar.",
                json!({"text": "cats", "box": "search"}),
            ),
            (
                "fill in the name field with Sam Lee",
                json!({"text": "Sam Lee", "box": "name", "replace": true}),
            ),
            (
                "enter sam at example dot com in the email field",
                json!({"text": "sam@example.com", "box": "email"}),
            ),
        ] {
            assert_eq!(got(u), ("input.type", want), "{u}");
        }
    }

    #[test]
    fn edits() {
        for (u, want) in [
            (
                "delete the last sentence",
                json!({"action": "delete", "part": "sentence", "nth": -1}),
            ),
            (
                "delete the last two paragraphs",
                json!({"action": "delete", "part": "paragraph", "nth": -1, "count": 2}),
            ),
            (
                "Delete this paragraph.",
                json!({"action": "delete", "part": "paragraph"}),
            ),
            (
                "delete the first word",
                json!({"action": "delete", "part": "word", "nth": 1}),
            ),
            (
                "delete the second line",
                json!({"action": "delete", "part": "line", "nth": 2}),
            ),
            (
                "delete line 4",
                json!({"action": "delete", "part": "line", "nth": 4}),
            ),
            (
                "delete everything after Hello",
                json!({"action": "delete", "part": "after", "text": "Hello"}),
            ),
            (
                "erase from hello to goodbye",
                json!({"action": "delete", "part": "between", "text": "hello", "to": "goodbye"}),
            ),
            (
                "remove the extra spaces",
                json!({"action": "delete", "part": "spaces"}),
            ),
            (
                "replace all hello with goodbye",
                json!({"action": "replace", "part": "text", "text": "hello", "with": "goodbye", "every": true}),
            ),
            (
                "replace cat with dog everywhere",
                json!({"action": "replace", "part": "text", "text": "cat", "with": "dog", "every": true}),
            ),
            (
                "replace the last word with Friday",
                json!({"action": "replace", "part": "word", "nth": -1, "with": "Friday"}),
            ),
            (
                "change Monday to Tuesday",
                json!({"action": "replace", "part": "text", "text": "Monday", "with": "Tuesday"}),
            ),
            (
                "insert very before good",
                json!({"action": "insert", "where": "before", "text": "good", "with": "very"}),
            ),
            (
                "insert Please at the beginning",
                json!({"action": "insert", "where": "start", "with": "Please"}),
            ),
            (
                "add a comma after hello",
                json!({"action": "insert", "where": "after", "text": "hello", "with": ","}),
            ),
            (
                "select the last word",
                json!({"action": "select", "part": "word", "nth": -1}),
            ),
            (
                "select the word Hello",
                json!({"action": "select", "part": "text", "text": "Hello"}),
            ),
            (
                "select this line",
                json!({"action": "select", "part": "line"}),
            ),
            (
                "copy the last paragraph",
                json!({"action": "copy", "part": "paragraph", "nth": -1}),
            ),
            (
                "paste it at the end",
                json!({"action": "paste", "where": "end"}),
            ),
            (
                "go to line 20",
                json!({"action": "move", "where": "line", "nth": 20}),
            ),
            (
                "put the cursor before Goodbye",
                json!({"action": "move", "where": "before", "text": "Goodbye"}),
            ),
            ("capitalize that", json!({"action": "capitalize"})),
            ("make that uppercase", json!({"action": "upper"})),
            (
                "capitalize the last word",
                json!({"action": "capitalize", "part": "word", "nth": -1}),
            ),
            ("make it bold", json!({"action": "bold"})),
            (
                "underline the last word",
                json!({"action": "underline", "part": "word", "nth": -1}),
            ),
            ("increase the font size", json!({"action": "bigger"})),
            ("align center", json!({"action": "center"})),
            (
                "find the word invoice",
                json!({"action": "find", "text": "invoice"}),
            ),
        ] {
            assert_eq!(got(u), ("text.edit", want), "{u}");
        }
    }

    #[test]
    fn keys_for_editing() {
        for (u, k) in [
            ("go to the end of the line", "end"),
            ("go to the beginning", "ctrl+home"),
            ("move the cursor to the start of the document", "ctrl+home"),
            ("move left three words", "ctrl+left ctrl+left ctrl+left"),
            ("move the cursor down two lines", "down down"),
            ("undo that three times", "ctrl+z ctrl+z ctrl+z"),
            ("copy that", "ctrl+c"),
            ("paste without formatting", "ctrl+shift+v"),
            ("find next", "f3"),
        ] {
            assert_eq!(got(u), ("input.keys", json!({ "keys": k })), "{u}");
        }
        assert_eq!(
            got("save this as Report on the desktop"),
            (
                "input.save_as",
                json!({"name": "Report", "folder": "desktop"})
            )
        );
        assert_eq!(
            got("save as budget 2026"),
            ("input.save_as", json!({"name": "budget 2026"}))
        );
    }

    #[test]
    fn several_at_once() {
        let names = |u: &str| match crate::intent::parse(u) {
            Some(Intent::Steps(s)) => s
                .into_iter()
                .map(|(n, a)| format!("{n} {}", a["action"].as_str().unwrap_or("")))
                .collect::<Vec<_>>(),
            i => panic!("{u}: {i:?}"),
        };
        assert_eq!(
            names("make the title bold and bigger"),
            ["text.edit bold", "text.edit bigger"]
        );
        assert_eq!(
            names("copy the first paragraph and paste it at the end"),
            ["text.edit copy", "text.edit paste"]
        );
        assert_eq!(
            names("type hello and make it bold"),
            ["input.type ", "text.edit bold"]
        );
    }

    /// Phrases about other things must not touch the text.
    #[test]
    fn other_requests_are_left_alone() {
        for u in [
            "change the volume to 50",
            "change my name to Sam",
            "change the theme to dark",
            "select bluetooth",
            "copy the text hello world to my clipboard",
            "delete the file report",
            "delete the first reminder",
            "add milk to my shopping list",
            "add milk and eggs after lunch to my list",
            "make it bigger",
            "make me a sandwich",
            "make a note",
            "find my phone",
            "search for cheap flights",
            "go to youtube",
            "move the window left",
            "put the music on",
            "turn off wifi",
            "what is the last word of the bible",
        ] {
            let hit = matches!(
                crate::intent::parse(u),
                Some(Intent::Tool {
                    name: "text.edit" | "input.type" | "input.save_as",
                    ..
                })
            );
            assert!(!hit, "{u}: {:?}", crate::intent::parse(u));
            assert_eq!(ask(u), None, "{u}");
        }
    }

    #[test]
    fn dictation_and_rework() {
        assert_eq!(ask("Start dictation."), Some(Ask::Dictate(None)));
        assert_eq!(
            ask("Neo, take dictation in Notepad"),
            Some(Ask::Dictate(Some("notepad".into())))
        );
        assert!(ends_dictation("Stop dictation.") && !ends_dictation("stop the car"));
        let how = |u: &str| match ask(u) {
            Some(Ask::Rework { part, how }) => (part["part"].as_str().unwrap().to_string(), how),
            a => panic!("{u}: {a:?}"),
        };
        for (u, p, h) in [
            ("correct the spelling", "selection", "only the spelling"),
            ("fix the grammar", "selection", "grammar"),
            (
                "fix the spelling and grammar in the last paragraph",
                "paragraph",
                "grammar",
            ),
            ("make it more polite", "selection", "politer"),
            ("make the last sentence shorter", "sentence", "shorter"),
            ("rewrite this in a formal tone", "selection", "formal"),
            ("translate this to Hindi", "selection", "Hindi"),
        ] {
            let (part, got) = how(u);
            assert_eq!(part, p, "{u}");
            assert!(got.contains(h), "{u}: {got}");
        }
        assert_eq!(ask("translate good morning to Spanish"), None);
        assert_eq!(ask("fix my computer"), None);
        assert_eq!(
            ask("write a poem about rain"),
            None,
            "said aloud, as before"
        );
        assert_eq!(
            ask("write a leave application in notepad"),
            Some(Ask::Draft {
                what: "a leave application".into(),
                app: Some("notepad".into())
            })
        );
        assert!(matches!(
            ask("read the selected text"),
            Some(Ask::ReadAloud(_))
        ));
        assert_eq!(ask("read this"), None);
    }
}
